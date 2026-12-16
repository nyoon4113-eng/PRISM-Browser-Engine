// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The host interface: everything PRISM JS asks of the browser around it.
//!
//! It is kept narrow on purpose. The engine prints through the host,
//! finds elements through [`Host::element_by_id`] and asks layout
//! questions through one function, [`Host::refract`]. DOM nodes are opaque
//! ids ([`NodeId`]); the engine never sees the DOM.
//!
//! **Refraction.** When a script reads layout, like `el.offsetHeight` or
//! `el.getBoundingClientRect()`, the answer depends on layout. Every such
//! read goes through `refract`, given the node and the question. Later,
//! PRISM will answer it by laying out only the boxes the answer depends
//! on, using the Tiny DOM's change tracking. For now hosts may answer
//! with anything, and tests use a fake host.

use crate::engine::Engine;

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

/// What the engine needs from its host.
pub trait Host {
    /// Prints one line of `console.log` output.
    fn print(&mut self, line: &str);
    /// Refraction: answers layout question `q` about node `node`.
    fn refract(&mut self, node: NodeId, q: Layout) -> Rect;
    /// `document.getElementById`: the element whose `id` is `id`. A host
    /// without a page keeps this default and finds nothing.
    fn element_by_id(&mut self, _id: &str) -> Option<NodeId> {
        None
    }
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
                let mut next = || saved.pop_front().unwrap_or(0.0);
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

    /// Asks the host for the element whose `id` is `id`. Like a layout
    /// read, the answer goes into the Light Trail and comes back on replay.
    pub(crate) fn element_by_id(&mut self, id: &str) -> Option<NodeId> {
        let found = match &mut self.replaying {
            Some(saved) => {
                let n = saved.pop_front().unwrap_or(-1.0);
                (n >= 0.0).then_some(n as NodeId)
            }
            None => self.host.element_by_id(id),
        };
        if self.trail.on() {
            let answer = found.map_or(-1.0, f64::from).to_bits();
            self.trail.push(crate::trail::Event::Refract { node: crate::trail::LOOKUP, answer });
        }
        found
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
