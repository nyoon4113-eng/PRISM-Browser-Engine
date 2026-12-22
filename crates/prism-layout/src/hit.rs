// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finding what is under the mouse.

use crate::Page;
use crate::style::Position;
use prism_css::{Value, kw};
use prism_dom::NodeId;

impl Page {
    /// The node whose box shows on top at (`x`, `y`) of the page, with the
    /// page scrolled down by `scroll` (a fixed box stays where it is on the
    /// screen). Boxes are compared by the `z-index` of the outermost box
    /// around them that has one, then by being positioned, then by which
    /// comes later; boxes cut off by `overflow` count only where they show.
    pub fn node_at(&self, x: f32, y: f32, scroll: f32) -> Option<NodeId> {
        /// What a box takes from the ones around it.
        #[derive(Clone, Copy)]
        struct Around {
            /// Its `z-index`, once one box around it has one, and whether
            /// it is positioned.
            layer: (i32, bool),
            settled: bool,
            fixed: bool,
            /// It is cut off here.
            cut: bool,
        }
        let start = Around {
            layer: (0, false),
            settled: false,
            fixed: false,
            cut: false,
        };
        let mut best: Option<((i32, bool), NodeId)> = None;
        let mut todo = vec![(0u32, start)];
        while let Some((b, mut a)) = todo.pop() {
            let d = self.boxes.get(b);
            let css = &d.style.css;
            let o = &self.out[b as usize];
            let positioned = d.style.position != Position::Static;
            a.fixed |= d.style.position == Position::Fixed;
            if !a.settled {
                match css.z_index() {
                    Value::Number(z) if positioned => {
                        a.layer = (*z as i32, true);
                        a.settled = true;
                    }
                    _ => a.layer.1 |= positioned,
                }
            }
            let down = if a.fixed { y - scroll } else { y };
            let inside = x >= o.page[0]
                && x < o.page[0] + o.w
                && down >= o.page[1]
                && down < o.page[1] + o.h;
            let shown = *css.visibility() == Value::Keyword(kw::visibility::VISIBLE);
            if inside
                && !a.cut
                && shown
                && let Some(n) = d.node
                && best.is_none_or(|(layer, _)| a.layer >= layer)
            {
                best = Some((a.layer, n));
            }
            a.cut |= d.style.clips && !inside && b != 0;
            let at = todo.len();
            todo.extend(self.boxes.children(b).map(|c| (c, a)));
            todo[at..].reverse();
        }
        best.map(|b| b.1)
    }
}
