// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! DOM nodes as scripts see them.
//!
//! A node in JavaScript is a small object that holds only the node's
//! number. Its properties are not stored: reading `el.textContent` or
//! setting `el.id` asks the page through [`crate::host::Host::page`]. All
//! of them are in one table, [`ROWS`]. `el.style`, `el.classList` and
//! `el.dataset` are other [`View`]s of the same node.
//!
//! The same node always gives the same object, so `===` works and a
//! script can keep its own properties on it. An object nothing refers to,
//! with no properties of its own, is freed and made again when needed.

use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::{Atom, Kind};
use crate::host::{Answer, Ask, LAYOUT_PROPS, NodeId, Step};
use crate::value::Value;

type Got = Result<Value, Throw>;
type Getter = fn(&mut Engine, NodeId, &str) -> Got;
type Setter = fn(&mut Engine, NodeId, &str, Value) -> Result<(), Throw>;

/// The ways a script looks at a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum View {
    /// The node.
    Itself,
    /// `el.style`: its `style` attribute.
    Style,
    /// `getComputedStyle(el)`.
    Computed,
    /// `el.classList`
    Classes,
    /// `el.dataset`: its `data-` attributes.
    Data,
}

/// Which nodes have a property.
#[derive(Clone, Copy, PartialEq, Eq)]
enum On {
    Any,
    Element,
    Document,
    /// Text and comments.
    Text,
}

/// A property of nodes. `get` and `set` are given the node and `attr`, the
/// attribute behind the property if there is one.
pub(crate) struct Row {
    pub name: &'static str,
    on: On,
    attr: &'static str,
    get: Getter,
    set: Option<Setter>,
}

impl Row {
    /// Which nodes have it, in a word.
    pub fn place(&self) -> &'static str {
        match self.on {
            On::Any => "any",
            On::Element => "element",
            On::Document => "document",
            On::Text => "text",
        }
    }

    pub fn settable(&self) -> bool {
        self.set.is_some()
    }

    pub fn read(&self, vm: &mut Engine, n: NodeId) -> Got {
        (self.get)(vm, n, self.attr)
    }

    pub fn write(&self, vm: &mut Engine, n: NodeId, v: Value) -> Result<(), Throw> {
        self.set.map_or(Ok(()), |set| set(vm, n, self.attr, v))
    }
}

const fn read(name: &'static str, on: On, get: Getter) -> Row {
    Row { name, on, attr: "", get, set: None }
}

/// A property that is an attribute's text.
const fn text(name: &'static str, attr: &'static str) -> Row {
    Row { name, on: On::Element, attr, get: get_attr, set: Some(set_attr) }
}

/// A property that is true when the attribute is there.
const fn flag(name: &'static str, attr: &'static str) -> Row {
    Row { name, on: On::Element, attr, get: get_flag, set: Some(set_flag) }
}

/// Every property of nodes but the layout ones, which are in
/// [`LAYOUT_PROPS`].
pub(crate) const ROWS: &[Row] = &[
    read("nodeType", On::Any, |vm, n, _| Ok(Value::num(vm.node_kind(n).into()))),
    read("nodeName", On::Any, |vm, n, _| vm.ask(Ask::Name(n))),
    read("tagName", On::Element, |vm, n, _| vm.ask(Ask::Name(n))),
    read("localName", On::Element, |vm, n, _| {
        let name = vm.ask_text(Ask::Name(n))?.to_ascii_lowercase();
        Ok(vm.str_value(&name))
    }),
    read("parentNode", On::Any, |vm, n, _| vm.step(n, Step::Parent, false)),
    read("parentElement", On::Any, |vm, n, _| {
        let up = vm.step_to(n, Step::Parent)?.filter(|&p| vm.node_kind(p) == 1);
        Ok(vm.node_or_null(up))
    }),
    read("firstChild", On::Any, |vm, n, _| vm.step(n, Step::First, false)),
    read("lastChild", On::Any, |vm, n, _| vm.step(n, Step::Last, false)),
    read("nextSibling", On::Any, |vm, n, _| vm.step(n, Step::Next, false)),
    read("previousSibling", On::Any, |vm, n, _| vm.step(n, Step::Previous, false)),
    read("firstElementChild", On::Any, |vm, n, _| vm.step(n, Step::First, true)),
    read("lastElementChild", On::Any, |vm, n, _| vm.step(n, Step::Last, true)),
    read("nextElementSibling", On::Any, |vm, n, _| vm.step(n, Step::Next, true)),
    read("previousElementSibling", On::Any, |vm, n, _| vm.step(n, Step::Previous, true)),
    read("childNodes", On::Any, |vm, n, _| vm.ask(Ask::Children { node: n, elements: false })),
    read("children", On::Any, |vm, n, _| vm.ask(Ask::Children { node: n, elements: true })),
    read("childElementCount", On::Any, |vm, n, _| {
        let list = vm.ask_nodes(Ask::Children { node: n, elements: true })?;
        Ok(Value::num(list.len() as f64))
    }),
    read("isConnected", On::Any, |vm, n, _| {
        let mut top = n;
        while let Some(up) = vm.step_to(top, Step::Parent)? {
            top = up;
        }
        Ok(Value::bool(top == crate::host::DOCUMENT))
    }),
    read("ownerDocument", On::Any, |vm, n, _| {
        let page = Some(crate::host::DOCUMENT).filter(|&d| d != n);
        Ok(vm.node_or_null(page))
    }),
    Row { name: "textContent", on: On::Any, attr: "", get: get_text, set: Some(set_text) },
    Row { name: "innerText", on: On::Element, attr: "", get: get_text, set: Some(set_text) },
    Row { name: "nodeValue", on: On::Text, attr: "", get: get_text, set: Some(set_text) },
    Row { name: "data", on: On::Text, attr: "", get: get_text, set: Some(set_text) },
    Row {
        name: "innerHTML",
        on: On::Element,
        attr: "",
        get: |vm, n, _| vm.ask(Ask::Html { node: n, outer: false }),
        set: Some(|vm, n, _, v| {
            let made = vm.read_html(n, v)?;
            vm.ask(Ask::SetText { node: n, text: "" })?;
            vm.insert(n, made, None)
        }),
    },
    Row {
        name: "outerHTML",
        on: On::Element,
        attr: "",
        get: |vm, n, _| vm.ask(Ask::Html { node: n, outer: true }),
        set: Some(|vm, n, _, v| {
            let Some(up) = vm.step_to(n, Step::Parent)? else { return Ok(()) };
            let made = vm.read_html(up, v)?;
            vm.insert(up, made, Some(n))?;
            vm.ask(Ask::Remove(n)).map(|_| ())
        }),
    },
    Row {
        name: "style",
        on: On::Element,
        attr: "style",
        get: |vm, n, _| Ok(vm.view(n, View::Style)),
        set: Some(set_attr),
    },
    Row {
        name: "classList",
        on: On::Element,
        attr: "class",
        get: |vm, n, _| Ok(vm.view(n, View::Classes)),
        set: Some(set_attr),
    },
    read("dataset", On::Element, |vm, n, _| Ok(vm.view(n, View::Data))),
    text("id", "id"),
    text("className", "class"),
    text("lang", "lang"),
    text("dir", "dir"),
    text("href", "href"),
    text("src", "src"),
    text("alt", "alt"),
    text("name", "name"),
    text("type", "type"),
    text("value", "value"),
    text("placeholder", "placeholder"),
    text("rel", "rel"),
    text("target", "target"),
    text("htmlFor", "for"),
    flag("hidden", "hidden"),
    flag("disabled", "disabled"),
    flag("checked", "checked"),
    flag("open", "open"),
    // A page's title is its `<title>`; an element's is an attribute.
    Row {
        name: "title",
        on: On::Any,
        attr: "title",
        get: |vm, n, attr| match vm.title()? {
            Some(t) if n == crate::host::DOCUMENT => {
                let text = vm.ask_text(Ask::Text(t))?;
                let words: Vec<&str> = text.split_ascii_whitespace().collect();
                Ok(vm.str_value(&words.join(" ")))
            }
            _ => get_attr(vm, n, attr),
        },
        set: Some(|vm, n, attr, v| match vm.title()? {
            Some(t) if n == crate::host::DOCUMENT => set_text(vm, t, "", v),
            None if n == crate::host::DOCUMENT => Ok(()),
            _ => set_attr(vm, n, attr, v),
        }),
    },
    read("documentElement", On::Document, |vm, n, _| vm.step(n, Step::First, true)),
    read("head", On::Document, |vm, n, _| vm.first(n, "html > head")),
    read("body", On::Document, |vm, n, _| vm.first(n, "html > body")),
    read("readyState", On::Document, |vm, _, _| {
        let state = vm.ready;
        Ok(vm.str_value(state))
    }),
    read("defaultView", On::Document, |vm, _, _| Ok(vm.global)),
];

fn get_attr(vm: &mut Engine, n: NodeId, name: &str) -> Got {
    let text = vm.attr(n, name)?.unwrap_or_default();
    Ok(vm.str_value(&text))
}

fn set_attr(vm: &mut Engine, n: NodeId, name: &str, v: Value) -> Result<(), Throw> {
    let text = vm.to_rust_string(v)?;
    vm.ask(Ask::SetAttr { node: n, name, value: Some(&text) }).map(|_| ())
}

fn get_flag(vm: &mut Engine, n: NodeId, name: &str) -> Got {
    Ok(Value::bool(vm.attr(n, name)?.is_some()))
}

fn set_flag(vm: &mut Engine, n: NodeId, name: &str, v: Value) -> Result<(), Throw> {
    let value = vm.truthy(v).then_some("");
    vm.ask(Ask::SetAttr { node: n, name, value }).map(|_| ())
}

fn get_text(vm: &mut Engine, n: NodeId, _: &str) -> Got {
    match n {
        crate::host::DOCUMENT => Ok(Value::NULL),
        n => vm.ask(Ask::Text(n)),
    }
}

fn set_text(vm: &mut Engine, n: NodeId, _: &str, v: Value) -> Result<(), Throw> {
    let text = if v == Value::NULL { String::new() } else { vm.to_rust_string(v)? };
    vm.spend(text.len())?;
    vm.ask(Ask::SetText { node: n, text: &text }).map(|_| ())
}

/// `backgroundColor` as CSS writes it: `background-color`.
fn css_name(name: &str) -> String {
    if name == "cssFloat" {
        return "float".into();
    }
    let dashed = dashes(name);
    match dashed.starts_with("webkit-") {
        true => format!("-{dashed}"),
        false => dashed,
    }
}

/// `fooBar` as `foo-bar`.
fn dashes(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

impl Engine {
    /// The object for a node.
    pub(crate) fn node_value(&mut self, node: NodeId) -> Value {
        self.view(node, View::Itself)
    }

    fn node_or_null(&mut self, node: Option<NodeId>) -> Value {
        node.map_or(Value::NULL, |n| self.node_value(n))
    }

    /// The object for a view of a node: the one made before, or a new one.
    pub(crate) fn view(&mut self, node: NodeId, view: View) -> Value {
        if let Some(&v) = self.nodes.get(&(node, view)) {
            return v;
        }
        let proto = match view {
            View::Itself => self.proto_for(node),
            View::Style | View::Computed => self.intr.style,
            View::Classes => self.intr.classes,
            View::Data => self.intr.object,
        };
        let v = self.heap.new_obj(proto, Kind::Node(node, view));
        self.nodes.insert((node, view), v);
        v
    }

    /// Asks the page, giving its answer as a JavaScript value.
    pub(crate) fn ask(&mut self, ask: Ask) -> Got {
        Ok(match self.page(ask) {
            Answer::Nothing => Value::NULL,
            Answer::Number(n) => Value::num(n.into()),
            Answer::Text(s) => self.str_value(&s),
            Answer::Node(n) => self.node_value(n),
            Answer::Nodes(list) if self.window.open => self.fixed_list(list),
            Answer::Nodes(list) => {
                let items = list.into_iter().map(|n| self.node_value(n)).collect();
                self.new_array(items)
            }
            Answer::Error(name, what) => {
                let e = self.named_error(ErrKind::Error, &name, &what);
                return Err(Throw::Value(e));
            }
        })
    }

    fn ask_text(&mut self, ask: Ask) -> Result<String, Throw> {
        match self.page(ask) {
            Answer::Text(s) => Ok(s),
            _ => Ok(String::new()),
        }
    }

    fn ask_nodes(&mut self, ask: Ask) -> Result<Vec<NodeId>, Throw> {
        match self.page(ask) {
            Answer::Nodes(list) => Ok(list),
            Answer::Error(name, what) => {
                Err(Throw::Value(self.named_error(ErrKind::Error, &name, &what)))
            }
            _ => Ok(Vec::new()),
        }
    }

    /// `nodeType`. A host that does not say has elements.
    fn node_kind(&mut self, node: NodeId) -> u32 {
        match self.page(Ask::Kind(node)) {
            Answer::Number(n) => n,
            _ => 1,
        }
    }

    fn attr(&mut self, node: NodeId, name: &str) -> Result<Option<String>, Throw> {
        match self.page(Ask::Attr { node, name }) {
            Answer::Text(s) => Ok(Some(s)),
            _ => Ok(None),
        }
    }

    fn step(&mut self, node: NodeId, step: Step, elements: bool) -> Got {
        self.ask(Ask::Step { node, step, elements })
    }

    fn step_to(&mut self, node: NodeId, step: Step) -> Result<Option<NodeId>, Throw> {
        match self.page(Ask::Step { node, step, elements: false }) {
            Answer::Node(n) => Ok(Some(n)),
            _ => Ok(None),
        }
    }

    /// The first element inside `node` that matches, or null.
    fn first(&mut self, node: NodeId, selectors: &str) -> Got {
        let found = self.ask_first(node, selectors)?;
        Ok(self.node_or_null(found))
    }

    fn title(&mut self) -> Result<Option<NodeId>, Throw> {
        self.ask_first(crate::host::DOCUMENT, "head > title")
    }

    fn ask_first(&mut self, node: NodeId, selectors: &str) -> Result<Option<NodeId>, Throw> {
        match self.page(Ask::First { node, selectors }) {
            Answer::Node(n) => Ok(Some(n)),
            Answer::Error(name, what) => {
                Err(Throw::Value(self.named_error(ErrKind::Error, &name, &what)))
            }
            _ => Ok(None),
        }
    }

    /// Reads a value as HTML for inside `node`: a fragment.
    fn read_html(&mut self, node: NodeId, v: Value) -> Result<NodeId, Throw> {
        let html = if v == Value::NULL { String::new() } else { self.to_rust_string(v)? };
        self.spend(html.len())?;
        match self.page(Ask::Read { node, html: &html }) {
            Answer::Node(n) => Ok(n),
            _ => Err(self.error(ErrKind::Type, "this page cannot read HTML")),
        }
    }

    fn insert(&mut self, node: NodeId, child: NodeId, before: Option<NodeId>) -> Result<(), Throw> {
        self.ask(Ask::Insert { node, child, before }).map(|_| ())
    }

    /// A property an object of kind [`Kind::Node`] computes.
    pub(crate) fn node_prop(
        &mut self,
        node: NodeId,
        view: View,
        key: Atom,
    ) -> Result<Option<Value>, Throw> {
        match view {
            // In a window the prototypes have these.
            View::Itself if self.window.open => Ok(None),
            View::Itself => {
                let Some(&at) = self.node_atoms.get(&key) else { return Ok(None) };
                let at = at as usize;
                if let Some((_, q)) = LAYOUT_PROPS.get(at) {
                    return Ok(Some(Value::num(self.refract(node, *q))));
                }
                let row = &ROWS[at - LAYOUT_PROPS.len()];
                if !self.has_row(node, row) {
                    return Ok(None);
                }
                (row.get)(self, node, row.attr).map(Some)
            }
            View::Style | View::Computed => {
                let key = self.heap.atom_text(key);
                if key == "cssText" {
                    let text = match view {
                        View::Style => self.attr(node, "style")?.unwrap_or_default(),
                        _ => String::new(),
                    };
                    return Ok(Some(self.str_value(&text)));
                }
                let name = css_name(&key);
                let ask = match view {
                    View::Style => Ask::Style { node, name: &name },
                    _ => Ask::Computed { node, name: &name },
                };
                match self.ask(ask)? {
                    v if v.is_str() => Ok(Some(v)),
                    _ => Ok(None),
                }
            }
            View::Classes => match self.heap.atom_text(key).as_str() {
                "length" => Ok(Some(Value::num(self.classes(node)?.len() as f64))),
                "value" => get_attr(self, node, "class").map(Some),
                _ => Ok(None),
            },
            View::Data => {
                let name = format!("data-{}", dashes(&self.heap.atom_text(key)));
                Ok(self.attr(node, &name)?.map(|s| self.str_value(&s)))
            }
        }
    }

    /// Sets a property a node computes. False if it has none of that name,
    /// and the value should be kept on the object.
    pub(crate) fn set_node_prop(
        &mut self,
        node: NodeId,
        view: View,
        key: Atom,
        v: Value,
    ) -> Result<bool, Throw> {
        match view {
            View::Itself if self.window.open => Ok(false),
            View::Itself => {
                let Some(&at) = self.node_atoms.get(&key) else { return Ok(false) };
                // Setting a layout property, or one that is only read, does
                // nothing.
                let Some(row) = (at as usize).checked_sub(LAYOUT_PROPS.len()).map(|i| &ROWS[i])
                else {
                    return Ok(true);
                };
                if !self.has_row(node, row) {
                    return Ok(false);
                }
                if let Some(set) = row.set {
                    set(self, node, row.attr, v)?;
                }
                Ok(true)
            }
            View::Style => {
                let key = self.heap.atom_text(key);
                if key == "cssText" {
                    set_attr(self, node, "style", v)?;
                    return Ok(true);
                }
                let name = css_name(&key);
                if self.page(Ask::Style { node, name: &name }) == Answer::Nothing {
                    return Ok(false);
                }
                let value = if v == Value::NULL { String::new() } else { self.to_rust_string(v)? };
                self.ask(Ask::SetStyle { node, name: &name, value: &value, important: false })?;
                Ok(true)
            }
            View::Computed => Ok(true),
            View::Classes => {
                let is_value = self.heap.atom_text(key) == "value";
                if is_value {
                    set_attr(self, node, "class", v)?;
                }
                Ok(is_value)
            }
            View::Data => {
                let name = format!("data-{}", dashes(&self.heap.atom_text(key)));
                set_attr(self, node, &name, v)?;
                Ok(true)
            }
        }
    }

    /// `delete el.dataset.name`
    pub(crate) fn remove_data(&mut self, node: NodeId, key: Atom) -> Result<(), Throw> {
        let name = format!("data-{}", dashes(&self.heap.atom_text(key)));
        self.ask(Ask::SetAttr { node, name: &name, value: None }).map(|_| ())
    }

    /// The names of the properties a view of a node has of its own.
    pub(crate) fn node_keys(&mut self, node: NodeId, view: View) -> Result<Vec<Atom>, Throw> {
        let mut out = Vec::new();
        if view == View::Data
            && let Answer::Text(names) = self.page(Ask::AttrNames(node))
        {
            for name in names.split('\n').filter_map(|n| n.strip_prefix("data-")) {
                let mut camel = String::new();
                let mut up = false;
                for c in name.chars() {
                    match c {
                        '-' => up = true,
                        c if std::mem::take(&mut up) => camel.push(c.to_ascii_uppercase()),
                        c => camel.push(c),
                    }
                }
                out.push(self.heap.atom(&camel));
            }
        }
        Ok(out)
    }

    fn has_row(&mut self, node: NodeId, row: &Row) -> bool {
        match row.on {
            On::Any => true,
            On::Element => self.node_kind(node) == 1,
            On::Document => node == crate::host::DOCUMENT,
            On::Text => matches!(self.node_kind(node), 3 | 8),
        }
    }

    fn classes(&mut self, node: NodeId) -> Result<Vec<String>, Throw> {
        let text = self.attr(node, "class")?.unwrap_or_default();
        let mut out: Vec<String> = Vec::new();
        for class in text.split_ascii_whitespace() {
            if !out.iter().any(|c| c == class) {
                out.push(class.to_owned());
            }
        }
        Ok(out)
    }

    fn set_classes(&mut self, node: NodeId, list: &[String]) -> Result<(), Throw> {
        let text = list.join(" ");
        self.ask(Ask::SetAttr { node, name: "class", value: Some(&text) }).map(|_| ())
    }

    /// The node behind a value, seen as `view`.
    pub(crate) fn node_of(&mut self, v: Value, view: View) -> Result<NodeId, Throw> {
        if let Some(i) = v.as_obj()
            && let Kind::Node(n, seen) = self.heap.obj(i).kind
            && seen == view
        {
            return Ok(n);
        }
        Err(self.error(ErrKind::Type, "this needs a DOM node"))
    }

    /// Argument `i` as text.
    fn text_arg(&mut self, a: &[Value], i: usize) -> Result<String, Throw> {
        let Some(&v) = a.get(i) else {
            let what = format!("{} arguments required, but only {i} present", i + 1);
            return Err(self.error(ErrKind::Type, &what));
        };
        self.to_rust_string(v)
    }

    /// Arguments of `append` and the like: nodes, and text to make nodes of.
    fn nodes_arg(&mut self, a: &[Value]) -> Result<Vec<NodeId>, Throw> {
        let mut out = Vec::new();
        for &v in a {
            let is_node = v
                .as_obj()
                .is_some_and(|i| matches!(self.heap.obj(i).kind, Kind::Node(_, View::Itself)));
            if is_node {
                out.push(self.node_of(v, View::Itself)?);
                continue;
            }
            let text = self.to_rust_string(v)?;
            if let Answer::Node(n) = self.page(Ask::TextNode(&text)) {
                out.push(n);
            }
        }
        Ok(out)
    }

    /// Puts what `a` holds beside or into `node`.
    fn place(&mut self, node: Option<NodeId>, a: &[Value], before: Option<NodeId>) -> Got {
        let Some(node) = node else { return Ok(Value::UNDEFINED) };
        for n in self.nodes_arg(a)? {
            // Putting a node before itself leaves it where it is.
            if before != Some(n) {
                self.insert(node, n, before)?;
            }
        }
        Ok(Value::UNDEFINED)
    }

    fn not_a_child(&mut self) -> Throw {
        let what = "the node is not a child of this node";
        Throw::Value(self.named_error(ErrKind::Error, "NotFoundError", what))
    }

    /// The parent named by `insertAdjacent...`, and the child to go before.
    fn beside(
        &mut self,
        n: NodeId,
        a: &[Value],
    ) -> Result<Option<(NodeId, Option<NodeId>)>, Throw> {
        let place = self.text_arg(a, 0)?.to_ascii_lowercase();
        let up = self.step_to(n, Step::Parent)?;
        Ok(match place.as_str() {
            "beforebegin" => up.map(|p| (p, Some(n))),
            "afterbegin" => Some((n, self.step_to(n, Step::First)?)),
            "beforeend" => Some((n, None)),
            "afterend" => {
                let next = self.step_to(n, Step::Next)?;
                up.map(|p| (p, next))
            }
            _ => {
                let what = format!("'{place}' is not a place beside an element");
                return Err(Throw::Value(self.named_error(ErrKind::Error, "SyntaxError", &what)));
            }
        })
    }
}

/// Methods that take a node: `this`, checked, and the arguments.
macro_rules! methods {
    ($view:ident $($(#[$doc:meta])* $name:ident |$vm:ident, $n:ident, $a:ident| $body:expr;)*) => {
        $($(#[$doc])* pub(crate) fn $name($vm: &mut Engine, this: Value, $a: &[Value]) -> Got {
            let $n = $vm.node_of(this, View::$view)?;
            $body
        })*
    };
}

methods! { Itself
    get_attribute |vm, n, a| {
        let name = vm.text_arg(a, 0)?;
        vm.ask(Ask::Attr { node: n, name: &name })
    };
    set_attribute |vm, n, a| {
        let (name, value) = (vm.text_arg(a, 0)?, vm.text_arg(a, 1)?);
        vm.ask(Ask::SetAttr { node: n, name: &name, value: Some(&value) })?;
        Ok(Value::UNDEFINED)
    };
    remove_attribute |vm, n, a| {
        let name = vm.text_arg(a, 0)?;
        vm.ask(Ask::SetAttr { node: n, name: &name, value: None })?;
        Ok(Value::UNDEFINED)
    };
    has_attribute |vm, n, a| {
        let name = vm.text_arg(a, 0)?;
        Ok(Value::bool(vm.attr(n, &name)?.is_some()))
    };
    toggle_attribute |vm, n, a| {
        let name = vm.text_arg(a, 0)?;
        let has = vm.attr(n, &name)?.is_some();
        let want = a.get(1).map_or(!has, |&v| vm.truthy(v));
        if want != has {
            vm.ask(Ask::SetAttr { node: n, name: &name, value: want.then_some("") })?;
        }
        Ok(Value::bool(want))
    };
    query_selector |vm, n, a| {
        let selectors = vm.text_arg(a, 0)?;
        vm.first(n, &selectors)
    };
    query_selector_all |vm, n, a| {
        let selectors = vm.text_arg(a, 0)?;
        vm.ask(Ask::Select { node: n, selectors: &selectors })
    };
    by_class |vm, n, a| {
        let names = vm.text_arg(a, 0)?;
        let plain = |c: char| c.is_ascii_alphabetic() || c == '_' || c == '-';
        let quoted = |c: &str| match c.starts_with(|c: char| c.is_ascii_alphabetic())
            && c.chars().all(|c| plain(c) || c.is_ascii_digit())
        {
            true => format!(".{c}"),
            false => format!("[class~=\"{}\"]", c.replace(['"', '\\'], "")),
        };
        let selectors: String = names.split_ascii_whitespace().map(quoted).collect();
        if selectors.is_empty() {
            return Ok(vm.new_array(Vec::new()));
        }
        vm.ask(Ask::Select { node: n, selectors: &selectors })
    };
    by_tag |vm, n, a| {
        let tag = vm.text_arg(a, 0)?;
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if tag != "*" && (tag.is_empty() || !tag.chars().all(plain)) {
            return Ok(vm.new_array(Vec::new()));
        }
        vm.ask(Ask::Select { node: n, selectors: &tag })
    };
    matches |vm, n, a| {
        let selectors = vm.text_arg(a, 0)?;
        let fits = vm.ask(Ask::Matches { node: n, selectors: &selectors })?;
        Ok(Value::bool(vm.truthy(fits)))
    };
    closest |vm, n, a| {
        let selectors = vm.text_arg(a, 0)?;
        let mut at = Some(n);
        while let Some(n) = at {
            let fits = vm.ask(Ask::Matches { node: n, selectors: &selectors })?;
            if vm.truthy(fits) {
                break;
            }
            at = vm.step_to(n, Step::Parent)?;
        }
        Ok(vm.node_or_null(at))
    };
    contains |vm, n, a| {
        let mut at = match a.first() {
            Some(&v) if !v.is_nullish() => Some(vm.node_of(v, View::Itself)?),
            _ => None,
        };
        while let Some(m) = at.filter(|&m| m != n) {
            at = vm.step_to(m, Step::Parent)?;
        }
        Ok(Value::bool(at.is_some()))
    };
    has_child_nodes |vm, n, _a| Ok(Value::bool(vm.step_to(n, Step::First)?.is_some()));
    append_child |vm, n, a| {
        let v = a.first().copied().unwrap_or(Value::UNDEFINED);
        let child = vm.node_of(v, View::Itself)?;
        vm.insert(n, child, None)?;
        Ok(v)
    };
    insert_before |vm, n, a| {
        let v = a.first().copied().unwrap_or(Value::UNDEFINED);
        let child = vm.node_of(v, View::Itself)?;
        let mut before = match a.get(1) {
            Some(&b) if !b.is_nullish() => Some(vm.node_of(b, View::Itself)?),
            _ => None,
        };
        if before == Some(child) {
            before = vm.step_to(child, Step::Next)?;
        }
        vm.insert(n, child, before)?;
        Ok(v)
    };
    remove_child |vm, n, a| {
        let v = a.first().copied().unwrap_or(Value::UNDEFINED);
        let child = vm.node_of(v, View::Itself)?;
        if vm.step_to(child, Step::Parent)? != Some(n) {
            return Err(vm.not_a_child());
        }
        vm.ask(Ask::Remove(child))?;
        Ok(v)
    };
    replace_child |vm, n, a| {
        let [new, old] = [0, 1].map(|i| a.get(i).copied().unwrap_or(Value::UNDEFINED));
        let (made, gone) = (vm.node_of(new, View::Itself)?, vm.node_of(old, View::Itself)?);
        if vm.step_to(gone, Step::Parent)? != Some(n) {
            return Err(vm.not_a_child());
        }
        if made != gone {
            vm.insert(n, made, Some(gone))?;
            vm.ask(Ask::Remove(gone))?;
        }
        Ok(old)
    };
    remove |vm, n, _a| {
        vm.ask(Ask::Remove(n))?;
        Ok(Value::UNDEFINED)
    };
    append |vm, n, a| vm.place(Some(n), a, None);
    prepend |vm, n, a| {
        let first = vm.step_to(n, Step::First)?;
        vm.place(Some(n), a, first)
    };
    before |vm, n, a| {
        let up = vm.step_to(n, Step::Parent)?;
        vm.place(up, a, Some(n))
    };
    after |vm, n, a| {
        let (up, next) = (vm.step_to(n, Step::Parent)?, vm.step_to(n, Step::Next)?);
        vm.place(up, a, next)
    };
    replace_with |vm, n, a| {
        let up = vm.step_to(n, Step::Parent)?;
        vm.place(up, a, Some(n))?;
        let me = vm.node_value(n);
        if up.is_some() && !a.contains(&me) {
            vm.ask(Ask::Remove(n))?;
        }
        Ok(Value::UNDEFINED)
    };
    replace_children |vm, n, a| {
        vm.ask(Ask::SetText { node: n, text: "" })?;
        vm.place(Some(n), a, None)
    };
    clone_node |vm, n, a| {
        let deep = a.first().is_some_and(|&v| vm.truthy(v));
        vm.ask(Ask::Clone { node: n, deep })
    };
    insert_adjacent_html |vm, n, a| {
        if let Some((up, before)) = vm.beside(n, a)? {
            let html = a.get(1).copied().unwrap_or(Value::UNDEFINED);
            let made = vm.read_html(up, html)?;
            vm.insert(up, made, before)?;
        }
        Ok(Value::UNDEFINED)
    };
    insert_adjacent_element |vm, n, a| {
        let v = a.get(1).copied().unwrap_or(Value::UNDEFINED);
        let child = vm.node_of(v, View::Itself)?;
        let Some((up, before)) = vm.beside(n, a)? else { return Ok(Value::NULL) };
        vm.insert(up, child, before)?;
        Ok(v)
    };
    create_element |vm, _n, a| {
        let tag = vm.text_arg(a, 0)?;
        vm.ask(Ask::Element(&tag))
    };
    create_text_node |vm, _n, a| {
        let text = vm.text_arg(a, 0)?;
        vm.ask(Ask::TextNode(&text))
    };
    create_comment |vm, _n, a| {
        let text = vm.text_arg(a, 0)?;
        vm.ask(Ask::Comment(&text))
    };
    create_fragment |vm, _n, _a| vm.ask(Ask::Fragment);
    by_id |vm, _n, a| {
        let id = vm.text_arg(a, 0)?;
        vm.ask(Ask::ById(&id))
    };
}

methods! { Classes
    class_add |vm, n, a| {
        let mut list = vm.classes(n)?;
        for i in 0..a.len() {
            let name = vm.text_arg(a, i)?;
            if !list.contains(&name) {
                list.push(name);
            }
        }
        vm.set_classes(n, &list)?;
        Ok(Value::UNDEFINED)
    };
    class_remove |vm, n, a| {
        let mut list = vm.classes(n)?;
        for i in 0..a.len() {
            let name = vm.text_arg(a, i)?;
            list.retain(|c| *c != name);
        }
        if vm.attr(n, "class")?.is_some() {
            vm.set_classes(n, &list)?;
        }
        Ok(Value::UNDEFINED)
    };
    class_toggle |vm, n, a| {
        let (name, mut list) = (vm.text_arg(a, 0)?, vm.classes(n)?);
        let has = list.contains(&name);
        let want = match a.get(1) {
            Some(&v) if v != Value::UNDEFINED => vm.truthy(v),
            _ => !has,
        };
        if want != has {
            match want {
                true => list.push(name),
                false => list.retain(|c| *c != name),
            }
            vm.set_classes(n, &list)?;
        }
        Ok(Value::bool(want))
    };
    class_replace |vm, n, a| {
        let (old, new, mut list) = (vm.text_arg(a, 0)?, vm.text_arg(a, 1)?, vm.classes(n)?);
        let Some(at) = list.iter().position(|c| *c == old) else { return Ok(Value::FALSE) };
        list[at] = new.clone();
        let first = list.iter().position(|c| *c == new);
        let mut i = 0;
        list.retain(|c| {
            i += 1;
            *c != new || Some(i - 1) == first
        });
        vm.set_classes(n, &list)?;
        Ok(Value::TRUE)
    };
    class_contains |vm, n, a| {
        let name = vm.text_arg(a, 0)?;
        Ok(Value::bool(vm.classes(n)?.contains(&name)))
    };
    class_item |vm, n, a| {
        let at = vm.to_number(a.first().copied().unwrap_or(Value::UNDEFINED))?;
        let list = vm.classes(n)?;
        Ok(match list.get(at as usize).filter(|_| at >= 0.0) {
            Some(c) => vm.str_value(c),
            None => Value::NULL,
        })
    };
    class_text |vm, n, _a| get_attr(vm, n, "class");
}

/// `style.getPropertyValue(name)`, for both kinds of style.
pub(crate) fn style_get(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let name = vm.text_arg(a, 0)?;
    let ask = match vm.node_of(this, View::Style) {
        Ok(node) => Ask::Style { node, name: &name },
        Err(_) => Ask::Computed { node: vm.node_of(this, View::Computed)?, name: &name },
    };
    match vm.ask(ask)? {
        v if v.is_str() => Ok(v),
        _ => Ok(vm.str_value("")),
    }
}

methods! { Style
    style_set |vm, n, a| {
        let (name, value) = (vm.text_arg(a, 0)?, vm.text_arg(a, 1)?);
        let word = if a.len() > 2 { vm.text_arg(a, 2)? } else { String::new() };
        let important = word.eq_ignore_ascii_case("important");
        if important || word.is_empty() {
            vm.ask(Ask::SetStyle { node: n, name: &name, value: &value, important })?;
        }
        Ok(Value::UNDEFINED)
    };
    style_remove |vm, n, a| {
        let name = vm.text_arg(a, 0)?;
        let old = vm.ask_text(Ask::Style { node: n, name: &name })?;
        vm.ask(Ask::SetStyle { node: n, name: &name, value: "", important: false })?;
        Ok(vm.str_value(&old))
    };
}

/// `getComputedStyle(el)`
pub(crate) fn computed_style(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let node = vm.node_of(a.first().copied().unwrap_or(Value::UNDEFINED), View::Itself)?;
    Ok(vm.view(node, View::Computed))
}
