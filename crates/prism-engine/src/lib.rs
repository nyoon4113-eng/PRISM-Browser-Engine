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

#[cfg(feature = "js")]
mod canvas;
#[cfg(feature = "net")]
mod form;
#[cfg(feature = "webgl")]
mod glass;
#[cfg(feature = "js")]
mod glow;
#[cfg(feature = "net")]
mod load;
mod more;
#[cfg(feature = "net")]
mod web;
#[cfg(all(feature = "js", feature = "net"))]
mod worker;

#[cfg(feature = "net")]
pub use form::{Field, Press};
#[cfg(feature = "js")]
pub use glow::glow;
#[cfg(feature = "net")]
pub use load::Coming;
pub use more::Want;
#[cfg(feature = "net")]
pub use web::Waker;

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

    /// Runs the script of the `<script>` element `node`: a classic one or
    /// a module.
    fn run_element(&mut self, _node: u32, source: &str) -> Result<(), String> {
        self.run(source)
    }

    /// The answer to a request of the page's scripts came.
    fn arrived(&mut self, _id: u32, _about: &str, _body: Vec<u8>) {}

    /// Something came from a socket or a worker of the page (`what`) with
    /// this number.
    fn heard(&mut self, _what: &str, _id: u32, _text: &str, _body: Vec<u8>) {}

    /// Tells the engine of something by name, with a number, for a number:
    /// `modules` asks how many of the page's modules have not run yet,
    /// `look` says the page was laid out again, `pictures` that some came,
    /// `noscript` that the script of an element did not, and `step` that
    /// the person goes so many steps back or on: 1 if that is in this page.
    fn tell(&mut self, _what: &str, _n: f64) -> Option<f64> {
        None
    }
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
    /// More about it: the inside of an object in JSON.
    pub more: Option<String>,
}

impl Event {
    fn new(kind: &'static str, node: Option<u32>, bubbles: bool) -> Event {
        Event {
            kind,
            node,
            bubbles,
            mouse: None,
            more: None,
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

/// What a page's scripts still wait for.
struct Pending {
    /// Its script files.
    #[cfg(feature = "net")]
    coming: Option<load::Scripts>,
}

/// One open page, and the stages that turn it into a display list.
pub struct Engine {
    doc: Rc<RefCell<Doc>>,
    beams: bool,
    shaper: Arc<dyn Shaper>,
    make_script: Option<ScriptMaker>,
    script: Option<Box<dyn Script>>,
    opened: bool,
    /// The page's scripts have not all run: it is not said to be read yet.
    reading: bool,
    /// The clock of [`Engine::tick`], and when the page was read on it.
    now: f64,
    read_at: f64,
    /// What the mouse is over.
    over: Option<NodeId>,
    /// What it went down on, if it is down, and how many clicks this one
    /// makes in a row.
    pressed: Option<NodeId>,
    clicks: u32,
    /// Where and when the last click was.
    clicked: Option<([f32; 2], f64)>,
    /// The page is here and its scripts have not run yet.
    pending: Option<Pending>,
    /// What to open if the page's scripts leave it empty.
    #[cfg(feature = "net")]
    again: Option<(String, prism_net::Fetcher, prism_net::Url)>,
    /// The form to send with the address given last.
    #[cfg(feature = "net")]
    form: Option<prism_net::Form>,
    #[cfg(feature = "net")]
    waker: Option<Waker>,
}

/// The keys held down while another is pressed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

/// The page and the stages' state, shared with the page's [`Window`].
struct Doc {
    dom: Dom,
    styler: Styler,
    layout: Layout,
    /// Measures and shapes this page's text, with the fonts it brings along.
    shaper: Arc<dyn Shaper>,
    faces: Vec<Arc<prism_css::FontFace>>,
    /// The elements the mouse is over and is down on, and the one that has
    /// the keyboard.
    hover: Option<NodeId>,
    active: Option<NodeId>,
    focus: Option<NodeId>,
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
    around: more::Around,
    /// What the page's scripts fetch.
    #[cfg(feature = "net")]
    web: Option<web::Web>,
    /// What scripts drew.
    #[cfg(feature = "js")]
    canvases: canvas::Canvases,
    /// It was laid out anew since the scripts were last told.
    looked: bool,
    /// Whether the page as it is laid out now was drawn.
    drawn: bool,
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
            let faces = self.styler.font_faces();
            if faces != self.faces {
                self.shaper.set_faces(&faces);
                self.faces = faces;
            }
            let images = self.image_sizes();
            self.layout.set_images(images);
            let laid = self
                .layout
                .layout_styled(&mut self.dom, &mut self.styler, self.viewport);
            self.page = Some(laid.0);
            (self.looked, self.drawn) = (false, false);
        }
    }

    /// Tells the style sheets what the mouse and the keyboard are doing
    /// (`:hover`, `:active`, `:focus`). Only elements that some rule asks
    /// this of are styled again.
    fn set_states(&mut self) {
        use prism_css::state::*;
        let mut all: Vec<(NodeId, u8)> = Vec::new();
        let dom = &self.dom;
        let mut put = |n: NodeId, bits: u8| match all.iter_mut().find(|s| s.0 == n) {
            Some(s) => s.1 |= bits,
            None => all.push((n, bits)),
        };
        let field = |n| {
            matches!(dom.name(n), "input" | "textarea" | "select")
                || dom.attr(n, "contenteditable").is_some()
        };
        for (from, bits) in [
            (self.hover, HOVER),
            (self.active, ACTIVE),
            (self.focus, FOCUS_WITHIN),
        ] {
            let there = from.filter(|n| n.index() < dom.node_count());
            for n in std::iter::successors(there, |&n| dom.parent(n)) {
                if dom.kind(n) == NodeKind::Element {
                    put(n, bits);
                }
            }
        }
        if let Some(n) = self.focus.filter(|n| n.index() < dom.node_count()) {
            // A ring around what was clicked is only for what one types in.
            put(n, FOCUS | if field(n) { FOCUS_VISIBLE } else { 0 });
        }
        #[cfg(feature = "net")]
        if let Some(part) = self.url.as_ref().and_then(|u| u.fragment())
            && let Some(n) = dom.element_by_id(part)
        {
            put(n, TARGET);
        }
        for n in self.dom.set_states(all) {
            if n.index() < self.dom.node_count() && self.styler.asks_state(&self.dom, n) {
                self.dom.touch(n);
            }
        }
    }

    /// Gives what was drawn on the page's canvases to the page.
    #[cfg(feature = "js")]
    fn hang_canvases(&mut self) {
        for id in std::mem::take(&mut self.canvases.drawn) {
            if let (Some(n), Some(p)) = (self.dom.node_at(id), self.canvases.picture(id)) {
                self.pictures.draw(&prism_paint::canvas_name(n), p);
            }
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
    styler.keep_sheets(true);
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
            shaper: parts.shaper.clone(),
            faces: Vec::new(),
            hover: None,
            active: None,
            focus: None,
            viewport,
            page: None,
            styled_for: None,
            console: Vec::new(),
            pictures: Pictures::default(),
            around: more::Around::default(),
            #[cfg(feature = "net")]
            web: None,
            looked: true,
            drawn: false,
            #[cfg(feature = "js")]
            canvases: canvas::Canvases::new(parts.shaper.clone()),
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
            reading: false,
            now: 0.0,
            read_at: 0.0,
            over: None,
            pressed: None,
            clicks: 0,
            clicked: None,
            pending: None,
            #[cfg(feature = "net")]
            again: None,
            #[cfg(feature = "net")]
            form: None,
            #[cfg(feature = "net")]
            waker: None,
        }
    }

    /// Says what to call, from any thread, when something came for a page's
    /// scripts and [`Engine::tick`] has work. Without it, [`Engine::next_tick`]
    /// asks to look every few milliseconds while something may come. It
    /// holds for pages opened from now on.
    #[cfg(feature = "net")]
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    /// Opens a page: reads its HTML, then runs its inline scripts in
    /// order, as if each were marked `defer`. Scripts that fail print
    /// their errors to the console and the rest still run.
    pub fn load(&mut self, html: &str) {
        self.start(html, None);
        self.finish();
    }

    /// Opens a page that came from `from`, if it has an address, fetching
    /// what it needs to show.
    fn start(&mut self, html: &str, from: Option<From>) {
        #[cfg(feature = "net")]
        {
            let again = from.as_ref().filter(|_| self.make_script.is_some());
            self.again = again.map(|(net, url)| (html.to_owned(), (*net).clone(), url.clone()));
        }
        self.start_with(html, from, true);
    }

    /// Runs the scripts of the page that was started.
    pub fn finish(&mut self) {
        self.run_scripts();
        #[cfg(feature = "net")]
        self.open_plain(false);
    }

    /// A page whose scripts are done and left it with nothing on it at all
    /// is opened as in a browser with JavaScript off: what it has for those
    /// is better than that. `wait` is for scripts that may still be busy.
    #[cfg(feature = "net")]
    fn open_plain(&mut self, waited: bool) {
        let busy = self.reading || self.doc.borrow().web.as_ref().is_some_and(|w| w.is_live());
        let timers = self.script.as_ref().and_then(|s| s.next_tick()).is_some();
        if self.again.is_none() || busy || (timers && !waited) {
            return;
        }
        let (html, net, url) = self.again.take().expect("just seen");
        if self.is_empty() {
            self.start_with(&html, Some((&net, url)), false);
            self.run_scripts();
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
        // Where scripts run, a page's `<noscript>` parts do not show.
        #[cfg(not(feature = "net"))]
        let _ = from;
        let mut dom = Dom::from_html_scripting(html, run && self.make_script.is_some());
        #[cfg(feature = "net")]
        let own = (from.as_ref()).map(|(net, _)| match load::is_quiet(&dom) {
            true => net.unnamed(),
            false => (*net).clone(),
        });
        #[cfg(feature = "net")]
        let from = own.as_ref().zip(from.map(|f| f.1));
        #[cfg(feature = "net")]
        let (files, url) = match &from {
            Some((net, url)) => (
                Some(load::Files::fetch(&mut dom, net, url)),
                Some(url.clone()),
            ),
            None => (None, None),
        };
        #[cfg(feature = "net")]
        let (base, coming) = files.map(|f| (f.base, f.scripts)).unzip();
        // With no script engine there is no need to look for scripts.
        let scripting = dom.scripting();
        dom.take_changes();
        // The old page's scripts end before the new page is there.
        self.script = None;
        {
            let mut doc = self.doc.borrow_mut();
            let shaper = self
                .shaper
                .for_page()
                .unwrap_or_else(|| self.shaper.clone());
            doc.dom = dom;
            doc.styler = styler(self.beams, &shaper);
            doc.layout.set_shaper(shaper.clone());
            #[cfg(feature = "js")]
            doc.canvases.set_shaper(shaper.clone());
            doc.shaper = shaper;
            doc.faces.clear();
            (doc.hover, doc.active, doc.focus) = (None, None, None);
            doc.page = None;
            doc.styled_for = None;
            doc.pictures = Pictures::default();
            #[cfg(feature = "js")]
            doc.canvases.clear();
            doc.console.clear();
            doc.around.next();
            #[cfg(feature = "net")]
            {
                doc.around.from = doc.url.take();
                doc.base = base;
                doc.url = url;
                let new = |net: &prism_net::Fetcher| {
                    web::Web::new(net.clone(), self.waker.clone(), self.shaper.clone())
                };
                doc.web = from.map(|(net, _)| new(net));
            }
            doc.set_states();
        }
        (self.over, self.pressed) = (None, None);
        self.opened = true;
        self.reading = false;
        self.pending = scripting.then(|| Pending {
            #[cfg(feature = "net")]
            coming,
        });
    }

    fn run_scripts(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let all = scripts(&self.doc.borrow().dom);
        let make = self.make_script.as_ref();
        self.script = make.map(|make| make(Window(self.doc.clone())));
        #[cfg(feature = "net")]
        let mut files = pending.coming;
        #[cfg(feature = "net")]
        let mut fetched = |src: &str| files.as_mut()?.get(src);
        #[cfg(not(feature = "net"))]
        let (Pending {}, fetched) = (pending, |_: &str| None);
        // Each runs as soon as those before it did and it is here.
        for (node, code) in all.in_order {
            let source = match code {
                Code::Here(source) => Some(source),
                Code::File(src) => fetched(&src),
            };
            self.run_one(node, source);
        }
        // These run in the order they come.
        let mut rest = all.any_time;
        while !rest.is_empty() {
            #[cfg(feature = "net")]
            let i = files.as_mut().map_or(0, |files| {
                let names: Vec<&str> = rest.iter().map(|(_, src)| &**src).collect();
                files.first_of(&names)
            });
            #[cfg(not(feature = "net"))]
            let i = 0;
            let (node, src) = rest.remove(i);
            #[cfg(feature = "net")]
            let source = files.as_mut().and_then(|files| files.get(&src));
            #[cfg(not(feature = "net"))]
            let source = fetched(&src);
            self.run_one(node, source);
        }
        (self.reading, self.read_at) = (self.script.is_some(), self.now);
        // Modules run once the whole page is there.
        if let Some(script) = &mut self.script {
            script.ready("interactive");
            let document = Dom::ROOT.index() as u32;
            script.event(&Event::new("readystatechange", Some(document), false));
        }
        self.finish_reading();
    }

    /// Runs the script of an element, or says that it could not be had.
    fn run_one(&mut self, node: NodeId, source: Option<String>) {
        let Some(script) = &mut self.script else {
            return;
        };
        let node = node.index() as u32;
        match source {
            Some(source) => {
                if let Err(e) = script.run_element(node, &source) {
                    self.doc.borrow_mut().console.push(e);
                }
            }
            None => {
                script.tell("noscript", node.into());
            }
        }
    }

    /// Says that the page was read, once its modules have run too.
    fn finish_reading(&mut self) {
        let Some(script) = self.script.as_mut().filter(|_| self.reading) else {
            return;
        };
        // One that never comes does not hold up the page for good.
        let late = self.now - self.read_at > 15_000.0;
        if !late && script.tell("modules", 0.0).is_some_and(|n| n > 0.0) {
            return;
        }
        self.reading = false;
        self.read_at = self.now;
        let document = Dom::ROOT.index() as u32;
        let changed = Event::new("readystatechange", Some(document), false);
        script.event(&Event::new("DOMContentLoaded", Some(document), true));
        script.ready("complete");
        script.event(&changed);
        script.event(&Event::new("load", None, false));
    }

    /// Runs what the page's scripts wait for: timers that are due, and
    /// files that came. `now` is the time in milliseconds since the page
    /// opened.
    pub fn tick(&mut self, now: f64) {
        self.now = now;
        // New answers can come as fast as old ones are read; the rest wait
        // for the next time.
        #[cfg(feature = "net")]
        self.hear_news();
        if let Some(script) = &mut self.script {
            script.tick(now);
        }
        self.finish_reading();
        let looked = std::mem::replace(&mut self.doc.borrow_mut().looked, true);
        if let Some(script) = self.script.as_mut().filter(|_| !looked && !self.reading) {
            script.tell("look", 0.0);
        }
        #[cfg(feature = "net")]
        if self.again.is_some() && now - self.read_at > 5_000.0 {
            self.open_plain(true);
        }
    }

    /// Hands the scripts what came for them, for a few milliseconds.
    #[cfg(feature = "net")]
    fn hear_news(&mut self) {
        use web::News;
        if let Some(web) = &self.doc.borrow().web {
            web.read();
        }
        let start = std::time::Instant::now();
        while let Some(script) = &mut self.script {
            let mut doc = self.doc.borrow_mut();
            let late = start.elapsed().as_millis() >= 8;
            let Some(web) = &mut doc.web else { return };
            web.more = late;
            if late {
                return;
            }
            match web.news(None) {
                None => return,
                #[cfg(feature = "js")]
                Some(News::Frame(node, picture)) => doc.canvases.put_picture(node, &picture),
                Some(News::Print(line)) => doc.console.push(line),
                Some(News::Answer((id, about, body))) => {
                    drop(doc);
                    script.arrived(id, &about, body);
                }
                Some(News::Heard {
                    what,
                    id,
                    text,
                    body,
                }) => {
                    drop(doc);
                    script.heard(what, id, &text, body);
                }
                Some(_) => {}
            }
        }
    }

    /// When [`Engine::tick`] has something to do next, on its clock.
    pub fn next_tick(&self) -> Option<f64> {
        let script = self.script.as_ref()?;
        let doc = self.doc.borrow();
        #[cfg(feature = "net")]
        let web = doc.web.as_ref();
        #[cfg(feature = "net")]
        let (more, waiting) = web.map_or((false, false), |w| (w.is_fresh(), w.is_watched()));
        #[cfg(not(feature = "net"))]
        let (more, waiting) = (false, false);
        let soon = match () {
            _ if more || (!doc.looked && doc.around.looks) => Some(self.now),
            // Looking whether something came costs next to nothing.
            _ if waiting => Some(self.now + 6.0),
            _ => None,
        };
        let next = script.next_tick();
        soon.into_iter().chain(next).reduce(f64::min)
    }

    /// What the page's scripts wanted of the browser since the last call.
    pub fn take_wants(&mut self) -> Vec<Want> {
        #[cfg(feature = "net")]
        {
            // Only the last form that a script sent goes.
            let sending = std::mem::take(&mut self.doc.borrow_mut().around.sending);
            if let Some((form, by)) = sending.into_iter().next_back()
                && let Some(to) = self.form_visit(form, by)
            {
                self.doc.borrow_mut().around.wants.push(Want::Go(to.into()));
            }
        }
        std::mem::take(&mut self.doc.borrow_mut().around.wants)
    }

    /// The page is shown from `y` down now, on a screen with `ratio`
    /// pixels to one of CSS.
    pub fn scrolled(&mut self, y: f32, ratio: f32) {
        let moved = {
            let around = &mut self.doc.borrow_mut().around;
            around.ratio = ratio;
            std::mem::replace(&mut around.scroll, y) != y
        };
        if let Some(script) = self.script.as_mut().filter(|_| moved) {
            script.event(&Event::new("scroll", None, false));
        }
    }

    /// The person goes `steps` back (or on, if it is more than 0). Whether
    /// that was within this page, as its scripts keep it.
    pub fn step(&mut self, steps: i32) -> bool {
        let script = self.script.as_mut();
        script.and_then(|s| s.tell("step", steps.into())) == Some(1.0)
    }

    /// A key went down in the page, or up again. `key` and `code` are its
    /// names on the web, like `a` and `KeyA`. Returns whether the usual
    /// thing may follow.
    pub fn key(
        &mut self,
        down: bool,
        node: Option<u32>,
        key: &str,
        code: &str,
        held: Held,
    ) -> bool {
        let Some(script) = &mut self.script else {
            return true;
        };
        let body = || {
            let doc = self.doc.borrow();
            let body = prism_css::select(&doc.dom, "body");
            body.first().map(|n| n.index() as u32)
        };
        let kind = if down { "keydown" } else { "keyup" };
        let mut event = Event::new(kind, node.or_else(body), true);
        let number = match key {
            "Enter" => 13,
            "Escape" => 27,
            "Tab" => 9,
            "Backspace" => 8,
            "Delete" => 46,
            " " => 32,
            "ArrowLeft" => 37,
            "ArrowUp" => 38,
            "ArrowRight" => 39,
            "ArrowDown" => 40,
            k => match k.as_bytes() {
                [c] => c.to_ascii_uppercase().into(),
                _ => 0,
            },
        };
        let plain = |s: &str| s.replace(['"', '\\'], "").replace(char::is_control, "");
        let quoted = |s: &str| match s {
            "\"" | "\\" => format!("\"\\{s}\""),
            s => format!("\"{}\"", plain(s)),
        };
        event.more = Some(format!(
            "\"key\":{},\"code\":{},\"keyCode\":{number},\"ctrlKey\":{},\"shiftKey\":{},\
             \"altKey\":{},\"metaKey\":{}",
            quoted(key),
            quoted(code),
            held.ctrl,
            held.shift,
            held.alt,
            held.meta
        ));
        script.event(&event)
    }

    /// The mouse moved to this point of the window, over the page scrolled
    /// down by `scroll`. The page is told what it left and what it is over.
    pub fn hover(&mut self, x: f32, y: f32, scroll: f32) {
        let (node, left, entered) = {
            let mut doc = self.doc.borrow_mut();
            doc.lay_out();
            let hit = doc
                .page
                .as_ref()
                .and_then(|p| prism_paint::node_at(p, x, y + scroll, scroll));
            let up = |n: Option<NodeId>| {
                let all = std::iter::successors(n, |&n| doc.dom.parent(n));
                all.filter(|&n| doc.dom.kind(n) == NodeKind::Element)
                    .collect::<Vec<_>>()
            };
            let (old, new) = (
                up(self.over.filter(|&n| n.index() < doc.dom.node_count())),
                up(hit),
            );
            let only = |a: &[NodeId], b: &[NodeId]| -> Vec<NodeId> {
                a.iter().copied().filter(|n| !b.contains(n)).collect()
            };
            (new.first().copied(), only(&old, &new), only(&new, &old))
        };
        let was = std::mem::replace(&mut self.over, node);
        if was != node {
            let mut doc = self.doc.borrow_mut();
            doc.hover = node;
            doc.set_states();
        }
        let buttons = u8::from(self.pressed.is_some());
        let Some(script) = &mut self.script else {
            return;
        };
        let mut tell = |kind: &'static str, node: NodeId, bubbles, other: Option<NodeId>| {
            let mut event = Event::new(kind, Some(node.index() as u32), bubbles);
            event.mouse = Some([x, y]);
            // A pointer that moves has no button of its own; a mouse the first.
            let button = -i32::from(kind.starts_with("pointer"));
            let mut more = format!("\"buttons\":{buttons},\"button\":{button}");
            if let Some(n) = other {
                more += &format!(",\"relatedTarget\":{}", n.index());
            }
            event.more = Some(more);
            script.event(&event);
        };
        if was != node {
            if let Some(was) = was {
                tell("pointerout", was, true, node);
                tell("mouseout", was, true, node);
                left.iter()
                    .for_each(|&n| tell("mouseleave", n, false, node));
            }
            if let Some(node) = node {
                tell("pointerover", node, true, was);
                tell("mouseover", node, true, was);
                entered
                    .iter()
                    .rev()
                    .for_each(|&n| tell("mouseenter", n, false, was));
            }
        }
        if let Some(node) = node {
            tell("pointermove", node, true, None);
            tell("mousemove", node, true, None);
        }
    }

    /// Whether the page or the window changed since the last frame.
    pub fn changed(&self) -> bool {
        let doc = self.doc.borrow();
        #[cfg(feature = "js")]
        if !doc.canvases.drawn.is_empty() {
            return true;
        }
        !doc.drawn || doc.page.is_none() || doc.dom.changed() || !doc.around.loose.is_empty()
    }

    /// The element at this point of the page. Text is part of the one it is
    /// in.
    fn element_at(&self, x: f32, y: f32, scroll: f32) -> Option<NodeId> {
        let mut doc = self.doc.borrow_mut();
        doc.lay_out();
        let hit = prism_paint::node_at(doc.page.as_ref()?, x, y, scroll)?;
        std::iter::successors(Some(hit), |&n| doc.dom.parent(n))
            .find(|&n| doc.dom.kind(n) == NodeKind::Element)
    }

    /// Tells the page of the mouse's main button. Whether the usual thing may
    /// follow.
    fn mouse(&mut self, kind: &'static str, node: NodeId, at: [f32; 2], held: Held) -> bool {
        let buttons = u8::from(kind.ends_with("down"));
        let detail = if kind.starts_with("pointer") {
            0
        } else {
            self.clicks
        };
        let Some(script) = &mut self.script else {
            return true;
        };
        let mut event = Event::new(kind, Some(node.index() as u32), true);
        event.mouse = Some(at);
        event.more = Some(format!(
            "\"buttons\":{buttons},\"detail\":{detail},\"ctrlKey\":{},\"shiftKey\":{},\
             \"altKey\":{},\"metaKey\":{}",
            held.ctrl, held.shift, held.alt, held.meta
        ));
        script.event(&event)
    }

    /// The mouse's main button went down at this point of the page, as
    /// [`Engine::click`] takes it.
    pub fn press(&mut self, x: f32, y: f32, scroll: f32, held: Held) {
        self.pressed = self.element_at(x, y, scroll);
        let Some(node) = self.pressed else { return };
        self.active(Some(node));
        let near = |&([a, b], when): &([f32; 2], f64)| {
            (a - x).abs() < 5.0 && (b - y).abs() < 5.0 && self.now - when < 500.0
        };
        let again = self.clicked.as_ref().is_some_and(near);
        self.clicks = if again { self.clicks + 1 } else { 1 };
        for kind in ["pointerdown", "mousedown"] {
            self.mouse(kind, node, [x, y - scroll], held);
        }
    }

    fn active(&mut self, node: Option<NodeId>) {
        let mut doc = self.doc.borrow_mut();
        doc.active = node;
        doc.set_states();
    }

    /// The button went up again. If that makes a click, what [`Engine::click`]
    /// says.
    pub fn release(&mut self, x: f32, y: f32, scroll: f32, held: Held) -> Option<String> {
        let down = self.pressed.take()?;
        self.active(None);
        let node = self.element_at(x, y, scroll).unwrap_or(down);
        for kind in ["pointerup", "mouseup"] {
            self.mouse(kind, node, [x, y - scroll], held);
        }
        // A click is on what holds both ends.
        let node = {
            let dom = &self.doc.borrow().dom;
            let up = |n| std::iter::successors(Some(n), |&n| dom.parent(n));
            let both = up(node).find(|&n| up(down).any(|d| d == n))?;
            (dom.kind(both) == NodeKind::Element).then_some(both)?
        };
        self.clicked = Some(([x, y], self.now));
        self.click_on(node, x, y, scroll, held)
    }

    /// The page asks for the mouse's wheel, which turned over this point of
    /// the window. Returns whether the page may scroll by it.
    pub fn wheel(&mut self, at: [f32; 2], scroll: f32, by: [f32; 2], held: Held) -> bool {
        let Some(node) = self.element_at(at[0], at[1] + scroll, scroll) else {
            return true;
        };
        let Some(script) = &mut self.script else {
            return true;
        };
        let mut event = Event::new("wheel", Some(node.index() as u32), true);
        event.mouse = Some(at);
        event.more = Some(format!(
            "\"deltaX\":{},\"deltaY\":{},\"ctrlKey\":{},\"shiftKey\":{},\"altKey\":{},\
             \"metaKey\":{}",
            by[0], by[1], held.ctrl, held.shift, held.alt, held.meta
        ));
        script.event(&event)
    }

    /// The mouse was clicked at this point of the page, in CSS pixels from
    /// its top left, with the page scrolled down by `scroll`. The page's
    /// listeners hear of it first; then, unless they said no, the usual
    /// thing happens: a `<summary>` opens or closes, a checkbox is ticked,
    /// and the address of a link, or of a form its button sends, is given
    /// for the caller to open.
    pub fn click(&mut self, x: f32, y: f32, scroll: f32) -> Option<String> {
        self.press(x, y, scroll, Held::default());
        self.release(x, y, scroll, Held::default())
    }

    fn click_on(
        &mut self,
        node: NodeId,
        x: f32,
        y: f32,
        scroll: f32,
        held: Held,
    ) -> Option<String> {
        let go_on = self.mouse("click", node, [x, y - scroll], held);
        if self.clicks == 2 {
            self.mouse("dblclick", node, [x, y - scroll], held);
        }
        if !go_on {
            return None;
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
        let hit = prism_paint::node_at(doc.page.as_ref()?, x, y, scroll)?;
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
        doc.drawn = true;
        #[cfg(feature = "js")]
        doc.hang_canvases();
        let Doc {
            dom,
            page,
            pictures,
            styler,
            ..
        } = &mut *doc;
        let page = page.as_ref().expect("just laid out");
        DisplayList::build_with(dom, page, pictures, Some(styler))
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

/// Where the text of a script is.
enum Code {
    Here(String),
    /// In the file its `src` names.
    File(String),
}

/// The scripts of a page.
struct PageScripts {
    /// Those that run one after the other: what the parser would stop for,
    /// then `defer` and modules.
    in_order: Vec<(NodeId, Code)>,
    /// `async` ones, by their `src`: each runs whenever it comes.
    any_time: Vec<(NodeId, String)>,
}

fn scripts(dom: &Dom) -> PageScripts {
    let is = |n, kind: &str| {
        let own = dom.attr(n, "type").unwrap_or("").trim();
        own.eq_ignore_ascii_case(kind)
    };
    let javascript = |n| JS_TYPES.iter().any(|t| is(n, t));
    let (mut first, mut later, mut any_time) = (Vec::new(), Vec::new(), Vec::new());
    for n in dom.descendants(Dom::ROOT) {
        if dom.kind(n) != NodeKind::Element || dom.name(n) != "script" {
            continue;
        }
        if is(n, "importmap") {
            first.push((n, Code::Here(dom.text_content(n))));
        } else if is(n, "module") {
            later.push((n, Code::Here(dom.text_content(n))));
        } else if javascript(n) && dom.attr(n, "nomodule").is_none() {
            let Some(src) = dom.attr(n, "src") else {
                first.push((n, Code::Here(dom.text_content(n))));
                continue;
            };
            if dom.attr(n, "async").is_some() {
                any_time.push((n, src.to_owned()));
            } else if dom.attr(n, "defer").is_some() {
                later.push((n, Code::File(src.to_owned())));
            } else {
                first.push((n, Code::File(src.to_owned())));
            }
        }
    }
    first.extend(later);
    PageScripts {
        in_order: first,
        any_time,
    }
}

/// The `type`s that mark a classic script.
const JS_TYPES: &[&str] = &[
    "",
    "text/javascript",
    "application/javascript",
    "text/ecmascript",
    "application/ecmascript",
    "application/x-javascript",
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

    /// The same with every box where its `transform` takes it, as
    /// `getBoundingClientRect()` says it.
    pub fn shown_rect(&self, node: u32) -> Option<[f32; 4]> {
        let mut doc = self.0.borrow_mut();
        doc.lay_out();
        let node = doc.dom.node_at(node)?;
        prism_paint::client_rect(&doc.dom, doc.page.as_ref()?, node)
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
