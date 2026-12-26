// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's engine: the hub the parts of the browser plug into.
//!
//! The stages hand each other plain data, each made once and read by the
//! next, so connecting them costs nothing:
//!
//! HTML → Tiny DOM ([`prism_dom`]) → styles ([`prism_css`]) → boxes
//! ([`prism_layout`]) → display list ([`prism_paint`]) → pixels.
//!
//! The parts that have, or will have, more than one version plug in
//! through narrow interfaces, so one can be swapped without touching the
//! rest:
//!
//! - **A script engine**, through [`Script`]. It reaches the page only
//!   through a [`Window`]: it can print, find elements and read layout.
//!   PRISM JS plugs in this way, with the `js` feature (see `glow`).
//! - **A text shaper**, through prism-layout's [`Shaper`]: the computer's
//!   fonts (prism-text), or the fixed-width shaper the tests use.
//! - **A renderer**, which takes the [`DisplayList`] that
//!   [`Engine::frame`] returns: prism-gpu in the viewer, or anything else.
//!
//! With the `net` feature, [`Engine::open`] opens a page by its address and
//! fetches the style sheets, scripts and pictures it needs.
//!
//! Style and layout run only when something they read has changed: the
//! page or the window's size. A script that reads layout a thousand times
//! from a page it has not changed pays for one pass.

#[cfg(feature = "net")]
mod form;
#[cfg(feature = "js")]
mod glow;
#[cfg(feature = "net")]
mod load;

#[cfg(feature = "net")]
pub use form::{Field, Press};
#[cfg(feature = "js")]
pub use glow::glow;
#[cfg(feature = "net")]
pub use load::Coming;

use prism_css::Styler;
use prism_dom::{Dom, NodeId, NodeKind};
use prism_layout::{Images, Layout, Out, Page, Shaper, ShaperFonts};
use prism_paint::{DisplayList, Pictures, image_source};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// A script engine, plugged into an [`Engine`].
pub trait Script {
    /// Runs one script. A script that fails gives its error as text.
    fn run(&mut self, source: &str) -> Result<(), String>;

    /// Whether this engine has the parts of JavaScript `source` is written
    /// in.
    fn knows(&self, _source: &str) -> bool {
        true
    }

    /// Something happened on the page. Returns whether the usual thing may
    /// follow. An engine without events lets everything through.
    fn event(&mut self, _event: &Event) -> bool {
        true
    }

    /// It is now `now` milliseconds since the page opened: runs the timers
    /// that are due.
    fn tick(&mut self, _now: f64) {}

    /// When the next timer is due, if there is one.
    fn next_tick(&self) -> Option<f64> {
        None
    }

    /// The page has come this far: `interactive` once it is read, and
    /// `complete` once everything it needs is here.
    fn ready(&mut self, _state: &'static str) {}
}

/// Something that happened, for the page's listeners.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// Its name, like `click`.
    pub kind: &'static str,
    /// The node it happened at, by its row in the Tiny DOM, or `None` for
    /// the window.
    pub node: Option<u32>,
    /// Whether the nodes around that one hear of it too.
    pub bubbles: bool,
    /// Where the mouse was in the window, in CSS pixels.
    pub mouse: Option<[f32; 2]>,
}

impl Event {
    fn new(kind: &'static str, node: Option<u32>, bubbles: bool) -> Event {
        Event {
            kind,
            node,
            bubbles,
            mouse: None,
        }
    }
}

/// Makes the script engine for a page. Every page gets a new one, so
/// nothing a script leaves behind reaches the next page.
pub type ScriptMaker = Box<dyn Fn(Window) -> Box<dyn Script>>;

/// What plugs into an [`Engine`].
pub struct Parts {
    /// Measures and shapes text.
    pub shaper: Arc<dyn Shaper>,
    /// Style and lay out as beams across cores (see prism-core), or on the
    /// calling thread.
    pub beams: bool,
    /// Runs the page's scripts. With `None` they do not run, as in a
    /// browser with JavaScript off.
    pub script: Option<ScriptMaker>,
}

/// One open page, and the stages that turn it into a display list.
pub struct Engine {
    doc: Rc<RefCell<Doc>>,
    beams: bool,
    shaper: Arc<dyn Shaper>,
    make_script: Option<ScriptMaker>,
    script: Option<Box<dyn Script>>,
    opened: bool,
    /// The form to send with the address given last.
    #[cfg(feature = "net")]
    form: Option<prism_net::Form>,
}

/// The page and the stages' state, shared with the page's [`Window`].
struct Doc {
    dom: Dom,
    styler: Styler,
    layout: Layout,
    viewport: [f32; 2],
    /// The last pass's boxes; `None` once the page or the window changed.
    page: Option<Page>,
    /// The window the page was styled for; `None` until it is. Later only
    /// what changes is styled again.
    styled_for: Option<[f32; 2]>,
    /// What the page's scripts printed, and their errors.
    console: Vec<String>,
    /// The pictures fetched for the page.
    pictures: Pictures,
    /// The page's address, and where its links start from.
    #[cfg(feature = "net")]
    url: Option<prism_net::Url>,
    #[cfg(feature = "net")]
    base: Option<prism_net::Url>,
}

impl Doc {
    /// Styles the page and lays it out, unless nothing changed since the
    /// last pass.
    fn lay_out(&mut self) {
        let changed = self.dom.changed();
        if self.styled_for != Some(self.viewport) {
            let [w, h] = self.viewport;
            self.styler.set_viewport(w, h);
            self.styler.style_page(&mut self.dom);
            self.styled_for = Some(self.viewport);
            self.page = None;
        } else if changed {
            // Only what the changes reach.
            self.styler.restyle(&mut self.dom);
            self.page = None;
        }
        if changed {
            self.dom.take_changes();
        }
        if self.page.is_none() {
            let images = self.image_sizes();
            self.layout.set_images(images);
            let laid = self
                .layout
                .layout_styled(&mut self.dom, &mut self.styler, self.viewport);
            self.page = Some(laid.0);
        }
    }

    /// The page's `<img>`s, with the address of the picture each shows.
    fn images(&self) -> Vec<(NodeId, String)> {
        let img = |&n: &NodeId| self.dom.kind(n) == NodeKind::Element && self.dom.name(n) == "img";
        let all = self.dom.descendants(Dom::ROOT).filter(img);
        all.filter_map(|n| Some((n, image_source(&self.dom, n, self.viewport)?)))
            .collect()
    }

    /// The natural sizes of the pictures that are here.
    fn image_sizes(&mut self) -> Images {
        let all = self.images();
        all.into_iter()
            .filter_map(|(n, url)| Some((n, self.pictures.size(&url)?)))
            .collect()
    }
}

/// A styler that measures `ch` and the like in the fonts of `shaper`.
fn styler(beams: bool, shaper: &Arc<dyn Shaper>) -> Styler {
    let mut styler = Styler::new(beams);
    styler.set_fonts(Arc::new(ShaperFonts(shaper.clone())));
    styler
}

impl Engine {
    /// An engine with nothing open yet, for a window `viewport` wide and
    /// high in CSS pixels.
    pub fn new(parts: Parts, viewport: [f32; 2]) -> Engine {
        let mut layout = Layout::new(parts.beams);
        layout.set_shaper(parts.shaper.clone());
        let doc = Doc {
            dom: Dom::new(),
            styler: styler(parts.beams, &parts.shaper),
            layout,
            viewport,
            page: None,
            styled_for: None,
            console: Vec::new(),
            pictures: Pictures::default(),
            #[cfg(feature = "net")]
            url: None,
            #[cfg(feature = "net")]
            base: None,
        };
        Engine {
            doc: Rc::new(RefCell::new(doc)),
            beams: parts.beams,
            shaper: parts.shaper,
            make_script: parts.script,
            script: None,
            opened: false,
            #[cfg(feature = "net")]
            form: None,
        }
    }

    /// Opens a page: reads its HTML, then runs its inline scripts in
    /// order, as if each were marked `defer`. Scripts that fail print
    /// their errors to the console and the rest still run.
    pub fn load(&mut self, html: &str) {
        self.start(html, None);
    }

    /// Opens a page that came from `from`, if it has an address, fetching
    /// what it needs to show.
    fn start(&mut self, html: &str, from: Option<From>) {
        #[cfg(feature = "net")]
        let again = from.clone();
        self.start_with(html, from, true);
        // A page that waits for scripts PRISM does not run (modules, or ones
        // other scripts add) shows nothing at all. What it has for browsers
        // without JavaScript is better than that.
        #[cfg(feature = "net")]
        if again.is_some() && self.script.is_some() && self.is_empty() {
            self.start_with(html, again, false);
        }
    }

    /// Whether the page has no words and no pictures.
    #[cfg(feature = "net")]
    fn is_empty(&self) -> bool {
        let pictures = |name| !prism_css::select(&self.doc.borrow().dom, name).is_empty();
        self.text(1).is_empty() && !pictures("img, svg, canvas, input")
    }

    /// [`Engine::start`], with the page's scripts or without.
    fn start_with(&mut self, html: &str, from: Option<From>, run: bool) {
        let window = Window(self.doc.clone());
        let mut script = self
            .make_script
            .as_ref()
            .filter(|_| run)
            .map(|make| make(window));
        // Where scripts run, a page's `<noscript>` parts do not show.
        let mut dom = Dom::from_html_scripting(html, script.is_some());
        // A page whose scripts are beyond the script engine would be left
        // half made. It is opened as in a browser with JavaScript off
        // instead: sites have a version for those. The scripts in the page
        // itself are asked first, so often nothing is fetched in vain.
        let beyond = |script: &Option<Box<dyn Script>>, sources: &[String]| {
            let knows = |s: &dyn Script| sources.iter().all(|source| s.knows(source));
            script.as_deref().is_some_and(|s| !knows(s))
        };
        if from.is_some() && beyond(&script, &scripts(&dom, |_| None)) {
            script = None;
            dom = Dom::from_html_scripting(html, false);
        }
        #[cfg(feature = "net")]
        let (mut files, url) = match &from {
            Some((net, url)) => (
                Some(load::Files::fetch(&mut dom, net, url)),
                Some(url.clone()),
            ),
            None => (None, None),
        };
        #[cfg(feature = "net")]
        let fetched = |src: &str| files.as_ref()?.script(src).cloned();
        #[cfg(not(feature = "net"))]
        let fetched = |_: &str| from.as_ref().map(|never| match *never {});
        // With no script engine there is no need to look for scripts.
        #[cfg_attr(not(feature = "net"), expect(unused_mut))]
        let mut sources = match script {
            Some(_) => scripts(&dom, fetched),
            None => Vec::new(),
        };
        #[cfg(feature = "net")]
        if let Some((net, url)) = from
            && beyond(&script, &sources)
        {
            script = None;
            sources.clear();
            dom = Dom::from_html_scripting(html, false);
            files = Some(load::Files::fetch(&mut dom, net, &url));
        }
        dom.take_changes();
        {
            let mut doc = self.doc.borrow_mut();
            doc.dom = dom;
            doc.styler = styler(self.beams, &self.shaper);
            doc.page = None;
            doc.styled_for = None;
            doc.pictures = Pictures::default();
            doc.console.clear();
            #[cfg(feature = "net")]
            {
                doc.base = files.as_ref().map(|f| f.base.clone());
                doc.url = url;
            }
        }
        self.opened = true;
        self.script = script;
        for source in sources {
            if let Err(e) = self.run_script(&source) {
                self.doc.borrow_mut().console.push(e);
            }
        }
        if let Some(script) = &mut self.script {
            script.ready("interactive");
            let document = Dom::ROOT.index() as u32;
            script.event(&Event::new("DOMContentLoaded", Some(document), true));
            script.ready("complete");
            script.event(&Event::new("load", None, false));
        }
    }

    /// Runs the page's timers that are due. `now` is the time in
    /// milliseconds since the page opened.
    pub fn tick(&mut self, now: f64) {
        if let Some(script) = &mut self.script {
            script.tick(now);
        }
    }

    /// When [`Engine::tick`] has something to do next, on its clock.
    pub fn next_tick(&self) -> Option<f64> {
        self.script.as_ref()?.next_tick()
    }

    /// Whether the page or the window changed since the last frame.
    pub fn changed(&self) -> bool {
        let doc = self.doc.borrow();
        doc.page.is_none() || doc.dom.changed()
    }

    /// The mouse was clicked at this point of the page, in CSS pixels from
    /// its top left, with the page scrolled down by `scroll`. The page's
    /// listeners hear of it first; then, unless they said no, the usual
    /// thing happens: a `<summary>` opens or closes, a checkbox is ticked,
    /// and the address of a link, or of a form its button sends, is given
    /// for the caller to open.
    pub fn click(&mut self, x: f32, y: f32, scroll: f32) -> Option<String> {
        let node = {
            let mut doc = self.doc.borrow_mut();
            doc.lay_out();
            let hit = doc.page.as_ref()?.node_at(x, y, scroll)?;
            // Text is part of the element it is in.
            std::iter::successors(Some(hit), |&n| doc.dom.parent(n))
                .find(|&n| doc.dom.kind(n) == NodeKind::Element)?
        };
        if let Some(script) = &mut self.script {
            for kind in ["mousedown", "mouseup", "click"] {
                let mut event = Event::new(kind, Some(node.index() as u32), true);
                event.mouse = Some([x, y - scroll]);
                if !script.event(&event) && kind == "click" {
                    return None;
                }
            }
        }
        #[cfg(feature = "net")]
        {
            self.form = None;
        }
        // A press on a label is one on what it is for.
        #[cfg(feature = "net")]
        let node = {
            let dom = &self.doc.borrow().dom;
            let mut up = std::iter::successors(Some(node), |&n| dom.parent(n));
            let label = up.find(|&n| matches!(dom.name(n), "a" | "button" | "label"));
            let label = label.filter(|&n| dom.name(n) == "label");
            label.and_then(|l| form::labeled(dom, l)).unwrap_or(node)
        };
        // A button sends the form it is in.
        #[cfg(feature = "net")]
        {
            let sender = {
                let dom = &self.doc.borrow().dom;
                std::iter::successors(Some(node), |&n| dom.parent(n)).find(|&n| form::sends(dom, n))
            };
            if let Some(n) = sender {
                return self.send_form(n.index() as u32).map(String::from);
            }
        }
        let dom = &mut self.doc.borrow_mut().dom;
        let mut at = Some(node);
        while let Some(n) = at {
            let up = dom.parent(n);
            let toggle = |dom: &mut Dom, n: NodeId, name: &str| match dom.attr(n, name) {
                Some(_) => dom.remove_attr(n, name),
                None => dom.set_attr(n, name, ""),
            };
            match dom.name(n) {
                "a" => {
                    if let Some(link) = dom.attr(n, "href") {
                        return Some(link.to_owned());
                    }
                }
                "summary" => {
                    if let Some(details) = up.filter(|&p| dom.name(p) == "details") {
                        toggle(dom, details, "open");
                    }
                    return None;
                }
                "input" if dom.attr(n, "disabled").is_none() => {
                    let kind = dom.attr(n, "type").unwrap_or("").to_owned();
                    if kind.eq_ignore_ascii_case("checkbox") {
                        toggle(dom, n, "checked");
                    }
                    #[cfg(feature = "net")]
                    if kind.eq_ignore_ascii_case("radio") {
                        form::pick(dom, n);
                    }
                    return None;
                }
                "button" => return None,
                _ => {}
            }
            at = up;
        }
        None
    }

    /// The link shown at this point of the page, as [`Engine::click`] takes
    /// it, for the mouse to say where a click leads.
    pub fn link_at(&mut self, x: f32, y: f32, scroll: f32) -> Option<String> {
        let mut doc = self.doc.borrow_mut();
        doc.lay_out();
        let hit = doc.page.as_ref()?.node_at(x, y, scroll)?;
        let dom = &doc.dom;
        std::iter::successors(Some(hit), |&n| dom.parent(n))
            .filter(|&n| dom.name(n) == "a")
            .find_map(|n| dom.attr(n, "href").map(str::to_owned))
    }

    /// The words on the page, for something that reads it to a person or
    /// sums it up: a line for each piece of text, without what never shows,
    /// and no longer than `most` bytes or so.
    pub fn text(&self, most: usize) -> String {
        let dom = &self.doc.borrow().dom;
        let mut out = String::new();
        let mut todo = vec![Dom::ROOT];
        while let Some(n) = todo.pop().filter(|_| out.len() < most) {
            match dom.kind(n) {
                NodeKind::Text => {
                    let words: Vec<&str> = dom.name(n).split_whitespace().collect();
                    if !words.is_empty() {
                        out.push_str(&words.join(" "));
                        out.push('\n');
                    }
                }
                NodeKind::Element if dom.name(n) == "noscript" && dom.scripting() => {}
                NodeKind::Element
                    if matches!(
                        dom.name(n),
                        "head" | "script" | "style" | "template" | "svg"
                    ) => {}
                _ => {
                    let from = todo.len();
                    todo.extend(dom.children(n));
                    todo[from..].reverse();
                }
            }
        }
        out
    }

    /// Where `words` show on the page: see [`Page::find`].
    pub fn find(&mut self, words: &str, most: usize) -> Vec<Vec<[f32; 4]>> {
        let mut doc = self.doc.borrow_mut();
        doc.lay_out();
        let page = doc.page.as_ref();
        page.map_or(Vec::new(), |p| p.find(words, most))
    }

    /// Runs a script on the open page, with the globals its earlier
    /// scripts left. Does nothing when no script engine is plugged in.
    pub fn run_script(&mut self, source: &str) -> Result<(), String> {
        self.script.as_mut().map_or(Ok(()), |s| s.run(source))
    }

    /// Whether a page was opened.
    pub fn is_open(&self) -> bool {
        self.opened
    }

    /// The window's new size in CSS pixels.
    pub fn resize(&mut self, viewport: [f32; 2]) {
        let mut doc = self.doc.borrow_mut();
        if doc.viewport != viewport {
            doc.viewport = viewport;
            doc.page = None;
        }
    }

    /// The page's display list, ready to draw, styled and laid out again
    /// only if the page or the window changed.
    pub fn frame(&mut self) -> DisplayList {
        let mut doc = self.doc.borrow_mut();
        doc.lay_out();
        let Doc {
            dom,
            page,
            pictures,
            ..
        } = &mut *doc;
        let page = page.as_ref().expect("just laid out");
        DisplayList::build_with(dom, page, pictures)
    }

    /// The lines the page's scripts printed since the last call, with the
    /// errors of scripts that failed.
    pub fn take_console(&mut self) -> Vec<String> {
        std::mem::take(&mut self.doc.borrow_mut().console)
    }
}

/// Where a page came from, and what fetches its files.
#[cfg(feature = "net")]
type From<'a> = (&'a prism_net::Fetcher, prism_net::Url);
/// Without the network no page has an address.
#[cfg(not(feature = "net"))]
type From<'a> = std::convert::Infallible;

/// The text of every `<script>` that holds JavaScript, in document order.
/// `fetched` gives the text of those with a `src`; one that did not come
/// is left out.
fn scripts(dom: &Dom, fetched: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let javascript = |n| {
        let kind = dom.attr(n, "type").unwrap_or("").trim();
        JS_TYPES.iter().any(|t| t.eq_ignore_ascii_case(kind))
    };
    dom.descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "script")
        .filter(|&n| javascript(n))
        .filter_map(|n| match dom.attr(n, "src") {
            Some(src) => fetched(src),
            None => Some(dom.text_content(n)),
        })
        .collect()
}

/// The `type`s that mark a classic script. Modules are not run yet.
const JS_TYPES: &[&str] = &[
    "",
    "text/javascript",
    "application/javascript",
    "text/ecmascript",
    "application/ecmascript",
];

/// What a script engine sees of its page, and all it may ask of it. Nodes
/// are numbers: their rows in the Tiny DOM.
#[derive(Clone)]
pub struct Window(Rc<RefCell<Doc>>);

impl Window {
    /// Prints a line to the page's console.
    pub fn print(&self, line: &str) {
        self.0.borrow_mut().console.push(line.to_owned());
    }

    /// The first element whose `id` is `id`.
    pub fn element_by_id(&self, id: &str) -> Option<u32> {
        let doc = self.0.borrow();
        Some(doc.dom.element_by_id(id)?.index() as u32)
    }

    /// Where `node`'s border box is on the page: x, y, width, height.
    /// `None` if it has no box.
    pub fn rect(&self, node: u32) -> Option<[f32; 4]> {
        self.with_box(node, |o| [o.page[0], o.page[1], o.w, o.h])
    }

    /// Where `node`'s padding box is on the page: its border box without
    /// the borders.
    pub fn padding_rect(&self, node: u32) -> Option<[f32; 4]> {
        self.with_box(node, |o| {
            let [top, right, bottom, left] = o.border;
            let (w, h) = (o.w - left - right, o.h - top - bottom);
            [o.page[0] + left, o.page[1] + top, w.max(0.0), h.max(0.0)]
        })
    }

    /// Reads `node`'s first box, laying the page out first if it changed.
    fn with_box<T>(&self, node: u32, f: impl FnOnce(&Out) -> T) -> Option<T> {
        let mut doc = self.0.borrow_mut();
        let node = doc.dom.node_at(node)?;
        doc.lay_out();
        Some(f(doc.page.as_ref()?.out_of(node)?))
    }
}
