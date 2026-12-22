// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Flexbox: items laid along a main axis, grown or shrunk to fill it, in
//! one or more lines.
//!
//! For a row, step 2 sizes the items along the main axis (their widths)
//! and breaks them into lines; step 3 works out the line heights,
//! stretches items and places everything. For a column the main axis is
//! the height, which is only known in step 3, so both happen there.

use crate::layout::{
    Collapse, Cx, Extra, Fit, Out, View, clamp_height, definite_height, relayout, set_width,
    used_height,
};
use crate::style::{Align, BoxStyle, Lp, Size};
use crate::tree::{ABS, Kind};
use prism_css::kw;
use std::ops::Range;
use std::sync::Arc;

/// A flex container's items in order, and its lines.
#[derive(Debug, Clone, Default)]
pub struct FlexData {
    pub items: Vec<u32>,
    pub lines: Vec<Range<u32>>,
}

/// The items of `b`, sorted by `order`.
fn items(cx: &Cx, b: u32) -> Vec<u32> {
    let mut kids = Vec::new();
    cx.kids(b, false, &mut kids);
    kids.sort_by_key(|&c| cx.style(c).order);
    kids
}

fn gap(g: Option<Lp>, base: f32) -> f32 {
    g.map_or(0.0, |g| if base.is_nan() { g.px } else { g.of(base) })
}

fn wraps(s: &BoxStyle) -> bool {
    s.flex_wrap != kw::flex_wrap::NOWRAP
}

/// Step 1: a row is as wide as its items side by side; a column as its
/// widest item.
pub fn intrinsic(cx: &Cx, v: &mut View, b: u32) -> (f32, f32) {
    let s = cx.style(b);
    let kids = items(cx, b);
    let g = gap(s.column_gap, f32::NAN) * kids.len().saturating_sub(1) as f32;
    let (mut min, mut max, mut sum_min, mut sum_max) = (0.0f32, 0.0f32, 0.0, 0.0);
    for &c in &kids {
        let (cmin, cmax) = (
            crate::layout::contribution(cx, v, c, false),
            crate::layout::contribution(cx, v, c, true),
        );
        min = min.max(cmin);
        max = max.max(cmax);
        sum_min += cmin;
        sum_max += cmax;
    }
    if s.column() {
        (min, max)
    } else if wraps(s) {
        (min, sum_max + g)
    } else {
        (sum_min + g, sum_max + g)
    }
}

/// How an item lines up across the main axis.
fn cross_align(container: &BoxStyle, item: &BoxStyle) -> Align {
    let a = match item.align_self {
        Align::Auto | Align::Normal if item.align_self == Align::Auto => container.align_items,
        a => a,
    };
    match a {
        Align::Normal | Align::Auto => Align::Stretch,
        Align::FlexStart | Align::Legacy | Align::Left => Align::Start,
        Align::FlexEnd | Align::Right => Align::End,
        a => a,
    }
}

/// Whether the item's cross alignment is one that follows the flex
/// direction (`flex-start`, `stretch`, ...) rather than the text's.
fn flex_relative(container: &BoxStyle, item: &BoxStyle) -> bool {
    let a = match item.align_self {
        Align::Auto => container.align_items,
        a => a,
    };
    !matches!(
        a,
        Align::Start | Align::End | Align::Baseline | Align::LastBaseline | Align::Legacy
    )
}

/// One item while its main size is worked out. Sizes are of the content
/// box; `extra` is its margins, border and padding along the main axis.
#[derive(Debug, Clone)]
struct Item {
    c: u32,
    base: f32,
    hyp: f32,
    min: f32,
    max: f32,
    extra: f32,
    grow: f32,
    shrink: f32,
    target: f32,
    frozen: bool,
}

impl Item {
    fn outer_hyp(&self) -> f32 {
        self.hyp + self.extra
    }
}

/// Works out an item's flex base size and limits. `main` is the
/// container's inner main size (NaN if not known yet).
fn item(cx: &Cx, v: &View, c: u32, column: bool, main: f32) -> Item {
    let s = cx.style(c);
    let o = v.get(c);
    let axis = usize::from(column);
    let bp = o.bp()[axis];
    let margins = if column {
        o.margin[0] + o.margin[2]
    } else {
        o.margin[1] + o.margin[3]
    };
    // A column item's content height, not counting a `height` it sets.
    let natural = match o.natural_h.is_nan() || s.height == Size::Auto {
        true => o.h - bp,
        false => o.natural_h,
    };
    // An `aspect-ratio` carries the item's width over to its content height.
    let natural = match crate::layout::box_ratio(cx, c) {
        Some((r, [ox, oy])) if column => (o.content_w() + ox) / r - oy,
        _ => natural,
    };
    // A replaced item with a percentage height had its width worked out
    // with the container's height, which its aspect ratio carries over (a
    // `height: 100%` icon), so that is its content size along a row. Other
    // replaced items keep their natural width, before `max-width`.
    let replaced =
        !column && cx.kind(c) == Kind::Replaced && matches!(s.height, Size::Lp(lp) if lp.has_pct());
    let content = match (column, replaced) {
        (true, _) => natural.max(0.0),
        (false, true) => o.content_w(),
        (false, false) => o.max,
    };
    let content_min = match (column, replaced) {
        (false, false) => o.min,
        _ => content,
    };
    let border_box = |x: f32| if s.border_box { (x - bp).max(0.0) } else { x };
    let (size, min_size, max_size) = if column {
        (s.height, s.min_height, s.max_height)
    } else {
        (s.width, s.min_width, s.max_width)
    };
    // The room left in the container once the margins, borders and
    // padding are taken off (NaN if not known).
    let room = main - margins - bp;
    let room = if room.is_nan() { room } else { room.max(0.0) };
    let resolve = |size: Size| match size {
        Size::MinContent if !column => Some(content_min),
        Size::MinContent | Size::MaxContent => Some(content),
        Size::FitContent if column || room.is_nan() => Some(content),
        Size::FitContent => Some(content.min(content_min.max(room))),
        Size::Stretch => (!room.is_nan()).then_some(room),
        size => size.definite(main).map(border_box),
    };
    let specified = resolve(size);
    let base = match s.flex_basis {
        Size::Auto => specified,
        Size::Content => None,
        basis => resolve(basis),
    }
    .unwrap_or(content);
    let max = resolve(max_size).unwrap_or(f32::INFINITY);
    let min = match min_size {
        Size::Auto if s.scrolls[column as usize] => 0.0,
        Size::Auto => {
            let auto = specified.map_or(content_min, |w| w.min(content_min));
            auto.min(max)
        }
        m => resolve(m).unwrap_or(0.0),
    };
    let hyp = base.min(max).max(min);
    Item {
        c,
        base,
        hyp,
        min,
        max,
        extra: bp + margins,
        grow: s.flex_grow,
        shrink: s.flex_shrink,
        target: hyp,
        frozen: false,
    }
}

/// Grows or shrinks one line's items to fill `avail` (CSS Flexbox 9.7).
fn resolve(items: &mut [Item], avail: f32, gaps: f32) {
    let used: f32 = items.iter().map(Item::outer_hyp).sum::<f32>() + gaps;
    let grow = used < avail;
    for it in items.iter_mut() {
        let factor = if grow { it.grow } else { it.shrink };
        if factor == 0.0 || (grow && it.base > it.hyp) || (!grow && it.base < it.hyp) {
            it.target = it.hyp;
            it.frozen = true;
        } else {
            it.target = it.base;
            it.frozen = false;
        }
    }
    let free = |items: &[Item]| {
        avail
            - gaps
            - items
                .iter()
                .map(|it| it.extra + if it.frozen { it.target } else { it.base })
                .sum::<f32>()
    };
    let initial = free(items);
    while items.iter().any(|it| !it.frozen) {
        let mut left = free(items);
        let factors: f32 = items
            .iter()
            .filter(|it| !it.frozen)
            .map(|it| if grow { it.grow } else { it.shrink })
            .sum();
        if factors < 1.0 {
            let scaled = initial * factors;
            if scaled.abs() < left.abs() {
                left = scaled;
            }
        }
        if grow {
            for it in items.iter_mut().filter(|it| !it.frozen) {
                it.target = it.base
                    + if factors > 0.0 {
                        left * it.grow / factors
                    } else {
                        0.0
                    };
            }
        } else {
            let scaled: f32 = items
                .iter()
                .filter(|it| !it.frozen)
                .map(|it| it.shrink * it.base)
                .sum();
            for it in items.iter_mut().filter(|it| !it.frozen) {
                let share = if scaled > 0.0 {
                    it.shrink * it.base / scaled
                } else {
                    0.0
                };
                it.target = it.base + left * share;
            }
        }
        // Clamp, and freeze the items that went past their limits.
        let mut total = 0.0;
        let mut fixed = Vec::with_capacity(items.len());
        for it in items.iter_mut() {
            if it.frozen {
                fixed.push(0i8);
                continue;
            }
            let clamped = it.target.min(it.max).max(it.min).max(0.0);
            total += clamped - it.target;
            fixed.push(if clamped > it.target {
                1
            } else if clamped < it.target {
                -1
            } else {
                0
            });
            it.target = clamped;
        }
        for (it, f) in items.iter_mut().zip(fixed) {
            if it.frozen {
                continue;
            }
            if total.abs() < 0.001 || (total > 0.0 && f > 0) || (total < 0.0 && f < 0) {
                it.frozen = true;
            }
        }
    }
}

/// Breaks items into lines that fit `avail` (all one line without
/// wrapping).
fn break_lines(items: &[Item], avail: f32, gap: f32, wrap: bool) -> Vec<Range<u32>> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut used = 0.0;
    for (i, it) in items.iter().enumerate() {
        let add = it.outer_hyp() + if i > start { gap } else { 0.0 };
        if wrap && i > start && used + add > avail + 0.01 {
            lines.push(start as u32..i as u32);
            start = i;
            used = it.outer_hyp();
        } else {
            used += add;
        }
    }
    if start < items.len() || lines.is_empty() {
        lines.push(start as u32..items.len() as u32);
    }
    lines
}

/// Step 2: for a row, sizes the items along it; for a column, sets their
/// widths.
pub fn size_children(cx: &Cx, v: &mut View, b: u32) {
    let s = cx.style(b);
    let out = v.get(b);
    let cbw = out.content_w();
    let cbh = definite_height(cx, v, b).unwrap_or(f32::NAN);
    let kids = items(cx, b);
    let column = s.column();
    for &c in &kids {
        let st = cx.style(c);
        let stretch = column
            && cross_align(s, st) == Align::Stretch
            && st.width == Size::Auto
            && st.margin[1].is_some()
            && st.margin[3].is_some()
            && !wraps(s);
        let fit = if stretch { Fit::Fill } else { Fit::Shrink(cbw) };
        set_width(cx, v, c, cbw, cbh, fit);
        // Flex items keep the margins they set: the flow's rule that the
        // end margin takes what is left does not apply, and auto ones are
        // worked out later.
        let (margin, _, _) = crate::layout::sides(cx, c, cbw);
        let o = v.set(c);
        for (i, m) in margin.into_iter().enumerate() {
            o.margin[i] = if st.margin[i].is_none() { 0.0 } else { m };
        }
        if column {
            // Percentage heights look at the container's height.
            o.avail_h = cbh;
        }
    }
    let mut data = FlexData {
        items: kids.clone(),
        lines: std::iter::once(0..kids.len() as u32).collect(),
    };
    if !column {
        let g = gap(s.column_gap, cbw);
        let mut list: Vec<Item> = kids.iter().map(|&c| item(cx, v, c, false, cbw)).collect();
        data.lines = break_lines(&list, cbw, g, wraps(s));
        for line in &data.lines {
            let part = &mut list[line.start as usize..line.end as usize];
            let gaps = g * (part.len().saturating_sub(1)) as f32;
            resolve(part, cbw, gaps);
        }
        let single = data.lines.len() == 1;
        for it in &list {
            let st = cx.style(it.c);
            let bp = v.get(it.c).bp();
            let o = v.set(it.c);
            o.w = it.target + bp[0];
            // Percentage and stretch heights look at the container's height.
            o.avail_h = cbh;
            // An item stretched across a single line of known height has
            // a definite height.
            if single
                && !cbh.is_nan()
                && cross_align(s, st) == Align::Stretch
                && st.height == Size::Auto
                && st.margin[0].is_some()
                && st.margin[2].is_some()
            {
                let h = (cbh - o.margin[0] - o.margin[2]).max(0.0);
                o.fixed_h = h;
            } else {
                o.fixed_h = f32::NAN;
            }
        }
    }
    v.set(b).extra = Some(Arc::new(Extra::Flex(data)));
}

fn data(v: &View, b: u32) -> FlexData {
    match v.get(b).extra.as_deref() {
        Some(Extra::Flex(d)) => d.clone(),
        _ => FlexData::default(),
    }
}

/// Where items start along an axis and the space between them, given the
/// free space, how many there are and the alignment.
fn distribute(align: Align, free: f32, n: usize) -> (f32, f32) {
    let n = n as f32;
    match align {
        Align::End | Align::FlexEnd | Align::Right => (free, 0.0),
        Align::Center => (free / 2.0, 0.0),
        Align::SpaceBetween if n > 1.0 && free > 0.0 => (0.0, free / (n - 1.0)),
        Align::SpaceAround if free > 0.0 => (free / n / 2.0, free / n),
        Align::SpaceAround => (free / 2.0, 0.0),
        Align::SpaceEvenly if free > 0.0 => (free / (n + 1.0), free / (n + 1.0)),
        Align::SpaceEvenly => (free / 2.0, 0.0),
        _ => (0.0, 0.0),
    }
}

/// An item's first baseline, from its top border edge: its bottom edge
/// when it has none (CSS Align 3, section 9.1).
fn baseline_of(o: &Out) -> f32 {
    if o.baseline.is_nan() { o.h } else { o.baseline }
}

/// Step 3: works out line sizes, stretches items and places them.
pub fn finish(cx: &Cx, v: &mut View, b: u32) {
    let s = cx.style(b);
    let out = v.get(b).clone();
    let (x0, y0) = (out.content_x(), out.content_y());
    let cbw = out.content_w();
    let mut cbh = definite_height(cx, v, b).unwrap_or(f32::NAN);
    let column = s.column();
    let mut d = data(v, b);
    let (main_gap, cross_gap) = if column {
        (gap(s.row_gap, cbh), gap(s.column_gap, cbw))
    } else {
        (gap(s.column_gap, cbw), gap(s.row_gap, cbh))
    };
    // A column's main sizes.
    if column {
        let mut list: Vec<Item> = d.items.iter().map(|&c| item(cx, v, c, true, cbh)).collect();
        // With no height, lines break at the largest height allowed.
        let limit = if cbh.is_nan() {
            clamp_height(cx, v, b, f32::INFINITY, f32::NAN)
        } else {
            cbh
        };
        d.lines = break_lines(&list, limit, main_gap, wraps(s) && limit.is_finite());
        let main = if cbh.is_nan() {
            let longest = d
                .lines
                .iter()
                .map(|l| {
                    let part = &list[l.start as usize..l.end as usize];
                    part.iter().map(Item::outer_hyp).sum::<f32>()
                        + main_gap * part.len().saturating_sub(1) as f32
                })
                .fold(0.0, f32::max);
            clamp_height(cx, v, b, longest, longest)
        } else {
            cbh
        };
        for line in &d.lines {
            let part = &mut list[line.start as usize..line.end as usize];
            let gaps = main_gap * part.len().saturating_sub(1) as f32;
            resolve(part, main, gaps);
        }
        for it in &list {
            let o = v.get(it.c);
            let h = it.target + o.bp()[1];
            if (o.h - h).abs() > 0.001 {
                relayout(cx, v, it.c, o.w, h);
            } else {
                v.set(it.c).fixed_h = h;
            }
        }
        if cbh.is_nan() {
            cbh = main;
        }
    }
    // Cross sizes of lines.
    let mut line_cross = Vec::with_capacity(d.lines.len());
    let mut line_base = Vec::with_capacity(d.lines.len());
    // How far below the shared last baseline each line reaches.
    let mut line_last = Vec::with_capacity(d.lines.len());
    for line in &d.lines {
        let (mut size, mut above, mut below) = (0.0f32, 0.0f32, 0.0f32);
        let (mut last_above, mut last_below) = (0.0f32, 0.0f32);
        for &c in &d.items[line.start as usize..line.end as usize] {
            let o = v.get(c);
            let st = cx.style(c);
            let align = cross_align(s, st);
            if !column && align == Align::Baseline {
                let a = o.margin[0] + baseline_of(o);
                above = above.max(a);
                below = below.max(o.outer_h() - a);
            } else if !column && align == Align::LastBaseline && !o.last_baseline.is_nan() {
                let a = o.margin[0] + o.last_baseline;
                last_above = last_above.max(a);
                last_below = last_below.max(o.outer_h() - a);
            } else if column {
                size = size.max(o.outer_w());
            } else {
                size = size.max(o.outer_h());
            }
        }
        line_cross.push(size.max(above + below).max(last_above + last_below));
        line_last.push(last_below);
        line_base.push(above);
    }
    let cross_avail = if column { cbw } else { cbh };
    let single = d.lines.len() == 1 && !wraps(s);
    if single && !cross_avail.is_nan() {
        line_cross[0] = cross_avail;
    } else if single && !column {
        // A single line keeps within the container's own height limits
        // (CSS Flexbox 9.4, step 8).
        line_cross[0] = clamp_height(cx, v, b, line_cross[0], line_cross[0]);
    }
    let total_cross: f32 =
        line_cross.iter().sum::<f32>() + cross_gap * d.lines.len().saturating_sub(1) as f32;
    let mut cross_start = 0.0;
    let mut cross_between = 0.0;
    if !cross_avail.is_nan() && !single {
        let free = cross_avail - total_cross;
        let ac = match s.align_content {
            Align::Normal | Align::Stretch if free > 0.0 => {
                let add = free / d.lines.len() as f32;
                for l in &mut line_cross {
                    *l += add;
                }
                Align::FlexStart
            }
            a => a,
        };
        // `start` and `end` keep their sides when `wrap-reverse` turns the
        // lines over; only the flex values turn with them.
        let ac = match (ac, s.flex_wrap == kw::flex_wrap::WRAP_REVERSE) {
            (Align::Start, true) => Align::End,
            (Align::End, true) => Align::Start,
            (a, _) => a,
        };
        (cross_start, cross_between) = distribute(ac, free, d.lines.len());
    }
    let wrap_reverse = s.flex_wrap == kw::flex_wrap::WRAP_REVERSE;
    let main_size = if column { cbh } else { cbw };
    let reverse = s.main_reverse();
    // Right-to-left text starts a row at the right and a column's cross
    // axis at the right too.
    let flip_main = if column { reverse } else { reverse ^ s.rtl };
    let flip_cross = wrap_reverse ^ (column && s.rtl);
    let mut cross_pos = cross_start;
    // The container's baselines: those its first (last) line's items share
    // by baseline alignment, else the start-most (end-most) item's. The
    // first line is the one that ends up first on the page.
    let (mut baseline, mut last_baseline) = (f32::NAN, f32::NAN);
    let (mut shared_first, mut shared_last) = (f32::NAN, f32::NAN);
    let n_lines = d.lines.len();
    let (first_line, last_line) = match flip_cross {
        true => (n_lines.saturating_sub(1), 0),
        false => (0, n_lines.saturating_sub(1)),
    };
    let order: Vec<usize> = (0..d.lines.len()).collect();
    for &li in &order {
        let line = d.lines[li].clone();
        let lc = line_cross[li];
        let line_items: Vec<u32> = d.items[line.start as usize..line.end as usize].to_vec();
        // Stretch.
        for &c in &line_items {
            let st = cx.style(c);
            let auto_margins = if column {
                st.margin[1].is_none() || st.margin[3].is_none()
            } else {
                st.margin[0].is_none() || st.margin[2].is_none()
            };
            let size = if column { st.width } else { st.height };
            // A `stretch` height the container could not give before now
            // fills the line instead.
            let stretches = [st.height, st.min_height, st.max_height].contains(&Size::Stretch);
            if !column && cbh.is_nan() && stretches {
                v.set(c).avail_h = lc;
                let o = v.get(c).clone();
                let content = (o.h - o.bp()[1]).max(0.0);
                relayout(cx, v, c, o.w, used_height(cx, v, c, content));
                continue;
            }
            if cross_align(s, st) != Align::Stretch || size != Size::Auto || auto_margins {
                continue;
            }
            let o = v.get(c).clone();
            if column {
                let w = (lc - o.margin[1] - o.margin[3]).max(0.0);
                let w =
                    crate::layout::clamp_width(cx, v, c, w - o.bp()[0], cbw, o.bp()[0]) + o.bp()[0];
                if (w - o.w).abs() > 0.001 {
                    relayout(cx, v, c, w, o.fixed_h);
                }
            } else {
                let h = (lc - o.margin[0] - o.margin[2]).max(0.0);
                let content = (o.h - o.bp()[1]).max(0.0);
                let h = clamp_height(cx, v, c, (h - o.bp()[1]).max(0.0), content) + o.bp()[1];
                if (h - o.h).abs() > 0.001 || o.fixed_h.is_nan() {
                    relayout(cx, v, c, o.w, h);
                }
            }
        }
        // Main axis.
        let outer = |v: &View, c: u32| {
            let o = v.get(c);
            if column { o.outer_h() } else { o.outer_w() }
        };
        let used: f32 = line_items.iter().map(|&c| outer(v, c)).sum::<f32>()
            + main_gap * line_items.len().saturating_sub(1) as f32;
        let mut free = main_size - used;
        let autos: usize = line_items
            .iter()
            .map(|&c| {
                let m = &cx.style(c).margin;
                if column {
                    usize::from(m[0].is_none()) + usize::from(m[2].is_none())
                } else {
                    usize::from(m[1].is_none()) + usize::from(m[3].is_none())
                }
            })
            .sum();
        let auto_each = if autos > 0 && free > 0.0 {
            free / autos as f32
        } else {
            0.0
        };
        if autos > 0 && free > 0.0 {
            free = 0.0;
        }
        let jc = match s.justify_content {
            Align::Normal | Align::Stretch => Align::FlexStart,
            Align::Start if reverse => Align::FlexEnd,
            Align::End if reverse => Align::FlexStart,
            Align::Left | Align::Right if column => Align::FlexStart,
            Align::Left if flip_main => Align::FlexEnd,
            Align::Left => Align::FlexStart,
            Align::Right if flip_main => Align::FlexStart,
            Align::Right => Align::FlexEnd,
            a => a,
        };
        let (start, between) = distribute(jc, free, line_items.len());
        let mut pos = start;
        for &c in &line_items {
            let st = cx.style(c);
            let o = v.get(c).clone();
            // Reversed lines fill from the end, so the end margin leads.
            let (m_before, m_after) = match (column, flip_main) {
                (true, false) => (0, 2),
                (true, true) => (2, 0),
                (false, false) => (3, 1),
                (false, true) => (1, 3),
            };
            let before = if st.margin[m_before].is_none() {
                auto_each
            } else {
                0.0
            };
            let after = if st.margin[m_after].is_none() {
                auto_each
            } else {
                0.0
            };
            let size = if column { o.h } else { o.w };
            let lead = o.margin[m_before] + before;
            let mut main_at = pos + lead;
            if flip_main {
                main_at = main_size - main_at - size;
            }
            pos += outer(v, c) + before + after + main_gap + between;
            // Cross axis.
            // Lines are placed from the cross start; when the cross axis
            // is turned over, the margin on the end side leads.
            let (c_before, c_after) = match (column, flip_cross) {
                (true, false) => (3, 1),
                (true, true) => (1, 3),
                (false, false) => (0, 2),
                (false, true) => (2, 0),
            };
            let csize = if column { o.w } else { o.h };
            let cfree = lc - csize - o.margin[c_before] - o.margin[c_after];
            let auto = (st.margin[c_before].is_none(), st.margin[c_after].is_none());
            let at = match auto {
                (true, true) => cfree.max(0.0) / 2.0,
                (true, false) => cfree.max(0.0),
                (false, true) => 0.0,
                (false, false) => match cross_align(s, st) {
                    Align::LastBaseline if !column && !o.last_baseline.is_nan() => {
                        lc - line_last[li] - o.margin[0] - o.last_baseline
                    }
                    Align::End | Align::LastBaseline => cfree,
                    Align::Center => cfree / 2.0,
                    Align::Baseline if !column => line_base[li] - o.margin[0] - baseline_of(&o),
                    _ => 0.0,
                },
            };
            // `wrap-reverse` turns the lines and the flex values over, but
            // not `start`, `end` or the baselines. (Auto margins are already
            // the physical ones, as the leading margin follows the flip.)
            let fixed = auto == (false, false) && !flex_relative(s, st);
            let at = if wrap_reverse && fixed {
                cfree - at
            } else {
                at
            };
            let cross_at = at + o.margin[c_before];
            let mut cross_at = cross_pos + cross_at;
            if flip_cross {
                let total = if cross_avail.is_nan() {
                    total_cross
                } else {
                    cross_avail
                };
                cross_at = total - cross_at - csize;
            }
            let (x, y) = if column {
                (x0 + cross_at, y0 + main_at)
            } else {
                (x0 + main_at, y0 + cross_at)
            };
            let o2 = v.get(c);
            let first = y + if o2.baseline.is_nan() {
                o2.h
            } else {
                o2.baseline
            };
            let last = y + o2.last_baseline;
            let align = cross_align(s, st);
            if li == first_line {
                if !column && align == Align::Baseline {
                    shared_first = first;
                }
                if reverse || baseline.is_nan() {
                    baseline = first;
                }
            }
            if li == last_line {
                if !column && align == Align::LastBaseline && !o2.last_baseline.is_nan() {
                    shared_last = last;
                }
                if !last.is_nan() && (!reverse || last_baseline.is_nan()) {
                    last_baseline = last;
                }
            }
            let w = v.set(c);
            w.x = x;
            w.y = y;
            w.lp = b;
        }
        cross_pos += lc + cross_gap + cross_between;
    }
    for c in cx.boxes.children(b) {
        if cx.has(c, ABS) {
            let o = v.set(c);
            o.static_pos = [x0, y0];
            o.lp = b;
        }
    }
    let content = if column { cbh } else { total_cross };
    let h = used_height(cx, v, b, content.max(0.0));
    let o = v.set(b);
    o.h = h;
    let pick = |shared: f32, item: f32| if shared.is_nan() { item } else { shared };
    o.baseline = pick(shared_first, baseline);
    o.last_baseline = pick(shared_last, pick(last_baseline, o.baseline));
    o.mt = Collapse::of(o.margin[0]);
    o.mb = Collapse::of(o.margin[2]);
    o.through = false;
    o.extra = Some(Arc::new(Extra::Flex(d)));
}
