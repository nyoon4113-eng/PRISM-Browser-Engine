// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Block layout: boxes stacked top to bottom, with their margins
//! collapsing, and floats pushed to the sides.
//!
//! Floats are the one part of block layout that is not local: a float
//! shortens the lines of every block beside it, down the page, until it
//! ends. So the level-by-level passes lay blocks out as if there were no
//! floats, and the root of each formatting context that has floats then
//! walks its flow in order, placing the floats and laying out again only
//! the blocks that have floats inside or beside them.

use crate::inline;
use crate::layout::{
    Collapse, Cx, Extra, Fit, Out, View, contribution, definite_height, percent_base, relayout,
    set_width, used_height,
};
use crate::style::{Align, BoxStyle, LEFT, RIGHT, Size};
use crate::tree::{ABS, BFC, FLOAT, FLOATS, FLOATY, IFC, Kind};

/// The floats of one block formatting context, as margin boxes in the
/// coordinates of its root's content box.
#[derive(Debug, Default, Clone)]
pub struct Floats {
    list: Vec<Placed>,
}

#[derive(Debug, Clone, Copy)]
struct Placed {
    side: u8,
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
}

impl Floats {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The room left between `l` and `r` by the floats beside the band
    /// from `y0` to `y1`.
    pub fn band(&self, y0: f32, y1: f32, l: f32, r: f32) -> (f32, f32) {
        let (mut l, mut r) = (l, r);
        for f in &self.list {
            let beside = f.y0 < y1.max(y0 + 0.01) && f.y1 > y0;
            if !beside {
                continue;
            }
            if f.side == LEFT {
                l = l.max(f.x1);
            } else {
                r = r.min(f.x0);
            }
        }
        (l, r)
    }

    /// The first float bottom below `y`, where the room may grow.
    pub fn next_y(&self, y: f32) -> Option<f32> {
        self.list
            .iter()
            .map(|f| f.y1)
            .filter(|&b| b > y)
            .min_by(f32::total_cmp)
    }

    /// The bottom of the floats on `sides`.
    pub fn clear(&self, sides: u8) -> f32 {
        self.list
            .iter()
            .filter(|f| f.side & sides != 0)
            .map(|f| f.y1)
            .fold(f32::NEG_INFINITY, f32::max)
    }

    pub fn bottom(&self) -> f32 {
        self.clear(LEFT | RIGHT)
    }

    /// Whether any float reaches into the box from `l` to `r`, `y0` to `y1`.
    pub fn touches(&self, y0: f32, y1: f32, l: f32, r: f32) -> bool {
        self.list
            .iter()
            .any(|f| f.y0 < y1 && f.y1 > y0 && f.x0 < r && f.x1 > l)
    }

    /// Places a float of style `s` with a margin box `w` by `h` as high as
    /// it can go, at or below `y`, between `l` and `r`. Gives its margin
    /// box's top-left corner.
    pub fn place(&mut self, s: &BoxStyle, w: f32, h: f32, y: f32, l: f32, r: f32) -> (f32, f32) {
        // A float is never higher than an earlier one (CSS 2 9.5.1), nor
        // than the bottom of those it clears.
        let side = s.float;
        let y = y.max(self.clear(s.clear));
        let mut y = self.list.iter().map(|f| f.y0).fold(y, f32::max);
        loop {
            let (bl, br) = self.band(y, y + h, l, r);
            if br - bl >= w - 0.01 || (bl <= l && br >= r) {
                let x = if side == LEFT { bl } else { br - w };
                self.list.push(Placed {
                    side,
                    x0: x,
                    x1: x + w,
                    y0: y,
                    y1: y + h,
                });
                return (x, y);
            }
            match self.next_y(y) {
                Some(next) => y = next,
                None => {
                    let x = if side == LEFT { l } else { r - w };
                    self.list.push(Placed {
                        side,
                        x0: x,
                        x1: x + w,
                        y0: y,
                        y1: y + h,
                    });
                    return (x, y);
                }
            }
        }
    }
}

/// Step 1 for a block whose children are blocks: as wide as its widest
/// child can be.
pub fn intrinsic(cx: &Cx, v: &mut View, b: u32) -> (f32, f32) {
    let mut kids = Vec::new();
    cx.kids(b, false, &mut kids);
    let (mut min, mut max) = (0.0f32, 0.0f32);
    // Floats side by side add up.
    let mut floats = 0.0f32;
    for c in kids {
        let (cmin, cmax) = (contribution(cx, v, c, false), contribution(cx, v, c, true));
        min = min.max(cmin);
        if cx.has(c, FLOAT) {
            floats += cmax;
            max = max.max(floats);
        } else {
            floats = 0.0;
            max = max.max(cmax);
        }
    }
    (min, max)
}

/// Step 2: blocks fill the width; floats and tables shrink to fit it.
pub fn size_children(cx: &Cx, v: &mut View, b: u32) {
    let out = v.get(b);
    let cbw = out.content_w();
    // In columns, the children are as wide as a column.
    let cbw = columns(cx, b, cbw).map_or(cbw, |(_, w, _)| w);
    let cbh = percent_base(cx, v, b);
    let mut kids = Vec::new();
    cx.kids(b, false, &mut kids);
    for c in kids {
        // Vertical text is as wide as its lines stack (CSS Writing Modes 7.3).
        let fit = if cx.has(c, FLOAT) || matches!(cx.kind(c), Kind::Table | Kind::Ortho) {
            Fit::Shrink(cbw)
        } else {
            Fit::Fill
        };
        set_width(cx, v, c, cbw, cbh, fit);
        if fit != Fit::Fill && !cx.has(c, FLOAT) && !cbw.is_nan() {
            // A table in the flow shrinks to fit, but still takes the
            // room left over in its auto margins (`margin: 0 auto`).
            let s = cx.style(c);
            let o = v.set(c);
            let rest = (cbw - o.w - o.margin[1] - o.margin[3]).max(0.0);
            match (s.margin[3].is_none(), s.margin[1].is_none()) {
                (true, true) => {
                    o.margin[3] = rest / 2.0;
                    o.margin[1] = rest - rest / 2.0;
                }
                (true, false) => o.margin[3] += rest,
                (false, true) => o.margin[1] += rest,
                (false, false) => {}
            }
        }
    }
}

/// How a block with `column-count` or `column-width` splits its content
/// box `width` wide: how many columns, how wide each is, and the gap
/// between them (CSS Multi-column 3). `None` for one column.
pub(crate) fn columns(cx: &Cx, b: u32, width: f32) -> Option<(usize, f32, f32)> {
    let s = cx.style(b);
    let (count, col_w) = s.columns;
    if (count <= 1 && col_w.is_nan()) || cx.kind(b) != Kind::Block {
        return None;
    }
    let gap = s.column_gap.map_or(s.font_size, |g| g.of(width));
    let n = match (count, col_w.is_nan()) {
        (c, true) => c as f32,
        (0, false) => ((width + gap) / (col_w + gap)).floor().max(1.0),
        (c, false) => ((width + gap) / (col_w + gap)).floor().clamp(1.0, c as f32),
    };
    let w = ((width - (n - 1.0) * gap) / n).max(0.0);
    (n > 1.0).then_some((n as usize, w, gap))
}

/// Moves `b`'s stacked children into `n` columns `step` apart, breaking
/// only between children, so the tallest column is as short as it can
/// be. Gives the content height: the tallest column.
fn balance(cx: &Cx, v: &mut View, b: u32, n: usize, step: f32) -> f32 {
    let top0 = v.get(b).content_y();
    let kids: Vec<u32> = cx
        .boxes
        .children(b)
        .filter(|&c| !cx.has(c, ABS | FLOAT) && !matches!(cx.kind(c), Kind::Text | Kind::Marker))
        .collect();
    let spans: Vec<(f32, f32)> = kids
        .iter()
        .map(|&c| {
            let o = v.get(c);
            (o.y - top0, o.y - top0 + o.h)
        })
        .collect();
    if spans.is_empty() {
        return 0.0;
    }
    let starts = column_starts(&spans, n);
    let mut tallest = 0.0f32;
    for (col, &s) in starts.iter().enumerate() {
        let end = starts.get(col + 1).copied().unwrap_or(spans.len());
        let lift = spans[s].0 - spans[0].0;
        for &k in &kids[s..end] {
            let o = v.set(k);
            o.x += col as f32 * step;
            o.y -= lift;
        }
        tallest = tallest.max(spans[end - 1].1 - spans[s].0);
    }
    spans[0].0.max(0.0) + tallest
}

/// Where each of at most `n` columns starts among `spans` (tops and
/// bottoms, in order), so that the tallest column is as short as it can
/// be when breaking only between spans.
pub(crate) fn column_starts(spans: &[(f32, f32)], n: usize) -> Vec<usize> {
    // How many columns the spans take with columns at most `h` tall.
    let starts = |h: f32| {
        let mut starts = vec![0];
        for i in 1..spans.len() {
            let s = *starts.last().expect("one at least");
            if spans[i].1 - spans[s].0 > h + 0.01 {
                starts.push(i);
            }
        }
        starts
    };
    let mut tries: Vec<f32> = (0..spans.len())
        .flat_map(|s| spans[s..].iter().map(move |e| e.1 - spans[s].0))
        .filter(|h| *h >= 0.0)
        .collect();
    tries.sort_by(f32::total_cmp);
    let h = tries
        .iter()
        .copied()
        .find(|&h| starts(h).len() <= n)
        .unwrap_or(spans[spans.len() - 1].1 - spans[0].0);
    starts(h)
}

/// Step 3: stacks the children and works out the height. The root of a
/// formatting context with floats lays its flow out again with them.
pub fn finish(cx: &Cx, v: &mut View, b: u32, floats: Option<(&mut Floats, f32, f32)>) {
    let content = match floats {
        Some(fl) => stack(cx, v, b, Some(fl)),
        None if cx.has(b, FLOATS) => {
            let out = v.get(b);
            let (x, y) = (-out.content_x(), -out.content_y());
            let mut fl = Floats::default();
            stack(cx, v, b, Some((&mut fl, x, y)))
        }
        None => stack(cx, v, b, None),
    };
    // A box of lines put its lines in columns already.
    let content = match columns(cx, b, v.get(b).content_w()) {
        Some((n, w, gap)) if !cx.has(b, IFC) => {
            let content = balance(cx, v, b, n, w + gap);
            let h = crate::layout::used_height(cx, v, b, content);
            v.set(b).h = h;
            content
        }
        _ => content,
    };
    v.set(b).natural_h = content;
    let out = v.get(b);
    let dy = content_shift(cx, b, out.h - out.bp()[1], content);
    if dy != 0.0 && !cx.has(b, IFC) {
        shift_kids(cx, v, b, dy);
    }
}

/// How far `align-content` moves `b`'s content down, when the content box
/// (`room` high) is taller than what is inside (`content` high).
/// Content that does not fit stays at the start unless the alignment is
/// `unsafe`.
pub(crate) fn content_shift(cx: &Cx, b: u32, room: f32, content: f32) -> f32 {
    let s = cx.style(b);
    let free = room - content;
    let dy = match s.align_content {
        Align::Center | Align::SpaceAround | Align::SpaceEvenly => free / 2.0,
        Align::End | Align::FlexEnd | Align::LastBaseline => free,
        Align::Normal if cx.has(b, crate::tree::MIDDLE) => free / 2.0,
        _ => 0.0,
    };
    match dy.is_nan() || (dy < 0.0 && s.unsafe_align & crate::style::UNSAFE_CONTENT == 0) {
        true => 0.0,
        false => dy,
    }
}

/// Moves `b`'s children and baselines down by `dy`.
pub(crate) fn shift_kids(cx: &Cx, v: &mut View, b: u32, dy: f32) {
    for c in cx.boxes.children(b) {
        let o = v.set(c);
        if cx.has(c, ABS) {
            o.static_pos[1] += dy;
        } else {
            o.y += dy;
        }
    }
    let o = v.set(b);
    o.baseline += dy;
    o.last_baseline += dy;
}

/// Lays out `b`'s children in order and sets its height. With floats,
/// `bx` and `by` say where `b`'s border box is in the formatting context.
/// Returns the height of the content.
fn stack(cx: &Cx, v: &mut View, b: u32, mut floats: Option<(&mut Floats, f32, f32)>) -> f32 {
    if cx.has(b, IFC) {
        return inline::finish(cx, v, b, floats);
    }
    let s = cx.style(b);
    let out = v.get(b);
    let (cx0, cy0) = (out.content_x(), out.content_y());
    let cw = out.content_w();
    let bfc = cx.has(b, BFC) || b == 0;
    let own_mt = Collapse::of(out.margin[0]);
    let own_mb = Collapse::of(out.margin[2]);
    let auto_height = out.fixed_h.is_nan() && definite_height(cx, v, b).is_none();
    let top_collapses = !bfc && out.padding[0] == 0.0 && out.border[0] == 0.0;
    let bottom_collapses = !bfc && out.padding[2] == 0.0 && out.border[2] == 0.0 && auto_height;
    let mut mt = own_mt;
    let mut cursor = 0.0f32;
    let mut pending = Collapse::default();
    let mut first = true;
    let (mut baseline, mut last_baseline) = (f32::NAN, f32::NAN);
    let mut float_bottom = 0.0f32;
    let kids: Vec<u32> = cx.boxes.children(b).collect();
    for c in kids {
        let d = cx.boxes.get(c);
        if matches!(d.kind, Kind::Marker | Kind::Text | Kind::Break) {
            continue;
        }
        let here = if first && top_collapses {
            0.0
        } else {
            cursor + pending.value()
        };
        if d.has(ABS) {
            let o = v.set(c);
            o.static_pos = [cx0, cy0 + here];
            o.lp = b;
            continue;
        }
        if d.has(FLOAT) {
            let co = v.get(c).clone();
            let (x, y) = match floats.as_mut() {
                Some((fl, bx, by)) => {
                    let l = *bx + cx0;
                    let (fx, fy) = fl.place(
                        &d.style,
                        co.outer_w(),
                        co.outer_h(),
                        *by + cy0 + here,
                        l,
                        l + cw,
                    );
                    (fx - *bx + co.margin[3], fy - *by + co.margin[0])
                }
                None if d.style.float == LEFT => (cx0 + co.margin[3], cy0 + here + co.margin[0]),
                None => (cx0 + cw - co.w - co.margin[1], cy0 + here + co.margin[0]),
            };
            float_bottom = float_bottom.max(y - cy0 + co.h + co.margin[2]);
            let o = v.set(c);
            o.x = x;
            o.y = y;
            o.lp = b;
            continue;
        }
        let co = v.get(c).clone();
        if co.through && d.style.clear == 0 {
            // The empty box sits where its top border would be if it had
            // a bottom border: below the margins above it and its own top
            // one. Margins that join the parent's leave it at the top.
            let off = if first && top_collapses {
                0.0
            } else {
                cursor + pending.join(co.mt).value()
            };
            pending = pending.join(co.mb);
            let (x, y) = (cx0 + co.margin[3], cy0 + off);
            let o = v.set(c);
            o.x = x;
            o.y = y;
            o.lp = b;
            // An empty box can still hold floats.
            if let Some((fl, bx, by)) = floats.as_mut()
                && cx.has(c, FLOATY)
            {
                let (bx, by) = (*bx + x, *by + y);
                stack(cx, v, c, Some((fl, bx, by)));
            }
            continue;
        }
        let m = pending.join(co.mt);
        let mut y = if first && top_collapses {
            mt = mt.join(m);
            0.0
        } else {
            cursor + m.value()
        };
        let mut x = cx0 + co.margin[3];
        if let Some((fl, bx, by)) = floats.as_mut() {
            let (bx, by) = (*bx, *by);
            if d.style.clear != 0 {
                let clear = fl.clear(d.style.clear) - by - cy0;
                if y < clear {
                    y = clear;
                }
            }
            let top = by + cy0 + y;
            let (l, r) = (bx + cx0, bx + cx0 + cw);
            if d.has(BFC) && !fl.is_empty() {
                // A box that starts a formatting context stays clear of
                // floats: beside them if it fits, else below.
                let fill = cx.style(c).width == Size::Auto && d.kind != Kind::Table;
                let mut top = top;
                loop {
                    let (bl, br) = fl.band(top, top + v.get(c).h, l, r);
                    let room = br - bl;
                    let co = v.get(c);
                    if fill && (bl > l || br < r) {
                        let w = (room - co.margin[1] - co.margin[3]).max(0.0);
                        relayout(cx, v, c, w, v.get(c).fixed_h);
                    }
                    let co = v.get(c);
                    if needs(cx, co, c) <= room + 0.01 || fl.next_y(top).is_none() {
                        x = bl - bx + co.margin[3];
                        if bl > l || br < r {
                            x = beside_floats(cx, v, c, [bl - bx, br - bx], [cx0, cx0 + cw]);
                        }
                        break;
                    }
                    top = fl.next_y(top).unwrap_or(top);
                }
                y = top - by - cy0;
            } else if cx.has(c, FLOATY) || fl.touches(top, top + co.h, l, r) {
                let o = v.set(c);
                o.x = x;
                o.y = cy0 + y;
                stack(cx, v, c, Some((fl, bx + x, by + cy0 + y)));
            }
        }
        let co = v.get(c).clone();
        if baseline.is_nan() && !co.baseline.is_nan() {
            baseline = cy0 + y + co.baseline;
        }
        if !co.last_baseline.is_nan() {
            last_baseline = cy0 + y + co.last_baseline;
        }
        let o = v.set(c);
        o.x = x;
        o.y = cy0 + y;
        o.lp = b;
        cursor = y + co.h;
        pending = co.mb;
        first = false;
    }
    let out = v.get(b);
    let mut through = false;
    let mut mb = own_mb;
    let empty_box = out.padding[0] + out.padding[2] + out.border[0] + out.border[2] == 0.0;
    let min_zero =
        matches!(s.min_height, Size::Auto) || s.min_height == Size::Lp(crate::style::Lp::ZERO);
    // A box with no height and nothing in it lets margins collapse through.
    let no_height = auto_height || definite_height(cx, v, b) == Some(0.0);
    let mut content = if first && !bfc && empty_box && no_height && min_zero {
        // `mt` keeps the margins down to (not past) the box's own bottom
        // one, which says where its border box sits; `mb` holds them all.
        through = true;
        mt = mt.join(pending);
        mb = mt.join(own_mb);
        0.0
    } else if first && top_collapses {
        mt = mt.join(pending);
        0.0
    } else if bottom_collapses {
        mb = pending.join(own_mb);
        cursor
    } else {
        cursor + pending.value()
    };
    if bfc {
        content = content.max(float_bottom);
        if let Some((fl, _, by)) = floats.as_ref()
            && cx.has(b, FLOATS)
        {
            content = content.max(fl.bottom() - by - cy0);
        }
    }
    if s.line_clamp > 0
        && let Some(bottom) = cut_lines(cx, v, b, &mut Some(s.line_clamp))
    {
        content = bottom - cy0;
    }
    let h = used_height(cx, v, b, content);
    let o = v.set(b);
    o.h = h;
    o.mt = mt;
    o.mb = mb;
    o.through = through && h == 0.0;
    o.baseline = baseline;
    o.last_baseline = last_baseline;
    content
}

/// `-webkit-line-clamp` through nested blocks: `left` more lines of `b`'s
/// formatting context show, and the boxes around the last one end with
/// it. Gives where `b`'s content ends then, if that line is inside `b`.
/// What comes after moves up but is not shown, and Chrome gives each block
/// of it one line at most: `left` is `None` there.
fn cut_lines(cx: &Cx, v: &mut View, b: u32, left: &mut Option<u32>) -> Option<f32> {
    if cx.has(b, IFC) {
        let Some(Extra::Lines(_, Some(lines))) = v.get(b).extra.as_deref() else {
            return None;
        };
        let shown = lines.lines.iter().filter(|l| l.h > 0.0);
        let n = left.unwrap_or(1);
        if let Some(last) = shown.clone().nth(n as usize - 1) {
            *left = None;
            return Some(last.y + last.h);
        }
        *left = left.map(|n| n - shown.count() as u32);
        return None;
    }
    let mut end = None;
    let mut lift = 0.0;
    for c in cx.boxes.children(b) {
        if cx.has(c, ABS) {
            v.set(c).static_pos[1] -= lift;
            continue;
        }
        v.set(c).y -= lift;
        if cx.kind(c) != Kind::Block || cx.has(c, BFC) {
            continue;
        }
        let before = *left;
        if let Some(bottom) = cut_lines(cx, v, c, left) {
            let h = used_height(cx, v, c, bottom - v.get(c).content_y());
            let o = v.set(c);
            lift += o.h - h;
            o.h = h;
            if before.is_some() {
                end = Some(o.y + h);
            }
        }
    }
    end
}

/// Places box `c` in the `room` that floats leave it on a line whose
/// content box spans `line`, returning its x. Auto margins share that room, not the whole line;
/// an auto margin then reaches to the container's edge, past the float
/// (as Chrome does; CSS 2 10.3.3 and csswg-drafts issue 9174).
fn beside_floats(cx: &Cx, v: &mut View, c: u32, room: [f32; 2], line: [f32; 2]) -> f32 {
    let ([l, r], [cl, cr]) = (room, line);
    let st = cx.style(c);
    let (auto_l, auto_r) = (st.margin[3].is_none(), st.margin[1].is_none());
    let o = v.get(c);
    let (ml, mr) = (o.margin[3], o.margin[1]);
    if !auto_l && !auto_r {
        return l + ml;
    }
    let spec = |auto: bool, m: f32| if auto { 0.0 } else { m };
    let free = (r - l - o.w - spec(auto_l, ml) - spec(auto_r, mr)).max(0.0);
    let x = match (auto_l, auto_r) {
        (true, true) => l + free / 2.0,
        (true, false) => l + free,
        _ => l + ml,
    };
    let o = v.set(c);
    if auto_l {
        o.margin[3] = x - cl;
    }
    if auto_r {
        o.margin[1] = cr - x - o.w;
    }
    x
}

/// How wide box `c` needs its line to be: auto margins can shrink to 0.
fn needs(cx: &Cx, o: &Out, c: u32) -> f32 {
    let st = cx.style(c);
    let m = |i: usize| {
        if st.margin[i].is_none() {
            0.0
        } else {
            o.margin[i]
        }
    };
    o.w + m(1) + m(3)
}
