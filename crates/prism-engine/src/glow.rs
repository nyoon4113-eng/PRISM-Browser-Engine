// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM JS, plugged in: each page's scripts run in a Glow engine whose
//! host is the page's [`Window`].

use crate::{Script, ScriptMaker, Window};
use prism_js::{Engine as Js, Host, Layout, NodeId, Options, Rect};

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
            ..Options::default()
        };
        Box::new(Glow(Js::new(Box::new(Page(window)), opts))) as Box<dyn Script>
    })
}

struct Glow(Js);

impl Script for Glow {
    fn run(&mut self, source: &str) -> Result<(), String> {
        self.0.run(source).map(|_| ()).map_err(|e| e.to_string())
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
            OffsetWidth | OffsetHeight | OffsetTop | OffsetLeft | BoundingRect => self.0.rect(node),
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

    fn element_by_id(&mut self, id: &str) -> Option<NodeId> {
        self.0.element_by_id(id)
    }
}
