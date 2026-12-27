// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The host interface: everything PRISM JS asks of the browser around it.
//!
//! It is kept narrow on purpose. The engine prints through the host, reads
//! and changes the page through one function, [`Host::page`], and asks
//! layout questions through another, [`Host::refract`]. DOM nodes are
//! opaque ids ([`NodeId`]); the engine never sees the DOM.
//!
//! **Refraction.** When a script reads layout, like `el.offsetHeight` or
//! `el.getBoundingClientRect()`, the answer depends on layout. Every such
//! read goes through `refract`, given the node and the question. Later,
//! PRISM will answer it by laying out only the boxes the answer depends
//! on, using the Tiny DOM's change tracking. For now hosts may answer
//! with anything, and tests use a fake host.

use crate::engine::Engine;
use std::collections::VecDeque;

/// An opaque handle for a DOM node, chosen by the host.
pub type NodeId = u32;

/// A layout question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    OffsetWidth,
    OffsetHeight,
    OffsetTop,
    OffsetLeft,
    ClientWidth,
    ClientHeight,
    ScrollWidth,
    ScrollHeight,
    ScrollTop,
    ScrollLeft,
    /// `getBoundingClientRect()`: the answer is a rectangle.
    BoundingRect,
}

/// The property names that ask a layout question, and the question each asks.
pub(crate) const LAYOUT_PROPS: &[(&str, Layout)] = &[
    ("offsetWidth", Layout::OffsetWidth),
    ("offsetHeight", Layout::OffsetHeight),
    ("offsetTop", Layout::OffsetTop),
    ("offsetLeft", Layout::OffsetLeft),
    ("clientWidth", Layout::ClientWidth),
    ("clientHeight", Layout::ClientHeight),
    ("scrollWidth", Layout::ScrollWidth),
    ("scrollHeight", Layout::ScrollHeight),
    ("scrollTop", Layout::ScrollTop),
    ("scrollLeft", Layout::ScrollLeft),
];

/// A layout answer: a rectangle in CSS pixels. A question about one
/// number reads one field: `...Width` reads `width`, `...Height` reads
/// `height`, `...Top` reads `y` and `...Left` reads `x`. So a host can
/// answer `offsetWidth` and `offsetTop` with the same offset box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What a call of WebGL gives back.
#[derive(Clone, Debug, PartialEq)]
pub enum Given {
    Nothing,
    Number(f64),
    Numbers(Vec<f64>),
    Text(String),
    Bytes(Vec<u8>),
}

/// What the engine needs from its host.
pub trait Host {
    /// Prints one line of `console.log` output.
    fn print(&mut self, line: &str);
    /// Refraction: answers layout question `q` about node `node`.
    fn refract(&mut self, node: NodeId, q: Layout) -> Rect;
    /// Reads or changes the page (see [`Ask`]). A host without a page
    /// keeps this default and answers nothing.
    fn page(&mut self, _ask: Ask) -> Answer {
        Answer::Nothing
    }
    /// Whether something that has run for so long without a pause, and is not
    /// a script that counts its steps, may go on.
    fn may_go_on(&mut self, ran: std::time::Duration) -> bool {
        ran.as_secs() < 20
    }
    /// A script asks the network for something: `about` says what, in JSON
    /// with an `id`. The answer goes to [`Engine::arrived`] with that id.
    fn send(&mut self, _about: &str, _body: Vec<u8>) {}
    /// The same, but the script waits for the answer: its description in
    /// JSON (empty if it failed) and its bytes.
    fn send_now(&mut self, _about: &str, _body: Vec<u8>) -> (String, Vec<u8>) {
        Default::default()
    }
    /// Does something with bytes for a script, by name: draws a picture on
    /// a canvas, looks in a database, starts a worker. Nothing if it cannot.
    fn work(&mut self, _what: &str, _text: &str, _body: Vec<u8>) -> Option<(String, Vec<u8>)> {
        None
    }
    /// Makes the calls in `ops` on the canvas `id`; `texts` are those the
    /// calls name by number.
    fn draw(&mut self, _id: u32, _ops: &[f64], _texts: &[String]) {}
    /// Makes the WebGL call `op`, by its place in the host's list of them,
    /// on the canvas `id`.
    fn gl(&mut self, _id: u32, _op: u32, _n: &[f64], _text: &str, _data: &[u8]) -> Given {
        Given::Nothing
    }
}

/// The node number of the document itself.
pub const DOCUMENT: NodeId = 0;

/// A step from one node to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Parent,
    First,
    Last,
    Next,
    Previous,
}

/// One question about the page, or one change to it. Names of elements,
/// attributes and CSS properties are written as HTML and CSS write them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask<'a> {
    /// The first element whose `id` is this: a node or nothing.
    ById(&'a str),
    /// The elements inside `node` that match a selector list, in page
    /// order: nodes, or an error for a selector that does not read.
    Select {
        node: NodeId,
        selectors: &'a str,
    },
    /// The first of them only.
    First {
        node: NodeId,
        selectors: &'a str,
    },
    /// Whether `node` matches a selector list: a number, 1 or 0.
    Matches {
        node: NodeId,
        selectors: &'a str,
    },
    /// What kind of node it is: a number, as `nodeType` gives it.
    Kind(NodeId),
    /// An element's tag, or `#text` and the like.
    Name(NodeId),
    /// The nearest node that way: a node or nothing. With `elements`, the
    /// nearest element.
    Step {
        node: NodeId,
        step: Step,
        elements: bool,
    },
    /// Every child: nodes. With `elements`, only elements.
    Children {
        node: NodeId,
        elements: bool,
    },
    /// An attribute's value: text or nothing.
    Attr {
        node: NodeId,
        name: &'a str,
    },
    /// The names of an element's attributes: text, one on each line.
    AttrNames(NodeId),
    /// Sets an attribute, or takes it away.
    SetAttr {
        node: NodeId,
        name: &'a str,
        value: Option<&'a str>,
    },
    /// All text in a node.
    Text(NodeId),
    SetText {
        node: NodeId,
        text: &'a str,
    },
    /// A node's contents as HTML; with `outer`, the node too.
    Html {
        node: NodeId,
        outer: bool,
    },
    /// Reads HTML as contents for `node` into a new fragment: a node.
    Read {
        node: NodeId,
        html: &'a str,
    },
    /// Makes a node outside the page: a node.
    Element(&'a str),
    TextNode(&'a str),
    Comment(&'a str),
    Fragment,
    /// A copy outside the page: a node.
    Clone {
        node: NodeId,
        deep: bool,
    },
    /// Puts `child` into `node` before `before`, or last. Nothing, or an
    /// error if it cannot go there.
    Insert {
        node: NodeId,
        child: NodeId,
        before: Option<NodeId>,
    },
    /// Takes a node out of the page.
    Remove(NodeId),
    /// A property of the `style` attribute: text, or nothing if there is no
    /// property of that name.
    Style {
        node: NodeId,
        name: &'a str,
    },
    /// Sets one, or takes it away if `value` is empty.
    SetStyle {
        node: NodeId,
        name: &'a str,
        value: &'a str,
        important: bool,
    },
    /// Anything else, by name: what `lib/page/` needs of a browser. `text`
    /// says more about it. A host may answer nothing to those it does not
    /// know.
    More {
        what: &'a str,
        node: NodeId,
        text: &'a str,
    },
    /// A property as styled and laid out: text or nothing.
    Computed {
        node: NodeId,
        name: &'a str,
    },
}

/// What the page answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Nothing,
    Number(u32),
    Text(String),
    Node(NodeId),
    Nodes(Vec<NodeId>),
    /// It cannot be done: the error's name, like `HierarchyRequestError`,
    /// and what was wrong.
    Error(String, String),
}

/// Answers saved in a Light Trail, to give back in order on replay.
#[derive(Default)]
pub(crate) struct Replay {
    pub layout: VecDeque<f64>,
    pub page: VecDeque<Answer>,
}

/// A host that prints to standard output and answers every layout
/// question with zeros.
pub struct StdHost;

impl Host for StdHost {
    fn print(&mut self, line: &str) {
        println!("{line}");
    }
    fn refract(&mut self, _node: NodeId, _q: Layout) -> Rect {
        Rect::default()
    }
}

/// A host that keeps its output in memory. Handy for tests.
#[derive(Default)]
pub struct BufferHost {
    pub output: String,
}

impl Host for BufferHost {
    fn print(&mut self, line: &str) {
        self.output.push_str(line);
        self.output.push('\n');
    }
    fn refract(&mut self, _node: NodeId, _q: Layout) -> Rect {
        Rect::default()
    }
}

impl Engine {
    /// Asks the host a layout question. Every layout read goes through
    /// here, so the answers can be recorded in the Light Trail and given
    /// back on replay.
    pub(crate) fn layout_rect(&mut self, node: NodeId, q: Layout) -> Rect {
        let r = match &mut self.replaying {
            Some(saved) => {
                let mut next = || saved.layout.pop_front().unwrap_or(0.0);
                Rect { x: next(), y: next(), width: next(), height: next() }
            }
            None => self.host.refract(node, q),
        };
        if self.trail.on() {
            for answer in [r.x, r.y, r.width, r.height] {
                self.trail.push(crate::trail::Event::Refract { node, answer: answer.to_bits() });
            }
        }
        r
    }

    /// Asks the host a layout question about one number.
    pub(crate) fn refract(&mut self, node: NodeId, q: Layout) -> f64 {
        use Layout::*;
        let r = self.layout_rect(node, q);
        match q {
            OffsetWidth | ClientWidth | ScrollWidth | BoundingRect => r.width,
            OffsetHeight | ClientHeight | ScrollHeight => r.height,
            OffsetTop | ScrollTop => r.y,
            OffsetLeft | ScrollLeft => r.x,
        }
    }

    /// Asks the host about the page, or to change it. Like a layout read,
    /// the answer goes into the Light Trail and comes back on replay.
    pub(crate) fn page_now(&mut self, ask: Ask) -> Answer {
        let answer = match &mut self.replaying {
            Some(saved) => saved.page.pop_front().unwrap_or(Answer::Nothing),
            None => self.host.page(ask),
        };
        if self.trail.on() {
            self.trail.push(crate::trail::Event::Page(answer.clone()));
        }
        answer
    }

    /// Prints a line through the host (and into the Light Trail).
    pub(crate) fn print(&mut self, line: &str) {
        if self.trail.on() {
            self.trail.output.push_str(line);
            self.trail.output.push('\n');
        }
        self.host.print(line);
    }
}
