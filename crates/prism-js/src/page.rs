// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The window a page's scripts run in: what `lib/page/` needs from Rust.
//!
//! An engine by itself knows the language, and nodes in a plain form.
//! [`Engine::open_window`] adds the rest of a browser's window, most of it
//! written in JavaScript. From then on the engine tells the library what
//! happens (events, files that came, changes to the page) by calling the
//! functions it gave for that: its hooks.

use crate::builtins::{NATIVES, arg, native_id};
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::host::{Answer, Ask, DOCUMENT, Given, LAYOUT_PROPS, NodeId, Step};
use crate::node::{ROWS, View};
use crate::value::Value;
use std::collections::HashMap;
use std::rc::Rc;

type Got = Result<Value, Throw>;

/// The window's library: one function, in parts.
const LIBRARY: &str = concat!(
    "const window = globalThis, document = window.document;",
    include_str!("lib/page/events.js"),
    include_str!("lib/page/nodes.js"),
    include_str!("lib/page/forms.js"),
    include_str!("lib/page/net.js"),
    include_str!("lib/page/shared.js"),
    include_str!("lib/page/canvas.js"),
    include_str!("lib/page/webgl.js"),
    include_str!("lib/page/canvas-page.js"),
    include_str!("lib/page/connect.js"),
    include_str!("lib/page/data.js"),
    include_str!("lib/page/wasm.js"),
    include_str!("lib/page/modules.js"),
    include_str!("lib/page/window.js"),
);

/// That of a worker, which has no page.
const WORKER: &str = concat!(
    "const window = globalThis;",
    include_str!("lib/page/events.js"),
    include_str!("lib/page/net.js"),
    include_str!("lib/page/shared.js"),
    include_str!("lib/page/canvas.js"),
    include_str!("lib/page/webgl.js"),
    include_str!("lib/page/connect.js"),
    include_str!("lib/page/data.js"),
    include_str!("lib/page/wasm.js"),
    include_str!("lib/page/modules.js"),
    include_str!("lib/page/worker.js"),
);

/// The state of an open window.
#[derive(Default)]
pub(crate) struct WindowState {
    pub open: bool,
    hooks: HashMap<String, Value>,
    /// What nodes of each name are made with, and the lists of them.
    protos: HashMap<String, Value>,
    lists: Option<[Value; 2]>,
    /// Somebody wants to hear of every change to the page.
    watching: bool,
    /// Counts the changes to the page, so lists know when they are old.
    version: u64,
}

impl WindowState {
    /// Every value in here, for the garbage collector.
    pub fn values(&self) -> impl Iterator<Item = Value> + '_ {
        let maps = self.hooks.values().chain(self.protos.values());
        maps.chain(self.lists.iter().flatten()).copied()
    }
}

/// A list of nodes that follows the page, or a fixed one.
pub(crate) struct List {
    node: NodeId,
    what: Items,
    seen: u64,
    items: Rc<[NodeId]>,
}

enum Items {
    Fixed,
    Children { elements: bool },
    Select(String),
}

/// What is known of a change before it is made.
enum Change {
    /// Children come or go: their parent, those that come, their old
    /// parent, and those that go.
    Children {
        parent: NodeId,
        come: Vec<NodeId>,
        was: Option<NodeId>,
        go: Vec<NodeId>,
    },
    Attribute {
        node: NodeId,
        name: String,
        old: Option<String>,
    },
    Text {
        node: NodeId,
        old: String,
    },
}

/// The attributes that make an element fetch something.
const FETCHING: [&str; 3] = ["src", "srcset", "href"];

impl Engine {
    /// Makes this engine a page's: loads the window's library. Do it
    /// before the first script.
    pub fn open_window(&mut self) {
        self.window.open = true;
        self.opts.share = true;
        crate::builtins::load_source(self, "L", LIBRARY, self.library);
    }

    /// Makes this engine a worker's, and runs `source` in it. Its host is
    /// asked for nothing of a page.
    pub fn open_worker(&mut self, source: &str, module: bool) {
        self.window.open = true;
        self.opts.share = true;
        crate::builtins::load_source(self, "L", WORKER, self.library);
        self.fuel = self.opts.fuel;
        let source = self.str_value(source);
        if let Err(e) = self.ask_hook("start", &[source, Value::bool(module)]) {
            self.complain(e);
        }
        self.end_turn();
    }

    pub(crate) fn has_hook(&self, name: &str) -> Option<Value> {
        self.window.hooks.get(name).copied()
    }

    /// Calls the library's function for `name`, if it has one. What goes
    /// wrong in it is an error of the library, and printed.
    fn hook(&mut self, name: &str, args: &[Value]) -> Value {
        let Some(&f) = self.window.hooks.get(name) else { return Value::UNDEFINED };
        let held = self.temp.len();
        self.temp.extend(args);
        let done = self.call_value(f, Value::UNDEFINED, args);
        self.temp.truncate(held);
        done.unwrap_or_else(|e| {
            if let Err(e) = self.finish(Err(e)) {
                self.print(&e.to_string());
            }
            Value::UNDEFINED
        })
    }

    /// Tells the page of an error nobody caught.
    pub(crate) fn complain(&mut self, e: Throw) {
        match e {
            Throw::Value(v) if self.window.hooks.contains_key("error") => {
                self.hook("error", &[v]);
            }
            e => {
                if let Err(e) = self.finish(Err(e)) {
                    self.print(&e.to_string());
                }
            }
        }
    }

    /// Tells the page of a promise that failed with nobody to hear it.
    /// Whether the page's library took care of it.
    pub(crate) fn complain_of_promise(&mut self, reason: Value) -> bool {
        let there = self.window.hooks.contains_key("unhandled");
        if there {
            self.hook("unhandled", &[reason]);
        }
        there
    }

    /// Something happened at a node, or at the window for `None`. `fields`
    /// is an object in JSON with more about it. Returns whether the usual
    /// thing may follow.
    pub fn fire(&mut self, node: Option<NodeId>, kind: &str, bubbles: bool, fields: &str) -> bool {
        self.fuel = self.opts.fuel;
        self.window.version += 1;
        let at = node.map_or(Value::NULL, |n| self.node_value(n));
        let held = self.temp.len();
        self.temp.push(at);
        let kind = self.str_value(kind);
        self.temp.push(kind);
        let fields = self.str_value(fields);
        let went = self.hook("fire", &[at, kind, Value::bool(bubbles), fields]);
        self.temp.truncate(held);
        self.end_turn();
        went != Value::FALSE
    }

    /// The answer to something a script asked the network for came:
    /// `about` is its description in JSON, or empty if it failed.
    pub fn arrived(&mut self, id: u32, about: &str, body: Vec<u8>) {
        self.fuel = self.opts.fuel;
        let body = self.new_bytes(body);
        self.temp.push(body);
        let about = self.str_value(about);
        self.hook("arrived", &[Value::num(id.into()), about, body]);
        self.temp.pop();
        self.end_turn();
    }

    /// Something came that the scripts did not ask for with an address, like
    /// a message from a worker: what, from which, and its bytes.
    pub fn heard(&mut self, what: &str, id: u32, text: &str, body: Vec<u8>) {
        self.fuel = self.opts.fuel;
        let body = self.new_bytes(body);
        self.temp.push(body);
        let (what, text) = (self.str_value(what), self.str_value(text));
        self.hook("heard", &[what, Value::num(id.into()), text, body]);
        self.temp.pop();
        self.end_turn();
    }

    /// Asks one of the library's functions, whose errors are the script's.
    pub(crate) fn ask_hook(&mut self, name: &str, args: &[Value]) -> Got {
        match self.window.hooks.get(name) {
            Some(&f) => self.call_value(f, Value::UNDEFINED, args),
            None => Ok(Value::UNDEFINED),
        }
    }

    /// Runs a script of the page, as the `<script>` element `node`: a
    /// classic one, a module or an import map.
    pub fn run_script(&mut self, node: NodeId, source: &str) {
        self.fuel = self.opts.fuel;
        self.window.version += 1;
        let el = self.node_value(node);
        self.temp.push(el);
        let source = self.str_value(source);
        self.hook("script", &[el, source]);
        self.temp.pop();
        self.end_turn();
    }

    /// Calls one of the library's other hooks with a number, giving a
    /// number, or `None` for anything else.
    pub fn tell(&mut self, name: &str, n: f64) -> Option<f64> {
        self.fuel = self.opts.fuel;
        self.window.version += 1;
        let v = self.hook(name, &[Value::num(n)]);
        self.end_turn();
        v.is_num().then(|| v.as_num())
    }

    /// The prototype for a node of the page.
    pub(crate) fn proto_for(&mut self, node: NodeId) -> Value {
        let usual = self.intr.node;
        if self.window.protos.is_empty() {
            return usual;
        }
        let Answer::Text(name) = self.page(Ask::More { what: "class", node, text: "" }) else {
            return usual;
        };
        let known = |n: &str| self.window.protos.get(n).copied();
        let or = match name.as_bytes().first() {
            Some(b'#') => None,
            _ if name.starts_with("svg:") => known("#svg"),
            _ if name.contains('-') => known("#html"),
            _ => known("#unknown"),
        };
        known(&name).or(or).unwrap_or(usual)
    }

    /// Makes a list of nodes; it stays the same whatever the page does.
    pub(crate) fn fixed_list(&mut self, items: Vec<NodeId>) -> Value {
        self.new_list(DOCUMENT, Items::Fixed, items, 0)
    }

    fn new_list(&mut self, node: NodeId, what: Items, items: Vec<NodeId>, class: usize) -> Value {
        let proto = self.window.lists.map_or(self.intr.object, |l| l[class]);
        let list = List { node, what, seen: u64::MAX, items: items.into() };
        self.heap.new_obj(proto, Kind::List(Box::new(list)))
    }

    /// The nodes in a list now.
    pub(crate) fn list_items(&mut self, i: u32) -> Rc<[NodeId]> {
        let version = self.window.version;
        let Kind::List(l) = &self.heap.obj(i).kind else { return Rc::from([]) };
        if l.seen == version || matches!(l.what, Items::Fixed) {
            return l.items.clone();
        }
        let node = l.node;
        let answer = match &l.what {
            Items::Select(s) => {
                let s = s.clone();
                self.page(Ask::Select { node, selectors: &s })
            }
            Items::Children { elements } => {
                let elements = *elements;
                self.page(Ask::Children { node, elements })
            }
            Items::Fixed => unreachable!("done above"),
        };
        let items: Rc<[NodeId]> = match answer {
            Answer::Nodes(list) => list.into(),
            _ => Rc::from([]),
        };
        if let Kind::List(l) = &mut self.heap.obj_mut(i).kind {
            (l.items, l.seen) = (items.clone(), version);
        }
        items
    }

    fn children(&mut self, node: NodeId) -> Vec<NodeId> {
        match self.page_now(Ask::Children { node, elements: false }) {
            Answer::Nodes(list) => list,
            _ => Vec::new(),
        }
    }

    fn step_now(&mut self, node: NodeId, step: Step) -> Option<NodeId> {
        match self.page_now(Ask::Step { node, step, elements: false }) {
            Answer::Node(n) => Some(n),
            _ => None,
        }
    }

    fn text_now(&mut self, ask: Ask) -> Option<String> {
        match self.page_now(ask) {
            Answer::Text(s) => Some(s),
            _ => None,
        }
    }

    /// Makes a change to the page, or asks it something. A change is told
    /// to the library if it wants to hear of it.
    pub(crate) fn page(&mut self, ask: Ask) -> Answer {
        if !self.window.open {
            return self.page_now(ask);
        }
        let changes = matches!(
            ask,
            Ask::Insert { .. }
                | Ask::Remove(_)
                | Ask::SetAttr { .. }
                | Ask::SetStyle { .. }
                | Ask::SetText { .. }
        );
        if !changes {
            return self.page_now(ask);
        }
        self.window.version += 1;
        let change = self.before(&ask);
        let answer = self.page_now(ask);
        if let Some(change) = change.filter(|_| !matches!(answer, Answer::Error(..))) {
            self.after(change);
        }
        answer
    }

    fn before(&mut self, ask: &Ask) -> Option<Change> {
        let watching = self.window.watching;
        match *ask {
            Ask::Insert { node, child, .. } => {
                let loads = Ask::More { what: "loads", node: child, text: "" };
                if !watching && self.page_now(loads) == Answer::Nothing {
                    return None;
                }
                let whole = self.page_now(Ask::Kind(child)) != Answer::Number(11);
                let come = if whole { vec![child] } else { self.children(child) };
                let was = if whole { self.step_now(child, Step::Parent) } else { None };
                Some(Change::Children { parent: node, come, was, go: Vec::new() })
            }
            Ask::Remove(child) if watching => {
                let parent = self.step_now(child, Step::Parent)?;
                Some(Change::Children { parent, come: Vec::new(), was: None, go: vec![child] })
            }
            Ask::SetAttr { node, name, .. } if watching || FETCHING.contains(&name) => {
                let old = self.text_now(Ask::Attr { node, name });
                Some(Change::Attribute { node, name: name.to_ascii_lowercase(), old })
            }
            Ask::SetStyle { node, .. } if watching => {
                let old = self.text_now(Ask::Attr { node, name: "style" });
                Some(Change::Attribute { node, name: "style".into(), old })
            }
            Ask::SetText { node, .. } if watching => match self.page_now(Ask::Kind(node)) {
                Answer::Number(3 | 8) => {
                    let old = self.text_now(Ask::Text(node)).unwrap_or_default();
                    Some(Change::Text { node, old })
                }
                _ => {
                    let go = self.children(node);
                    Some(Change::Children { parent: node, come: Vec::new(), was: None, go })
                }
            },
            _ => None,
        }
    }

    fn after(&mut self, change: Change) {
        let held = self.temp.len();
        match change {
            Change::Attribute { node, name, old } => {
                let new = self.text_now(Ask::Attr { node, name: &name });
                let el = self.node_value(node);
                self.temp.push(el);
                let kind = self.str_value("attributes");
                let name = self.str_value(&name);
                let [old, new] = [old, new].map(|t| t.map_or(Value::NULL, |t| self.str_value(&t)));
                self.hook("changed", &[kind, el, name, old, new]);
            }
            Change::Text { node, old } => {
                let el = self.node_value(node);
                let (kind, old) = (self.str_value("text"), self.str_value(&old));
                self.hook("changed", &[kind, el, old]);
            }
            Change::Children { parent, mut come, was, go } => {
                if !go.is_empty() && come.is_empty() {
                    // Text put in place of what was there.
                    let now = self.children(parent);
                    if now.len() == 1 && !go.contains(&now[0]) && go.len() != 1 {
                        come = now;
                    }
                }
                let before = come.first().and_then(|&n| self.step_now(n, Step::Previous));
                let next = come.last().and_then(|&n| self.step_now(n, Step::Next));
                let nodes = [parent].into_iter().chain(was);
                let nodes: Vec<Value> = nodes.map(|n| self.node_value(n)).collect();
                self.temp.extend(&nodes);
                let come = self.fixed_list(come);
                self.temp.push(come);
                let none = self.fixed_list(Vec::new());
                self.temp.push(none);
                let go = self.fixed_list(go);
                self.temp.push(go);
                let [before, next] =
                    [before, next].map(|n| n.map_or(Value::NULL, |n| self.node_value(n)));
                self.temp.extend([before, next]);
                let kind = self.str_value("children");
                if let Some(&was) = nodes.get(1) {
                    self.hook("changed", &[kind, was, none, come, Value::NULL, Value::NULL]);
                }
                self.hook("changed", &[kind, nodes[0], come, go, before, next]);
            }
        }
        self.temp.truncate(held);
    }

    fn held(&mut self, name: &str, at: usize) -> Value {
        let kind = Kind::Held(native_id(name), Value::num(at as f64));
        self.heap.new_obj(self.intr.function, kind)
    }
}

// ----- for the library -----

/// `N.on(name, f)`: gives the function for a hook.
pub(crate) fn on(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let name = vm.to_rust_string(arg(a, 0))?;
    vm.window.hooks.insert(name, arg(a, 1));
    Ok(Value::UNDEFINED)
}

/// `N.ask(what, node, text)`: anything else the page can say or do.
pub(crate) fn ask(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let what = vm.to_rust_string(arg(a, 0))?;
    let node = match arg(a, 1) {
        v if v.is_nullish() => DOCUMENT,
        v => vm.node_of(v, View::Itself)?,
    };
    let text = match arg(a, 2) {
        Value::UNDEFINED => String::new(),
        v => vm.to_rust_string(v)?,
    };
    vm.spend(text.len())?;
    vm.ask(Ask::More { what: &what, node, text: &text })
}

/// `N.send(about, bytes)`: asks the network. `N.sendNow` waits for the
/// answer: `[about, bytes]`.
pub(crate) fn send(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let about = vm.to_rust_string(arg(a, 0))?;
    let body = vm.bytes(arg(a, 1)).to_vec();
    if vm.replaying.is_none() {
        vm.host.send(&about, body);
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn send_now(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let about = vm.to_rust_string(arg(a, 0))?;
    let body = vm.bytes(arg(a, 1)).to_vec();
    let (about, body) = vm.host.send_now(&about, body);
    let about = vm.str_value(&about);
    let body = vm.new_bytes(body);
    Ok(vm.new_array(vec![about, body]))
}

/// `N.work(what, text, bytes)`: has the browser do something with bytes:
/// `[text, bytes]`, or null if it cannot.
pub(crate) fn work(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let (what, text) = (vm.to_rust_string(arg(a, 0))?, vm.to_rust_string(arg(a, 1))?);
    let body = vm.bytes(arg(a, 2)).to_vec();
    vm.spend(body.len() / 16)?;
    let Some((text, body)) = vm.host.work(&what, &text, body) else {
        return Ok(Value::NULL);
    };
    let text = vm.str_value(&text);
    let body = vm.new_bytes(body);
    Ok(vm.new_array(vec![text, body]))
}

/// `N.draw(canvas, numbers, texts)`: draws on the canvas of that number.
pub(crate) fn draw(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let id = vm.to_number(arg(a, 0))? as u32;
    let list = |vm: &Engine, v: Value| match v.as_obj().map(|i| &vm.heap.obj(i).kind) {
        Some(Kind::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    let number = |v: Value| if v.is_num() { v.as_num() } else { f64::NAN };
    let ops: Vec<f64> = list(vm, arg(a, 1)).into_iter().map(number).collect();
    let mut texts = Vec::new();
    for v in list(vm, arg(a, 2)) {
        texts.push(vm.to_rust_string(v)?);
    }
    vm.spend(ops.len())?;
    vm.host.draw(id, &ops, &texts);
    Ok(Value::UNDEFINED)
}

/// `N.gl(canvas, call, ...)`: a call of WebGL. What it is given may come in
/// any order: numbers, a text, and bytes: a buffer, a view, or a list of
/// numbers, which goes as fractions of four bytes.
pub(crate) fn gl(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let (id, op) = (vm.to_number(arg(a, 0))?, vm.to_number(arg(a, 1))?);
    let mut n = [0.0; 24];
    let mut count = 0;
    let (mut text, mut data, mut long) = (String::new(), None, Vec::new());
    for &v in a.iter().skip(2) {
        let number = if v.is_num() {
            v.as_num()
        } else if v.is_str() {
            text = vm.to_rust_string(v)?;
            continue;
        } else if let Some(i) = v.as_obj() {
            match &vm.heap.obj(i).kind {
                Kind::View(view) => {
                    let len = vm.view_len(view) * view.item.size();
                    data = Some((view.buffer, view.offset, len));
                }
                Kind::Bytes(b) => data = Some((v, 0, b.len())),
                Kind::Array(items) => {
                    for v in items.clone() {
                        let n = vm.to_number(v)? as f32;
                        long.extend(n.to_le_bytes());
                    }
                }
                _ => {}
            }
            continue;
        } else {
            f64::from(u8::from(v == Value::TRUE))
        };
        if count < n.len() {
            n[count] = number;
            count += 1;
        }
    }
    let bytes = match data {
        Some((buffer, from, len)) => match buffer.as_obj().map(|i| &vm.heap.obj(i).kind) {
            Some(Kind::Bytes(b)) => b.get(from..from + len).unwrap_or(&[]),
            _ => &[],
        },
        None => &long[..],
    };
    let spent = bytes.len() / 64;
    let given = vm.host.gl(id as u32, op as u32, &n[..count], &text, bytes);
    vm.spend(spent)?;
    Ok(match given {
        Given::Nothing => Value::UNDEFINED,
        Given::Number(n) => Value::num(n),
        Given::Numbers(all) => vm.new_array(all.into_iter().map(Value::num).collect()),
        Given::Text(s) => vm.str_value(&s),
        Given::Bytes(b) => vm.new_bytes(b),
    })
}

/// `N.id(node)` and `N.node(id)`
pub(crate) fn id(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    vm.node_of(arg(a, 0), View::Itself).map(|n| Value::num(n.into()))
}

pub(crate) fn node(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let n = vm.to_number(arg(a, 0))?;
    Ok(vm.node_value(n as u32))
}

/// `N.isNode(v)`
pub(crate) fn is_node(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let kind = arg(a, 0).as_obj().map(|i| &vm.heap.obj(i).kind);
    Ok(Value::bool(matches!(kind, Some(Kind::Node(_, View::Itself)))))
}

/// `N.report(e)`: prints an error nobody caught.
pub(crate) fn report(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if let Err(e) = vm.finish(Err(Throw::Value(arg(a, 0)))) {
        vm.print(&e.to_string());
    }
    Ok(Value::UNDEFINED)
}

/// `N.run(code)`: runs a script of the page.
pub(crate) fn run(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let code = vm.to_rust_string(arg(a, 0))?;
    vm.evaluate(&code)
}

/// `N.compile(params, body)`: a function out of text.
pub(crate) fn compile(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let (params, body) = (vm.to_rust_string(arg(a, 0))?, vm.to_rust_string(arg(a, 1))?);
    vm.function_from(&params, &body)
}

/// `N.module(source)`: `[run, from, stars]`.
pub(crate) fn module(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let source = vm.to_rust_string(arg(a, 0))?;
    let first = vm.funcs.len() as u32;
    let read = crate::ready::module(&source).and_then(|m| {
        let func = crate::compiler::compile_module(&mut vm.heap, &m, first)?;
        Ok((func, m.from.clone(), m.stars.clone()))
    });
    let (func, from, stars) = match read {
        Ok(read) => read,
        Err(e) => return Err(vm.error(ErrKind::Syntax, &e.to_string())),
    };
    vm.register(&func);
    let kind = Kind::Closure { func, env: Value::UNDEFINED, this: Value::UNDEFINED };
    let run = vm.heap.new_obj(vm.intr.function, kind);
    let from = from.iter().map(|s| vm.str_value(s)).collect();
    let from = vm.new_array(from);
    let stars = vm.new_array(stars.into_iter().map(|n| Value::num(n as f64)).collect());
    Ok(vm.new_array(vec![run, from, stars]))
}

/// `N.nodeProto(name, prototype)`: what nodes of that name are.
pub(crate) fn node_proto(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let name = vm.to_rust_string(arg(a, 0))?;
    vm.window.protos.insert(name, arg(a, 1));
    Ok(Value::UNDEFINED)
}

pub(crate) fn list_protos(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    vm.window.lists = Some([arg(a, 0), arg(a, 1)]);
    Ok(Value::UNDEFINED)
}

/// `N.live(node, what, selectors)`: a list that follows the page. `what`
/// is 0 for a node list and 1 for a collection of what `selectors` finds,
/// 2 for all children and 3 for the elements among them.
pub(crate) fn live(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let node = vm.node_of(arg(a, 0), View::Itself)?;
    let (items, class) = match vm.to_number(arg(a, 1))? as u32 {
        2 => (Items::Children { elements: false }, 0),
        3 => (Items::Children { elements: true }, 1),
        n => (Items::Select(vm.to_rust_string(arg(a, 2))?), n.min(1) as usize),
    };
    Ok(vm.new_list(node, items, Vec::new(), class))
}

/// `N.watch(on)`: whether the library hears of every change.
pub(crate) fn watch(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    vm.window.watching = vm.truthy(arg(a, 0));
    Ok(Value::UNDEFINED)
}

/// `N.rows()`: every property of nodes, as `[name, on, get, set]`.
pub(crate) fn rows(vm: &mut Engine, _: Value, _: &[Value]) -> Got {
    let mut all = Vec::new();
    let names = LAYOUT_PROPS.iter().map(|p| (p.0, "element", p.0.starts_with("scrollT")));
    let names = names.chain(ROWS.iter().map(|r| (r.name, r.place(), r.settable())));
    for (at, (name, on, settable)) in names.enumerate() {
        let (name, on) = (vm.str_value(name), vm.str_value(on));
        let get = vm.held("nodeGet", at);
        let set = if settable { vm.held("nodeSet", at) } else { Value::UNDEFINED };
        let row = vm.new_array(vec![name, on, get, set]);
        all.push(row);
    }
    debug_assert!(NATIVES.len() < u16::MAX as usize);
    Ok(vm.new_array(all))
}

pub(crate) fn node_get(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    let at = vm.held.as_num() as usize;
    let n = vm.node_of(this, View::Itself)?;
    if let Some((_, q)) = LAYOUT_PROPS.get(at) {
        return Ok(Value::num(vm.refract(n, *q)));
    }
    ROWS[at - LAYOUT_PROPS.len()].read(vm, n)
}

pub(crate) fn node_set(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let at = vm.held.as_num() as usize;
    let n = vm.node_of(this, View::Itself)?;
    if let Some(row) = at.checked_sub(LAYOUT_PROPS.len()) {
        ROWS[row].write(vm, n, arg(a, 0))?;
    }
    Ok(Value::UNDEFINED)
}
