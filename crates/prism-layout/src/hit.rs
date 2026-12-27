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
    /// screen). Boxes are compared by the `z-index` of the boxes around them
    /// that have one, from the outermost in, then by being positioned, then
    /// by which comes later; boxes cut off by `overflow` count only where
    /// they show, and those with `pointer-events: none` not at all.
    ///
    /// `moves` gives the matrix a box and what is in it are moved by (their
    /// `transform`), if any: `x' = m[0] x + m[2] y + m[4]`, and `y'` alike.
    pub fn node_at(
        &self,
        x: f32,
        y: f32,
        scroll: f32,
        moves: &dyn Fn(u32) -> Option<[f32; 6]>,
    ) -> Option<NodeId> {
        /// What a box takes from the ones around it.
        #[derive(Clone, Copy)]
        struct Around {
            /// The stacking context it is in, of `contexts`.
            context: usize,
            /// In that, its `z-index` and whether it is positioned.
            layer: (i32, bool),
            fixed: bool,
            /// The point, as it is in this box before anything moved it.
            at: [f32; 2],
            /// It is cut off here.
            cut: bool,
        }
        let start = Around {
            context: 0,
            layer: (0, false),
            fixed: false,
            at: [x, y],
            cut: false,
        };
        // For each stacking context, the layers it is in, from the page's
        // own down. What is later in the order of these is on top.
        let mut contexts: Vec<Vec<(i32, bool)>> = vec![vec![]];
        let mut best: Option<(Vec<(i32, bool)>, NodeId)> = None;
        let mut todo = vec![(0u32, start)];
        while let Some((b, mut a)) = todo.pop() {
            let d = self.boxes.get(b);
            let css = &d.style.css;
            let o = &self.out[b as usize];
            let positioned = d.style.position != Position::Static;
            if d.style.position == Position::Fixed && !a.fixed {
                a.fixed = true;
                a.at[1] -= scroll;
            }
            let moved = moves(b);
            if let Some([p, q, r, s, e, f]) = moved {
                let (x, y, by) = (a.at[0] - e, a.at[1] - f, p * s - q * r);
                // One pressed flat shows nowhere.
                a.cut |= by == 0.0;
                a.at = [(s * x - r * y) / by, (p * y - q * x) / by];
            }
            let mut place = contexts[a.context].clone();
            match css.z_index() {
                Value::Number(z) if positioned => {
                    place.push((*z as i32, true));
                    a.context = contexts.len();
                    a.layer = (0, false);
                    contexts.push(place.clone());
                }
                // What is moved is a stacking context too.
                _ if moved.is_some() => {
                    place.push((0, true));
                    a.context = contexts.len();
                    a.layer = (0, false);
                    contexts.push(place.clone());
                }
                _ => {
                    a.layer.1 |= positioned;
                    place.push(a.layer);
                }
            }
            let [x, y] = a.at;
            let inside = x >= o.page[0]
                && x < o.page[0] + o.w
                && y >= o.page[1]
                && y < o.page[1] + o.h;
            let shown = *css.visibility() == Value::Keyword(kw::visibility::VISIBLE)
                && *css.pointer_events() != Value::Keyword(kw::pointer_events::NONE);
            if inside
                && !a.cut
                && shown
                && let Some(n) = d.node
                && best.as_ref().is_none_or(|(top, _)| place >= *top)
            {
                best = Some((place, n));
            }
            a.cut |= d.style.clips && !inside && b != 0;
            let at = todo.len();
            todo.extend(self.boxes.children(b).map(|c| (c, a)));
            todo[at..].reverse();
        }
        best.map(|b| b.1)
    }
}
