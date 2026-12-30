// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The last pass, in page order on one thread: where every box is on the
//! page, with relative offsets, and absolutely positioned boxes placed in
//! their containing blocks (CSS 2.1 10.3.7 and 10.6.4).

use crate::grid::self_align;
use crate::layout::{Cx, Extra, Fit, View, layout_tree, set_width};
use crate::style::{Align, Lp, Position, Size};
use crate::tree::{ABS, Kind, NONE, positioned};
use prism_css::kw;

/// Sets `page` for every box, placing absolute boxes on the way.
pub fn place(cx: &Cx, v: &mut View) {
    let n = cx.boxes.len();
    // What relative offsets add up to at each box, ancestors included.
    let mut rel = vec![[0.0f32; 2]; n];
    let mut stack = vec![0u32];
    v.set(0).page = [0.0, 0.0];
    while let Some(b) = stack.pop() {
        let d = cx.boxes.get(b);
        if b != 0 {
            let p = d.parent;
            let mut r = rel[p as usize];
            if d.has(ABS) {
                // Placed on the page as it is: what is inside counts from it.
                absolute(cx, v, b, &rel);
                r = [0.0, 0.0];
            } else {
                // Text has the style of the element it is in, which moved.
                let moved = matches!(d.style.position, Position::Relative | Position::Sticky);
                if moved && d.kind != Kind::Text {
                    let off = offset(cx, v, b);
                    r = [r[0] + off[0], r[1] + off[1]];
                }
                let o = v.get(b);
                let lp = if o.lp == NONE { p } else { o.lp };
                let base = v.get(lp);
                let lr = rel[lp as usize];
                let mut page = [
                    base.page[0] - lr[0] + o.x + r[0],
                    base.page[1] - lr[1] + o.y + base.shift + r[1],
                ];
                if d.style.position == Position::Sticky {
                    let dy = sticky(cx, v, b, page[1]);
                    page[1] += dy;
                    r[1] += dy;
                }
                v.set(b).page = page;
            }
            rel[b as usize] = r;
        }
        let kids: Vec<u32> = cx.boxes.children(b).collect();
        stack.extend(kids.into_iter().rev());
    }
    if cx.boxes.vertical {
        crate::vertical::turn_back(cx, v);
    }
}

/// The containing block of an absolute box: the padding box of its
/// nearest positioned or transformed ancestor, or the window. A fixed box
/// skips positioned ancestors and stops only at a transformed one. Gives
/// the box and the rectangle on the page.
fn containing_block(cx: &Cx, v: &View, b: u32) -> (u32, [f32; 4]) {
    let d = cx.boxes.get(b);
    let fixed = d.style.position == Position::Fixed;
    let mut up = d.parent;
    while up != NONE && up != 0 {
        let s = cx.style(up);
        if s.holds_fixed || (!fixed && positioned(s)) {
            break;
        }
        up = cx.boxes.get(up).parent;
    }
    if up == NONE || up == 0 {
        return (0, [0.0, 0.0, cx.viewport[0], cx.viewport[1]]);
    }
    let o = v.get(up);
    let x = o.page[0] + o.border[3];
    let y = o.page[1] + o.border[0];
    // A grid's absolute child sits in the area its lines name.
    if let Some(Extra::Grid(g)) = o.extra.as_deref()
        && up == d.parent
        && let Some((_, [ax, ay, aw, ah])) = g.abs.iter().find(|a| a.0 == b)
    {
        return (up, [x + ax, y + ay, *aw, *ah]);
    }
    let w = (o.w - o.border[1] - o.border[3]).max(0.0);
    let h = (o.h - o.border[0] - o.border[2]).max(0.0);
    (up, [x, y, w, h])
}

fn inset(lp: Option<Lp>, base: f32) -> Option<f32> {
    lp.map(|l| l.of(base))
}

/// Sizes and places an absolute box, and lays out what is in it.
fn absolute(cx: &Cx, v: &mut View, b: u32, rel: &[[f32; 2]]) {
    let s = cx.style(b);
    let (cb, [cbx, cby, cbw, cbh]) = containing_block(cx, v, b);
    // Where it would have been in the flow.
    let o = v.get(b);
    let sref = if o.lp == NONE {
        cx.boxes.get(b).parent
    } else {
        o.lp
    };
    let so = v.get(sref);
    let sr = rel[sref as usize];
    let pr = rel[cx.boxes.get(b).parent as usize];
    let static_x = so.page[0] - sr[0] + pr[0] + o.static_pos[0];
    let static_y = so.page[1] - sr[1] + pr[1] + so.shift + o.static_pos[1];
    // In a grid area, the static position is the area's corner. Held by a
    // box further out, it is the grid's content corner, as if the box were
    // the grid's only item.
    let parent = cx.boxes.get(b).parent;
    let grid = cx.kind(parent) == Kind::Grid;
    let area = cb == parent && grid;
    let pad = v.get(parent).padding;
    let (static_x, static_y) = match (area, grid && sref == parent) {
        (true, _) => (cbx, cby),
        // Its right edge is the static x in right-to-left text.
        (false, true) if cx.style(parent).rtl => (static_x - pad[1], static_y + pad[0]),
        (false, true) => (static_x + pad[3], static_y + pad[0]),
        (false, false) => (static_x, static_y),
    };
    let area_len = |axis: usize| area.then_some([cbw, cbh][axis]);
    let rtl = cx.style(cb).rtl;
    let [mut left, mut right, top, mut bottom] = [
        inset(s.inset[3], cbw),
        inset(s.inset[1], cbw),
        inset(s.inset[0], cbh),
        inset(s.inset[2], cbh),
    ];
    // When the insets cross, the weaker one (at the end side) gives way so
    // the room between them is zero rather than negative.
    if let (Some(l), Some(r)) = (left, right)
        && l + r > cbw
    {
        match rtl {
            true => left = Some(cbw - r),
            false => right = Some(cbw - l),
        }
    }
    if let (Some(t), Some(bt)) = (top, bottom)
        && t + bt > cbh
    {
        bottom = Some(cbh - t);
    }
    // Width.
    let room = cbw - left.unwrap_or(0.0) - right.unwrap_or(0.0);
    set_width(cx, v, b, cbw, cbh, Fit::Shrink(room));
    let o = v.get(b).clone();
    let auto_ml = s.margin[3].is_none();
    let auto_mr = s.margin[1].is_none();
    let (mut ml, mut mr) = (
        if auto_ml { 0.0 } else { o.margin[3] },
        if auto_mr { 0.0 } else { o.margin[1] },
    );
    let mut w = o.w;
    // A table shrinks to fit rather than filling the room.
    // So does a box whose `aspect-ratio` carries its set height over.
    let ratio = crate::layout::box_ratio(cx, b).is_some();
    let auto_w = s.width == Size::Auto
        && !matches!(cx.kind(b), Kind::Replaced | Kind::Table)
        && !(ratio && s.height != Size::Auto);
    if auto_w && left.is_some() && right.is_some() {
        let bp = o.bp()[0];
        let content = room - ml - mr - bp;
        w = crate::layout::clamp_width(cx, v, b, content, cbw, bp) + bp;
    }
    let x = match (left, right) {
        (Some(l), Some(_)) => {
            let free = room - w - ml - mr;
            match (auto_ml, auto_mr) {
                // Auto margins share the room, but never below zero on the
                // start side.
                (true, true) if free >= 0.0 => (ml, mr) = (free / 2.0, free / 2.0),
                (true, true) if rtl => ml = free,
                (true, true) => mr = free,
                (true, false) => ml = free,
                (false, true) => mr = free,
                (false, false) => {}
            }
            let shift = match auto_ml || auto_mr {
                true => 0.0,
                false => {
                    let a = abs_align(s.justify_self, true, rtl);
                    let start = if rtl { 1.0 } else { 0.0 };
                    let unsafe_ = s.unsafe_align & crate::style::UNSAFE_JUSTIFY != 0;
                    aligned(a, start, free, unsafe_)
                }
            };
            l + ml + shift
        }
        (Some(l), None) => l + ml,
        (None, Some(r)) => cbw - r - mr - w,
        (None, None) => static_x - cbx + ml + static_shift(cx, v, b, 0, ml + w + mr, area_len(0)),
    };
    // Height, if the insets decide it.
    let mut fixed_h = f32::NAN;
    // A table is as tall as its rows, whatever its insets say.
    // An `aspect-ratio` gives the height from the width instead.
    let auto_h =
        s.height == Size::Auto && !matches!(cx.kind(b), Kind::Replaced | Kind::Table) && !ratio;
    let (mt, mb) = (
        s.margin[0].map_or(0.0, |m| m.of(cbw)),
        s.margin[2].map_or(0.0, |m| m.of(cbw)),
    );
    if let (true, Some(t), Some(bt)) = (auto_h, top, bottom) {
        let bp = o.bp()[1];
        let content = (cbh - t - bt - mt - mb - bp).max(0.0);
        fixed_h = crate::layout::clamp_height(cx, v, b, content, f32::NAN) + bp;
    }
    {
        let out = v.set(b);
        out.w = w;
        out.margin[3] = ml;
        out.margin[1] = mr;
        out.margin[0] = mt;
        out.margin[2] = mb;
        out.avail_h = cbh;
        out.fixed_h = fixed_h;
    }
    layout_tree(cx, v, b);
    let o = v.get(b).clone();
    let h = o.h;
    let (auto_mt, auto_mb) = (s.margin[0].is_none(), s.margin[2].is_none());
    let mut mt = mt;
    let y = match (top, bottom) {
        (Some(t), Some(bt)) => {
            // Unlike across, auto margins down share the room even when it
            // is negative.
            let free = cbh - t - bt - h - mt - mb;
            let shift = match (auto_mt, auto_mb) {
                (true, true) => {
                    mt = free / 2.0;
                    0.0
                }
                (true, false) => {
                    mt = free;
                    0.0
                }
                (false, true) => 0.0,
                (false, false) => {
                    let a = abs_align(s.align_self, false, false);
                    let unsafe_ = s.unsafe_align & crate::style::UNSAFE_SELF != 0;
                    aligned(a, 0.0, free, unsafe_)
                }
            };
            t + mt + shift
        }
        (Some(t), None) => t + mt,
        (None, Some(bt)) => cbh - bt - mb - h,
        (None, None) => static_y - cby + mt + static_shift(cx, v, b, 1, mt + h + mb, area_len(1)),
    };
    let cbo = v.get(cb);
    let (bx, by) = if cb == 0 {
        (0.0, 0.0)
    } else {
        (cbo.border[3], cbo.border[0])
    };
    let page = [cbx + x, cby + y];
    let out = v.set(b);
    out.margin[0] = mt;
    out.x = x + bx;
    out.y = y + by;
    out.lp = cb;
    out.page = page;
}

/// Where an absolute box's own `justify-self` or `align-self` puts it
/// between its insets, from 0 (start) to 1 (end), across when `horizontal`.
fn abs_align(a: Align, horizontal: bool, rtl: bool) -> f32 {
    edge(a, horizontal, rtl && horizontal)
}

/// How far alignment `a` (0 to 1) moves a box with `free` room left over;
/// a box that does not fit sits at `start` (0 or 1) unless the alignment
/// is `unsafe`.
fn aligned(a: f32, start: f32, free: f32, unsafe_: bool) -> f32 {
    match free < 0.0 && !unsafe_ {
        true => start * free,
        false => a * free,
    }
}

/// How far an absolute child of a flex or grid container moves from its
/// static position's corner along `axis`, to sit where the container's
/// alignment would put it as its only item; `size` is its margin box, and
/// `area` the length of its grid area when that is its containing block.
fn static_shift(cx: &Cx, v: &View, b: u32, axis: usize, size: f32, area: Option<f32>) -> f32 {
    let p = cx.boxes.get(b).parent;
    let (ps, cs, po) = (cx.style(p), cx.style(b), v.get(p));
    let (factor, room) = match cx.kind(p) {
        Kind::Flex => {
            let cross = match cs.align_self {
                Align::Auto => ps.align_items,
                a => a,
            };
            let wrap_reverse = ps.flex_wrap == kw::flex_wrap::WRAP_REVERSE;
            let (main, rev) = (ps.justify_content, ps.main_reverse());
            let factor = match (ps.column(), axis) {
                (false, 0) => flex_edge(main, true, rev ^ ps.rtl, ps.rtl),
                (false, _) => flex_edge(cross, false, wrap_reverse, false),
                (true, 0) => flex_edge(cross, true, wrap_reverse ^ ps.rtl, ps.rtl),
                (true, _) => flex_edge(main, false, rev, false),
            };
            let room = [po.content_w(), po.content_h()][axis];
            (factor, room)
        }
        Kind::Grid => {
            let factor = if axis == 0 {
                edge(self_align(ps.justify_items, cs.justify_self), true, ps.rtl)
            } else {
                edge(self_align(ps.align_items, cs.align_self), false, false)
            };
            let padding_box = [
                po.w - po.border[1] - po.border[3],
                po.h - po.border[0] - po.border[2],
            ];
            (factor, area.unwrap_or(padding_box[axis]))
        }
        _ => return 0.0,
    };
    factor * (room - size)
}

/// Where alignment `a` puts a box in its room, from 0 (the left or top)
/// to 1, with the start side on the right or bottom when `flipped`.
fn edge(a: Align, horizontal: bool, flipped: bool) -> f32 {
    let end = match a {
        Align::Center | Align::SpaceAround | Align::SpaceEvenly => return 0.5,
        Align::Left if horizontal => return 0.0,
        Align::Right if horizontal => return 1.0,
        Align::End | Align::FlexEnd | Align::LastBaseline => 1.0,
        _ => 0.0,
    };
    if flipped { 1.0 - end } else { end }
}

/// Like [`edge`] in a flex container, where the flex values (`flex-start`,
/// `normal`, ...) follow the flex direction (`flex_flip`) but `start`,
/// `end` and the baselines only the text direction (`text_flip`).
fn flex_edge(a: Align, horizontal: bool, flex_flip: bool, text_flip: bool) -> f32 {
    match a {
        Align::Start | Align::Baseline | Align::Legacy => edge(Align::Start, horizontal, text_flip),
        Align::End | Align::LastBaseline => edge(Align::End, horizontal, text_flip),
        a => edge(a, horizontal, flex_flip),
    }
}

/// How far `position: sticky` moves box `b` down (or up) from `y`, where
/// it would be on the page, with the page scrolled to the top: a `top`
/// keeps it at least that far below the window's top, a `bottom` that
/// far above its bottom, never past the edges of its parent's content
/// box. A box inside a scrolling box sticks to that box, which PRISM does
/// not do yet, so it stays put.
fn sticky(cx: &Cx, v: &View, b: u32, y: f32) -> f32 {
    let s = cx.style(b);
    let d = cx.boxes.get(b);
    let scrolls = |a: u32| cx.style(a).scrolls.iter().any(|&on| on);
    let root = |a: u32| cx.boxes.get(a).parent == 0;
    let mut a = d.parent;
    while a != 0 {
        // The root's `overflow`, or the body's when the root's is
        // `visible`, is the window's: the window scrolls, not them.
        let p = cx.boxes.get(a).parent;
        let window = root(a) || (root(p) && !scrolls(p));
        if scrolls(a) && !window {
            return 0.0;
        }
        a = p;
    }
    let vh = cx.viewport[1];
    let o = v.get(b);
    let p = v.get(d.parent);
    let top = p.page[1] + p.content_y();
    let bottom = top + p.content_h();
    let (start, end) = (y - o.margin[0], y + o.h + o.margin[2]);
    match (inset(s.inset[0], vh), inset(s.inset[2], vh)) {
        (Some(t), _) if y < t => (t - y).min(bottom - end).max(0.0),
        (None, Some(bt)) if y + o.h > vh - bt => (vh - bt - y - o.h).max(top - start).min(0.0),
        _ => 0.0,
    }
}

/// How far `position: relative` moves a box.
fn offset(cx: &Cx, v: &View, b: u32) -> [f32; 2] {
    let s = cx.style(b);
    if s.position == Position::Sticky {
        return [0.0, 0.0];
    }
    let d = cx.boxes.get(b);
    let cb = v.get(d.parent);
    let (w, h) = (cb.content_w(), cb.avail_h);
    let h = if h.is_nan() { cb.content_h() } else { h };
    let x = match (inset(s.inset[3], w), inset(s.inset[1], w)) {
        (Some(l), Some(r)) if s.rtl => -r.max(-l),
        (Some(l), _) => l,
        (None, Some(r)) => -r,
        (None, None) => 0.0,
    };
    let y = match (inset(s.inset[0], h), inset(s.inset[2], h)) {
        (Some(t), _) => t,
        (None, Some(bt)) => -bt,
        (None, None) => 0.0,
    };
    [x, y]
}
