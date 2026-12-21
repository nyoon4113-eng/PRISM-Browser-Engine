// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Vertical writing (`writing-mode: vertical-lr` and `vertical-rl`), done
//! by turning the page a quarter turn.
//!
//! In vertical text, lines run down the page and stack across it. That is
//! horizontal layout with x and y swapped. So an element with vertical
//! writing inside horizontal text gets two boxes:
//!
//! - an outer box ([`Kind::Ortho`]) that its parent sizes and places like
//!   any other, with the element's own width, height, margins, padding and
//!   border;
//! - an inner box, its only child, that holds the content. The inner box
//!   and everything inside it have their styles turned ([`turned`]): width
//!   and height swap, and so do the sides. The usual horizontal layout
//!   then works on them unchanged.
//!
//! When the page is placed, [`turn_back`] turns those boxes back. A page
//! with no vertical text never makes an outer box, and every step here is
//! skipped: horizontal pages pay nothing for it.
//!
//! Text inside vertical boxes is still drawn across: only the boxes turn.

use crate::layout::{Collapse, Cx, View, definite_height, used_height};
use crate::style::{BoxStyle, Lp, Position, Size};
use crate::tree::Kind;
use prism_css::kw::writing_mode as wm;

/// Lines run down; they stack left to right (`vertical-lr`).
pub const LR: u8 = 1;
/// Lines run down; they stack right to left (`vertical-rl`).
pub const RL: u8 = 2;

/// [`LR`], [`RL`] or 0 (horizontal) for a `writing-mode` keyword.
pub fn mode(keyword: u8) -> u8 {
    match keyword {
        wm::VERTICAL_LR | wm::SIDEWAYS_LR => LR,
        wm::VERTICAL_RL | wm::SIDEWAYS_RL => RL,
        _ => 0,
    }
}

/// Physical sides (top, right, bottom, left) as the turned layout sees
/// them. Its top is where lines stack from (the left in `vertical-lr`,
/// the right in `vertical-rl`) and its left is where lines start (the
/// top).
fn sides<T: Copy>(p: [T; 4], mode: u8) -> [T; 4] {
    if mode == RL {
        [p[1], p[2], p[3], p[0]]
    } else {
        [p[3], p[2], p[1], p[0]]
    }
}

/// The turned sides back as physical ones: the reverse of [`sides`].
fn unturn<T: Copy>(t: [T; 4], mode: u8) -> [T; 4] {
    if mode == RL {
        [t[3], t[0], t[1], t[2]]
    } else {
        [t[3], t[2], t[1], t[0]]
    }
}

/// `s` as the turned layout sees it, with width and height (and the
/// sides) swapped. `mode` is the writing mode of the turned part of the
/// page, which an element inside it may not share.
pub fn turned(s: &BoxStyle, mode: u8) -> BoxStyle {
    BoxStyle {
        width: s.height,
        height: s.width,
        min_width: s.min_height,
        min_height: s.min_width,
        max_width: s.max_height,
        max_height: s.max_width,
        ratio: s.ratio.map(|(r, auto)| (1.0 / r, auto)),
        margin: sides(s.margin, mode),
        padding: sides(s.padding, mode),
        border: sides(s.border, mode),
        inset: sides(s.inset, mode),
        scrolls: [s.scrolls[1], s.scrolls[0]],
        vertical: mode,
        ..s.clone()
    }
}

/// The inner box's style: the element's turned, without what the outer
/// box already has (its size, margins, padding, border and float).
pub fn inner(s: &BoxStyle) -> BoxStyle {
    BoxStyle {
        width: Size::Auto,
        height: Size::Auto,
        min_width: Size::Auto,
        min_height: Size::Auto,
        max_width: Size::None,
        max_height: Size::None,
        ratio: None,
        margin: [Some(Lp::ZERO); 4],
        padding: [Lp::ZERO; 4],
        border: [0.0; 4],
        inset: [None; 4],
        // Absolute boxes inside count from the inner box.
        position: match s.position {
            Position::Static => Position::Static,
            _ => Position::Relative,
        },
        inline: false,
        list_item: false,
        line_clamp: 0,
        columns: (0, f32::NAN),
        content_visibility: 0,
        float: 0,
        clear: 0,
        clips: false,
        scrolls: [false; 2],
        ..turned(s, s.vertical)
    }
}

/// Step 1 for outer box `b`: its width is the inner box's height, laid
/// out across the room it would get.
pub fn intrinsic(cx: &Cx, v: &mut View, b: u32) -> (f32, f32) {
    let inner = cx.boxes.get(b).first;
    let across = room(cx, v, b, inner);
    lay(cx, v, inner, across, f32::NAN);
    let h = v.get(inner).h;
    (h, h)
}

/// How long the inner box's lines are: the outer box's height if that is
/// known, else as long as its content wants within the window's height
/// (CSS Writing Modes 7.3).
fn room(cx: &Cx, v: &View, b: u32, inner: u32) -> f32 {
    match definite_height(cx, v, b) {
        Some(h) => h,
        None => {
            let o = v.get(inner);
            o.max.min(o.min.max(cx.viewport[1]))
        }
    }
}

/// Sets the inner box's width (its lines' length) and height (fixed if
/// not NaN), and lays it out.
fn lay(cx: &Cx, v: &mut View, inner: u32, w: f32, h: f32) {
    let o = v.set(inner);
    o.w = w;
    o.fixed_h = h;
    o.avail_h = h;
    crate::layout::layout_tree(cx, v, inner);
}

/// Step 2 for outer box `b`: the inner box's lines are as long as `b` is
/// high, and it is as tall as `b` is wide.
pub fn size_children(cx: &Cx, v: &mut View, b: u32) {
    let inner = cx.boxes.get(b).first;
    let across = room(cx, v, b, inner);
    let tall = v.get(b).content_w();
    let o = v.set(inner);
    o.w = across;
    o.fixed_h = tall;
    o.avail_h = tall;
}

/// Step 3 for outer box `b`: places the inner box in its content box, and
/// takes its height from the inner box's width.
pub fn finish(cx: &Cx, v: &mut View, b: u32) {
    let inner = cx.boxes.get(b).first;
    let (x, y) = (v.get(b).content_x(), v.get(b).content_y());
    let o = v.set(inner);
    o.x = x;
    o.y = y;
    let content = o.w;
    let h = used_height(cx, v, b, content);
    let out = v.set(b);
    out.h = h;
    out.baseline = f32::NAN;
    out.last_baseline = f32::NAN;
    out.mt = Collapse::of(out.margin[0]);
    out.mb = Collapse::of(out.margin[2]);
}

/// Turns the inside of every outer box back, once the page is placed:
/// positions and sizes on the page, and the sides, become physical again.
pub fn turn_back(cx: &Cx, v: &mut View) {
    for b in 0..cx.boxes.len() as u32 {
        if cx.kind(b) != Kind::Ortho {
            continue;
        }
        let inner = cx.boxes.get(b).first;
        let mode = cx.style(inner).vertical;
        let io = v.get(inner);
        let (at, tall) = (io.page, io.h);
        let mut stack = vec![inner];
        while let Some(c) = stack.pop() {
            stack.extend(cx.boxes.children(c));
            let o = v.set(c);
            let (u, w) = (o.page[0] - at[0], o.page[1] - at[1]);
            let x = if mode == RL { tall - w - o.h } else { w };
            o.page = [at[0] + x, at[1] + u];
            (o.w, o.h) = (o.h, o.w);
            o.margin = unturn(o.margin, mode);
            o.padding = unturn(o.padding, mode);
            o.border = unturn(o.border, mode);
        }
        // Positions from each box's layout parent follow the page.
        let mut stack = vec![inner];
        while let Some(c) = stack.pop() {
            stack.extend(cx.boxes.children(c));
            let lp = v.get(c).lp;
            let lp = if lp == crate::tree::NONE {
                cx.boxes.get(c).parent
            } else {
                lp
            };
            let base = v.get(lp).page;
            let o = v.set(c);
            o.x = o.page[0] - base[0];
            o.y = o.page[1] - base[1];
        }
    }
}
