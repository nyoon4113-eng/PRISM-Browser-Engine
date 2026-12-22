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
//! Style and layout run only when something they read has changed: the
//! page or the window's size. A script that reads layout a thousand times
//! from a page it has not changed pays for one pass.

#[cfg(feature = "js")]
mod glow;

#[cfg(feature = "js")]
pub use glow::glow;

use prism_css::Styler;
use prism_dom::{Dom, NodeKind};
use prism_layout::{Layout, Out, Page, Shaper, ShaperFonts};
use prism_paint::DisplayList;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// A script engine, plugged into an [`Engine`].
pub trait Script {
    /// Runs one script. A script that fails gives its error as text.
    fn run(&mut self, source: &str) -> Result<(), String>;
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
}

/// The page and the stages' state, shared with the page's [`Window`].
struct Doc {
    dom: Dom,
    styler: Styler,
    layout: Layout,
    viewport: [f32; 2],
    /// The last pass's boxes; `None` once the page or the window changed.
    page: Option<Page>,
    /// What the page's scripts printed, and their errors.
    console: Vec<String>,
}

impl Doc {
    /// Styles the page and lays it out, unless nothing changed since the
    /// last pass.
    fn lay_out(&mut self) {
        if !self.dom.take_changes().is_empty() {
            self.page = None;
        }
        if self.page.is_none() {
            let [w, h] = self.viewport;
            self.styler.set_viewport(w, h);
            self.styler.style_page(&mut self.dom);
            let laid = self
                .layout
                .layout_styled(&mut self.dom, &mut self.styler, self.viewport);
            self.page = Some(laid.0);
        }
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
            console: Vec::new(),
        };
        Engine {
            doc: Rc::new(RefCell::new(doc)),
            beams: parts.beams,
            shaper: parts.shaper,
            make_script: parts.script,
            script: None,
        }
    }

    /// Opens a page: reads its HTML, then runs its inline scripts in
    /// order, as if each were marked `defer`. Scripts that fail print
    /// their errors to the console and the rest still run.
    pub fn load(&mut self, html: &str) {
        let sources = {
            let mut doc = self.doc.borrow_mut();
            // Where scripts run, a page's `<noscript>` parts do not show.
            doc.dom = Dom::from_html_scripting(html, self.make_script.is_some());
            doc.styler = styler(self.beams, &self.shaper);
            doc.page = None;
            doc.console.clear();
            // With no script engine there is no need to look for scripts.
            match self.make_script {
                Some(_) => scripts(&doc.dom),
                None => Vec::new(),
            }
        };
        let window = Window(self.doc.clone());
        self.script = self.make_script.as_ref().map(|make| make(window));
        for source in sources {
            if let Err(e) = self.run_script(&source) {
                self.doc.borrow_mut().console.push(e);
            }
        }
    }

    /// Runs a script on the open page, with the globals its earlier
    /// scripts left. Does nothing when no script engine is plugged in.
    pub fn run_script(&mut self, source: &str) -> Result<(), String> {
        self.script.as_mut().map_or(Ok(()), |s| s.run(source))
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
        let page = doc.page.as_ref().expect("just laid out");
        DisplayList::build(&doc.dom, page)
    }

    /// The lines the page's scripts printed since the last call, with the
    /// errors of scripts that failed.
    pub fn take_console(&mut self) -> Vec<String> {
        std::mem::take(&mut self.doc.borrow_mut().console)
    }
}

/// The text of every inline `<script>` that holds JavaScript, in document
/// order. Scripts with a `src` are not fetched yet.
fn scripts(dom: &Dom) -> Vec<String> {
    let javascript = |n| {
        let kind = dom.attr(n, "type").unwrap_or("").trim();
        JS_TYPES.iter().any(|t| t.eq_ignore_ascii_case(kind))
    };
    dom.descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "script")
        .filter(|&n| dom.attr(n, "src").is_none() && javascript(n))
        .map(|n| {
            let text = dom.children(n).filter(|&c| dom.kind(c) == NodeKind::Text);
            text.map(|c| dom.name(c)).collect()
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
