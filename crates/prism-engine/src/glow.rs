// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM JS, plugged in: each page's scripts run in a Glow engine whose
//! host is the page's [`Window`].

use crate::{Doc, Event, Script, ScriptMaker, Window};
use prism_dom::{Dom, Namespace, NodeId as DomId, NodeKind};
use prism_js::{Answer, Ask, Engine as Js, Host, JsError, Layout, NodeId, Options, Rect, Step};

/// Calls and loop turns a page's scripts may make in all, so a page that
/// loops forever stops instead of holding up the engine.
const FUEL: u64 = 1 << 30;
/// Bytes a page's scripts may keep alive.
const MEMORY: usize = 256 << 20;

/// Makes a Glow engine for each page.
pub fn glow() -> ScriptMaker {
    Box::new(|window: Window| {
        let opts = Options {
            fuel: FUEL,
            memory_limit: MEMORY,
            lazy: true,
            ..Options::default()
        };
        let mut js = Js::new(Box::new(Page(window.clone())), opts);
        js.open_window();
        Box::new(Glow { js, window }) as Box<dyn Script>
    })
}

struct Glow {
    js: Js,
    /// Where errors of listeners and timers go.
    window: Window,
}

impl Script for Glow {
    fn run(&mut self, source: &str) -> Result<(), String> {
        self.js.run(source).map(|_| ()).map_err(|e| e.to_string())
    }

    fn event(&mut self, event: &Event) -> bool {
        let mouse = event.mouse.map(|[x, y]| {
            format!("\"clientX\":{x},\"clientY\":{y},\"screenX\":{x},\"screenY\":{y}")
        });
        let more: Vec<&str> = (mouse.as_deref().into_iter())
            .chain(event.more.as_deref())
            .collect();
        let more = match more.is_empty() {
            true => String::new(),
            false => format!("{{{}}}", more.join(",")),
        };
        self.js.fire(event.node, event.kind, event.bubbles, &more)
    }

    fn tick(&mut self, now: f64) {
        let errors = self.js.run_timers(now);
        self.report(errors);
    }

    fn next_tick(&self) -> Option<f64> {
        self.js.next_timer()
    }

    fn ready(&mut self, state: &'static str) {
        self.js.set_ready(state);
    }

    fn run_element(&mut self, node: u32, source: &str) -> Result<(), String> {
        self.js.run_script(node, source);
        Ok(())
    }

    fn arrived(&mut self, id: u32, about: &str, body: Vec<u8>) {
        self.js.arrived(id, about, body);
    }

    fn heard(&mut self, what: &str, id: u32, text: &str, body: Vec<u8>) {
        self.js.heard(what, id, text, body);
    }

    fn tell(&mut self, what: &str, n: f64) -> Option<f64> {
        self.js.tell(what, n)
    }
}

impl Glow {
    fn report(&self, errors: Vec<JsError>) {
        for e in errors {
            self.window.print(&e.to_string());
        }
    }
}

/// The host Glow asks: the page's window.
struct Page(Window);

impl Host for Page {
    fn print(&mut self, line: &str) {
        self.0.print(line);
    }

    /// `offset...` and `getBoundingClientRect()` read the border box,
    /// `client...` and `scroll...Width/Height` the padding box. Boxes do
    /// not scroll inside yet, so `scrollTop` and `scrollLeft` are 0.
    fn refract(&mut self, node: NodeId, q: Layout) -> Rect {
        use Layout::*;
        let r = match q {
            OffsetWidth | OffsetHeight | OffsetTop | OffsetLeft => self.0.rect(node),
            BoundingRect => self.0.shown_rect(node),
            ClientWidth | ClientHeight | ScrollWidth | ScrollHeight => self.0.padding_rect(node),
            ScrollTop | ScrollLeft => None,
        };
        r.map_or(Rect::default(), |[x, y, w, h]| Rect {
            x: x.into(),
            y: y.into(),
            width: w.into(),
            height: h.into(),
        })
    }

    #[cfg(feature = "net")]
    fn send(&mut self, about: &str, body: Vec<u8>) {
        let mut doc = self.0.0.borrow_mut();
        let doc = &mut *doc;
        if let (Some(web), Some(base)) = (&mut doc.web, &doc.base) {
            web.send(base, about, body);
        }
    }

    #[cfg(feature = "net")]
    fn send_now(&mut self, about: &str, body: Vec<u8>) -> (String, Vec<u8>) {
        let doc = self.0.0.borrow();
        match (&doc.web, &doc.base) {
            (Some(web), Some(base)) => web.send_now(base, about, body),
            _ => Default::default(),
        }
    }

    fn work(&mut self, what: &str, text: &str, body: Vec<u8>) -> Option<(String, Vec<u8>)> {
        let mut doc = self.0.0.borrow_mut();
        if what == "picture" {
            let (url, mime) = text.split_once('\n')?;
            #[cfg(feature = "net")]
            doc.pictures.put(url, crate::load::ready(&body, mime, ""));
            #[cfg(not(feature = "net"))]
            doc.pictures.add_file(url, &body, mime);
            return Some(Default::default());
        }
        #[cfg(feature = "net")]
        if crate::web::WORK.contains(&what) {
            let doc = &mut *doc;
            let (url, base) = (doc.url.as_ref()?, doc.base.as_ref()?);
            let from = crate::web::From { url, base };
            return doc.web.as_mut()?.work(&from, what, text, body);
        }
        let went = doc.canvases.work(what, text, &body);
        // Text looks different with a new font, and one that is asked for
        // is fetched with what the page shows.
        if what == "font" || (what == "fonthere" && went.is_none()) {
            doc.page = None;
        }
        went
    }

    fn draw(&mut self, id: u32, ops: &[f64], texts: &[String]) {
        let mut doc = self.0.0.borrow_mut();
        with_album(&mut doc, |canvases, album| {
            canvases.draw(id, ops, texts, Some(album));
        });
    }

    #[cfg(feature = "webgl")]
    fn gl(&mut self, id: u32, op: u32, n: &[f64], text: &str, data: &[u8]) -> prism_js::Given {
        let mut doc = self.0.0.borrow_mut();
        if op != crate::glass::PICTURE {
            return doc.canvases.gl(id, op, n, text, data, None);
        }
        with_album(&mut doc, |canvases, album| {
            canvases.gl(id, op, n, text, data, Some(album))
        })
    }

    fn page(&mut self, ask: Ask) -> Answer {
        let mut doc = self.0.0.borrow_mut();
        answer(&mut doc, ask).unwrap_or(Answer::Nothing)
    }
}

/// Calls `f` with the page's canvases, and the pictures they may show.
fn with_album<T>(
    doc: &mut Doc,
    f: impl FnOnce(&mut crate::canvas::Canvases, crate::canvas::Album) -> T,
) -> T {
    #[cfg(feature = "net")]
    let own = {
        let (url, base) = (doc.url.clone(), doc.base.clone());
        move |name: &str| match (&url, &base) {
            _ if name.starts_with("data:") || name.starts_with("blob:") => true,
            (Some(url), Some(base)) => {
                prism_net::resolve(base, name).is_some_and(|to| to.origin() == url.origin())
            }
            _ => true,
        }
    };
    #[cfg(not(feature = "net"))]
    let own = |_: &str| true;
    let album = crate::canvas::Album {
        pictures: &mut doc.pictures,
        own: &own,
    };
    f(&mut doc.canvases, album)
}

/// Answers one question about the page, or makes one change to it. `None`
/// is no answer: there is no such node or value.
fn answer(doc: &mut Doc, ask: Ask) -> Option<Answer> {
    let number = |n: usize| n as u32;
    let node = |n: DomId| Answer::Node(number(n.index()));
    let nodes = |list: Vec<DomId>| {
        let list = list.into_iter().map(|n| number(n.index()));
        Answer::Nodes(list.collect())
    };
    let element = |dom: &Dom, n: DomId| dom.kind(n) == NodeKind::Element;
    let bad = |selectors: &str| {
        let what = format!("'{selectors}' is not a valid selector");
        Answer::Error("SyntaxError".into(), what)
    };
    // A script that writes in a `<style>` means what it writes, and not what
    // was fetched for it before.
    let writes_in = match ask {
        Ask::Insert { node, .. } | Ask::SetText { node, .. } => Some(node),
        Ask::Remove(n) => {
            let up = doc.dom.node_at(n).and_then(|n| doc.dom.parent(n));
            up.map(|n| number(n.index()))
        }
        _ => None,
    };
    if let Some(n) = writes_in.and_then(|n| doc.dom.node_at(n))
        && doc.dom.loaded(n).is_some()
        && doc.dom.name(n) == "style"
    {
        doc.dom.drop_loaded(n);
    }
    if let Ask::More { what, node, text } = ask {
        return crate::more::more(doc, what, node, text);
    }
    if let Ask::Read { node: n, html } = ask {
        let made = doc.dom.fragment_from_html(html, doc.dom.node_at(n)?);
        crate::more::keep_still(doc, made);
        return Some(node(made));
    }
    let dom = &mut doc.dom;
    Some(match ask {
        Ask::More { .. } | Ask::Read { .. } => return None,
        Ask::AttrNames(n) => {
            let names: Vec<&str> = dom.attrs(dom.node_at(n)?).map(|a| a.0).collect();
            Answer::Text(names.join("\n"))
        }
        Ask::ById(id) => node(dom.element_by_id(id)?),
        Ask::First { node: n, selectors } => {
            match prism_css::select_first(dom, dom.node_at(n)?, selectors) {
                Some(found) => node(found?),
                None => bad(selectors),
            }
        }
        Ask::Select { node: n, selectors } => {
            match prism_css::select_in(dom, dom.node_at(n)?, selectors) {
                Some(list) => nodes(list),
                None => bad(selectors),
            }
        }
        Ask::Matches { node: n, selectors } => {
            match prism_css::matches(dom, dom.node_at(n)?, selectors) {
                Some(fits) => Answer::Number(fits.into()),
                None => bad(selectors),
            }
        }
        Ask::Kind(n) => Answer::Number(match dom.kind(dom.node_at(n)?) {
            NodeKind::Element => 1,
            NodeKind::Text => 3,
            NodeKind::ProcessingInstruction => 7,
            NodeKind::Comment => 8,
            NodeKind::Document => 9,
            NodeKind::Doctype => 10,
            NodeKind::Fragment => 11,
        }),
        Ask::Name(n) => {
            let n = dom.node_at(n)?;
            let name = dom.name(n);
            Answer::Text(match dom.kind(n) {
                NodeKind::Element if dom.namespace(n) == Namespace::Html => {
                    name.to_ascii_uppercase()
                }
                NodeKind::Text => "#text".into(),
                NodeKind::Comment => "#comment".into(),
                _ => name.into(),
            })
        }
        Ask::Step {
            node: n,
            step,
            elements,
        } => {
            let n = dom.node_at(n)?;
            let mut at = match step {
                Step::Parent => dom.parent(n),
                Step::First => dom.first_child(n),
                Step::Last => dom.last_child(n),
                Step::Next => dom.next_sibling(n),
                Step::Previous => dom.prev_sibling(n),
            };
            while let Some(m) = at.filter(|&m| elements && !element(dom, m)) {
                at = match step {
                    Step::First | Step::Next => dom.next_sibling(m),
                    Step::Last | Step::Previous => dom.prev_sibling(m),
                    Step::Parent => dom.parent(m),
                };
            }
            node(at?)
        }
        Ask::Children { node: n, elements } => {
            let all = dom.children(dom.node_at(n)?);
            nodes(all.filter(|&c| !elements || element(dom, c)).collect())
        }
        Ask::Attr { node: n, name } => {
            let n = dom.node_at(n).filter(|&n| element(dom, n))?;
            Answer::Text(dom.attr(n, &attr_name(dom, n, name))?.into())
        }
        Ask::SetAttr {
            node: n,
            name,
            value,
        } => {
            let n = dom.node_at(n).filter(|&n| element(dom, n))?;
            let name = attr_name(dom, n, name);
            if name.is_empty() || name.contains(|c: char| c.is_whitespace() || "/>=\"'".contains(c))
            {
                let what = format!("'{name}' is not a valid attribute name");
                return Some(Answer::Error("InvalidCharacterError".into(), what));
            }
            match value {
                // Setting what is there already changes nothing to draw.
                Some(value) if dom.attr(n, &name) == Some(value) => {}
                Some(value) => dom.set_attr(n, &name, value),
                None => dom.remove_attr(n, &name),
            }
            Answer::Nothing
        }
        Ask::Text(n) => Answer::Text(dom.text_content(dom.node_at(n)?)),
        Ask::SetText { node: n, text } => {
            let n = dom.node_at(n)?;
            match dom.kind(n) {
                NodeKind::Text | NodeKind::Comment => {
                    if dom.name(n) != text {
                        dom.set_text(n, text);
                    }
                }
                NodeKind::Element | NodeKind::Fragment => {
                    crate::form::set_text(dom, n, text);
                }
                _ => {}
            }
            Answer::Nothing
        }
        Ask::Html { node: n, outer } => {
            let n = dom.node_at(n)?;
            Answer::Text(match outer {
                true => dom.outer_html(n),
                false => dom.inner_html(n),
            })
        }
        Ask::Element(tag) => {
            let tag = tag.to_ascii_lowercase();
            let first = |c: char| c.is_alphabetic() || matches!(c, ':' | '_') || !c.is_ascii();
            let first = tag.chars().next().is_some_and(first);
            if !first || tag.contains(|c: char| c.is_whitespace() || "/>\0".contains(c)) {
                let what = format!("'{tag}' is not a valid element name");
                return Some(Answer::Error("InvalidCharacterError".into(), what));
            }
            node(match tag.as_str() {
                "template" => dom.create_template(Namespace::Html),
                tag => dom.create_element(tag),
            })
        }
        Ask::TextNode(text) => node(dom.create_text(text)),
        Ask::Comment(text) => node(dom.create_comment(text)),
        Ask::Fragment => node(dom.create_fragment()),
        Ask::Clone { node: n, deep } => node(dom.clone_node(dom.node_at(n)?, deep)),
        Ask::Insert {
            node: n,
            child,
            before,
        } => {
            let (n, child) = (dom.node_at(n)?, dom.node_at(child)?);
            let before = match before {
                Some(b) => Some(dom.node_at(b)?),
                None => None,
            };
            insert(dom, n, child, before)
        }
        Ask::Remove(n) => {
            dom.remove(dom.node_at(n)?);
            Answer::Nothing
        }
        Ask::Style { node: n, name } => {
            if !prism_css::is_property(name) {
                return None;
            }
            let text = dom.attr(dom.node_at(n)?, "style").unwrap_or("");
            Answer::Text(prism_css::inline_value(text, name))
        }
        Ask::SetStyle {
            node: n,
            name,
            value,
            important,
        } => {
            let n = dom.node_at(n)?;
            let old = dom.attr(n, "style").unwrap_or("");
            let new = prism_css::with_inline_value(old, name, value, important)?;
            if new != old {
                dom.set_attr(n, "style", &new);
            }
            Answer::Nothing
        }
        Ask::Computed { node: n, name } => Answer::Text(computed(doc, n, name)?),
    })
}

/// An attribute's name as the page keeps it: in small letters on HTML
/// elements.
fn attr_name(dom: &Dom, n: DomId, name: &str) -> String {
    match dom.namespace(n) {
        Namespace::Html => name.to_ascii_lowercase(),
        _ => name.to_owned(),
    }
}

/// Puts `child`, or what is in it if it is a fragment, into `to`, if the
/// DOM standard lets it go there.
fn insert(dom: &mut Dom, to: DomId, child: DomId, before: Option<DomId>) -> Answer {
    let wrong = |what: &str| Answer::Error("HierarchyRequestError".into(), what.into());
    if matches!(
        dom.kind(to),
        NodeKind::Text | NodeKind::Comment | NodeKind::Doctype | NodeKind::ProcessingInstruction
    ) {
        return wrong("this node cannot have children");
    }
    if matches!(dom.kind(child), NodeKind::Document | NodeKind::Doctype) {
        return wrong("this node cannot go inside another");
    }
    if std::iter::successors(Some(to), |&n| dom.parent(n)).any(|n| n == child) {
        return wrong("a node cannot go inside itself");
    }
    if before.is_some_and(|b| dom.parent(b) != Some(to)) {
        let what = "the node to go before is not a child of this node";
        return Answer::Error("NotFoundError".into(), what.into());
    }
    if dom.kind(child) == NodeKind::Fragment {
        while let Some(c) = dom.first_child(child) {
            dom.insert(to, c, before);
        }
    } else if dom.kind(to) == NodeKind::Document
        && (dom.kind(child) == NodeKind::Text || dom.document_element().is_some_and(|e| e != child))
    {
        return wrong("a page has one top element and no text beside it");
    } else {
        dom.insert(to, child, before);
    }
    Answer::Nothing
}

/// A computed value. `width` and `height` are the box's size in pixels if
/// it has one, as in other browsers.
fn computed(doc: &mut Doc, n: u32, name: &str) -> Option<String> {
    let n = doc.dom.node_at(n)?;
    doc.lay_out();
    let style = doc.styler.style_of(&doc.dom, n)?;
    let size = match name {
        "width" | "height" => doc.page.as_ref()?.out_of(n),
        _ => None,
    };
    if let Some(o) = size.filter(|_| style.value("display").as_deref() != Some("inline")) {
        let (whole, sides) = match name {
            "width" => (o.w, [1, 3]),
            _ => (o.h, [0, 2]),
        };
        let edges: f32 = match style.value("box-sizing").as_deref() {
            Some("border-box") => 0.0,
            _ => sides.iter().map(|&i| o.border[i] + o.padding[i]).sum(),
        };
        // At most three decimals, as Chrome writes them.
        let px = f64::from((whole - edges).max(0.0));
        return Some(format!("{}px", (px * 1000.0).round() / 1000.0));
    }
    style.value(name)
}
