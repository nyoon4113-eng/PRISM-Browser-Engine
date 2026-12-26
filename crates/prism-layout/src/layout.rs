// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What every pass shares: the results kept for each box, a view of them
//! that a worker can change without touching anyone else's, and the steps
//! every kind of box takes.
//!
//! Every box goes through three steps:
//!
//! 1. `intrinsic`, from the bottom up: how narrow and how wide its content
//!    can be (min-content and max-content widths).
//! 2. `size_children`, from the top down: the widths of the boxes it lays
//!    out, now that its own width is known.
//! 3. `finish`, from the bottom up: where those boxes go, now that their
//!    heights are known, and so its own height.
//!
//! The boxes of one level of the tree do not touch each other in any
//! step, so each level can be split into beams. [`layout_tree`] runs the
//! last two steps on a whole subtree at once.

use crate::style::{BoxStyle, Size};
use crate::text::Shaper;
use crate::tree::{
    ABS, Boxes, CHECK, CONTAINED, FIELD, FLOAT, IFC, Kind, NO_RATIO, NONE, RATIO_ONLY, SKIPPED,
    TEXT_SIZED, UNLOADED,
};
use crate::{block, flex, grid, inline, table, vertical};
use prism_core::Map;
use std::sync::Arc;

/// Margins that meet and collapse into one: the biggest positive one
/// plus the most negative one.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Collapse {
    pub pos: f32,
    pub neg: f32,
}

impl Collapse {
    pub fn of(margin: f32) -> Collapse {
        Collapse {
            pos: margin.max(0.0),
            neg: margin.min(0.0),
        }
    }

    pub fn join(self, other: Collapse) -> Collapse {
        Collapse {
            pos: self.pos.max(other.pos),
            neg: self.neg.min(other.neg),
        }
    }

    pub fn value(self) -> f32 {
        self.pos + self.neg
    }
}

/// What layout works out for one box. Sizes are of the border box;
/// `margin`, `padding` and `border` go top, right, bottom, left.
#[derive(Debug, Clone)]
pub struct Out {
    /// Min-content and max-content widths of the content box.
    pub min: f32,
    pub max: f32,
    pub w: f32,
    pub h: f32,
    /// Where the border box is, from its layout parent's border box.
    pub x: f32,
    pub y: f32,
    pub margin: [f32; 4],
    pub padding: [f32; 4],
    pub border: [f32; 4],
    /// The containing block's height, if it is definite (else NaN), for
    /// percentage heights.
    pub avail_h: f32,
    /// A border-box height the parent decided (a stretched flex item, a
    /// table cell), or NaN.
    pub fixed_h: f32,
    /// From the top of the border box; NaN if it has none.
    pub baseline: f32,
    pub last_baseline: f32,
    /// The top and bottom margins as the parent sees them, after any
    /// collapsing with children. For a box margins collapse through,
    /// `mt` stops short of its own bottom margin and `mb` holds them all.
    pub mt: Collapse,
    pub mb: Collapse,
    /// An empty block its own margins collapse through.
    pub through: bool,
    /// The box its `x` and `y` count from: usually the parent; the line's
    /// owner for boxes in lines; the containing block for absolute boxes.
    pub lp: u32,
    /// How far content moves down inside the box (table cells' vertical
    /// alignment).
    pub shift: f32,
    /// Where the border box is on the page.
    pub page: [f32; 2],
    /// For absolute boxes: where the box would be if it were in the flow,
    /// from the border box of `lp` (until the box is placed).
    pub static_pos: [f32; 2],
    /// The extra results of some kinds of box.
    pub extra: Option<Arc<Extra>>,
    /// How tall a block's content is, whatever its `height` says (NaN
    /// for other boxes): flex columns size items from it.
    pub natural_h: f32,
}

impl Default for Out {
    fn default() -> Out {
        Out {
            min: 0.0,
            max: 0.0,
            w: 0.0,
            h: 0.0,
            x: 0.0,
            y: 0.0,
            margin: [0.0; 4],
            padding: [0.0; 4],
            border: [0.0; 4],
            avail_h: f32::NAN,
            fixed_h: f32::NAN,
            baseline: f32::NAN,
            last_baseline: f32::NAN,
            mt: Collapse::default(),
            mb: Collapse::default(),
            natural_h: f32::NAN,
            through: false,
            lp: NONE,
            shift: 0.0,
            page: [0.0; 2],
            static_pos: [0.0; 2],
            extra: None,
        }
    }
}

impl Out {
    /// Padding plus border, across and down.
    pub fn bp(&self) -> [f32; 2] {
        [
            self.padding[1] + self.padding[3] + self.border[1] + self.border[3],
            self.padding[0] + self.padding[2] + self.border[0] + self.border[2],
        ]
    }

    /// Where the content box starts, from the border box.
    pub fn content_x(&self) -> f32 {
        self.border[3] + self.padding[3]
    }

    pub fn content_y(&self) -> f32 {
        self.border[0] + self.padding[0]
    }

    pub fn content_w(&self) -> f32 {
        (self.w - self.bp()[0]).max(0.0)
    }

    pub fn content_h(&self) -> f32 {
        (self.h - self.bp()[1]).max(0.0)
    }

    /// The margin box width and height.
    pub fn outer_w(&self) -> f32 {
        self.w + self.margin[1] + self.margin[3]
    }

    pub fn outer_h(&self) -> f32 {
        self.h + self.margin[0] + self.margin[2]
    }
}

/// Results that only some boxes have.
#[derive(Debug)]
pub enum Extra {
    /// A block whose children sit in lines: the paragraph, and once laid
    /// out, its lines.
    Lines(inline::Para, Option<inline::Lines>),
    Flex(flex::FlexData),
    Grid(grid::GridData),
    Table(table::TableData),
}

/// What every step reads: the boxes and the shaper.
pub struct Cx<'a> {
    pub boxes: &'a Boxes,
    pub shaper: &'a dyn Shaper,
    pub viewport: [f32; 2],
}

impl Cx<'_> {
    pub fn style(&self, b: u32) -> &BoxStyle {
        &self.boxes.list[b as usize].style
    }

    pub fn kind(&self, b: u32) -> Kind {
        self.boxes.list[b as usize].kind
    }

    pub fn has(&self, b: u32, flag: u16) -> bool {
        self.boxes.list[b as usize].has(flag)
    }

    /// The boxes `b` lays out: its children, except for what sits in its
    /// lines (it places those itself) and absolute boxes (placed last);
    /// for lines, the blocks, floats and inline-blocks inside them; for a
    /// table, its captions and cells. With `abs`, absolute boxes too.
    pub fn kids(&self, b: u32, abs: bool, out: &mut Vec<u32>) {
        let d = self.boxes.get(b);
        match d.kind {
            Kind::Table => {
                for c in self.boxes.children(b) {
                    match self.kind(c) {
                        Kind::RowGroup => {
                            for row in self.boxes.children(c) {
                                out.extend(self.boxes.children(row));
                            }
                        }
                        _ => out.push(c),
                    }
                }
            }
            _ if d.has(IFC) => self.line_kids(b, abs, out),
            Kind::Inline | Kind::Text | Kind::Break | Kind::Replaced | Kind::Marker => {}
            _ => {
                for c in self.boxes.children(b) {
                    let cd = self.boxes.get(c);
                    if matches!(cd.kind, Kind::Marker | Kind::Text | Kind::Break)
                        || (cd.has(ABS) && !abs)
                    {
                        continue;
                    }
                    out.push(c);
                }
            }
        }
    }

    fn line_kids(&self, b: u32, abs: bool, out: &mut Vec<u32>) {
        for c in self.boxes.children(b) {
            let cd = self.boxes.get(c);
            match cd.kind {
                Kind::Text | Kind::Break | Kind::Marker => {}
                Kind::Inline if !cd.has(ABS | FLOAT) => self.line_kids(c, abs, out),
                _ if cd.has(ABS) && !abs => {}
                _ => out.push(c),
            }
        }
    }
}

/// The results of every box. On one thread they are written in place, as
/// Taffy and Servo do. A beam's worker writes its own copy of the run of
/// boxes it was given and reads the rest of the page as it was; anything
/// it changes outside that run is kept aside and handed back.
pub enum View<'a> {
    Own(&'a mut [Out]),
    Part {
        base: &'a [Out],
        first: u32,
        mine: &'a mut [Out],
        stray: Map<u32, Out>,
    },
}

impl<'a> View<'a> {
    /// A worker's view: its own copy `mine` of the boxes from `first` on,
    /// over `base`.
    pub fn part(base: &'a [Out], first: u32, mine: &'a mut [Out]) -> View<'a> {
        View::Part {
            base,
            first,
            mine,
            stray: Map::default(),
        }
    }

    pub fn get(&self, b: u32) -> &Out {
        match self {
            View::Own(out) => &out[b as usize],
            View::Part {
                base,
                first,
                mine,
                stray,
            } => match mine.get(b.wrapping_sub(*first) as usize) {
                Some(out) => out,
                None => stray.get(&b).unwrap_or(&base[b as usize]),
            },
        }
    }

    pub fn set(&mut self, b: u32) -> &mut Out {
        match self {
            View::Own(out) => &mut out[b as usize],
            View::Part {
                base,
                first,
                mine,
                stray,
            } => match mine.get_mut(b.wrapping_sub(*first) as usize) {
                Some(out) => out,
                None => stray.entry(b).or_insert_with(|| base[b as usize].clone()),
            },
        }
    }

    /// What a worker changed outside its own boxes.
    pub fn changes(self) -> Vec<(u32, Out)> {
        match self {
            View::Own(_) => Vec::new(),
            View::Part { stray, .. } => stray.into_iter().collect(),
        }
    }
}

/// Step 1: works out `b`'s min-content and max-content widths, from its
/// children's.
pub fn intrinsic(cx: &Cx, v: &mut View, b: u32) {
    let d = cx.boxes.get(b);
    let (min, max) = match d.kind {
        Kind::Flex => flex::intrinsic(cx, v, b),
        Kind::Grid => grid::intrinsic(cx, v, b),
        Kind::Table => table::intrinsic(cx, v, b),
        Kind::Ortho => vertical::intrinsic(cx, v, b),
        Kind::Replaced => {
            // Its own width limits apply later, to its contribution. A
            // percentage height of a parent with a fixed height is known
            // already, and its aspect ratio carries it to the width.
            let w = replaced_size(cx, b, f32::INFINITY, f32::NAN, fixed_parent_height(cx, b))[0];
            (w, w)
        }
        Kind::Block | Kind::Cell | Kind::Caption if d.has(IFC) => inline::intrinsic(cx, v, b),
        Kind::Block | Kind::Cell | Kind::Caption => block::intrinsic(cx, v, b),
        _ => return,
    };
    // With a set height, an `aspect-ratio` gives the content width, though
    // never narrower than the content (`min-width: auto`).
    let (min, max) = match ratio_width(cx, v, b, f32::NAN) {
        Some(w) if d.kind != Kind::Replaced => (min.max(w), min.max(w)),
        _ => (min, max),
    };
    // A box sized as if empty asks for the width of its
    // `contain-intrinsic-size`; so does a size container, whose content's
    // styles may depend on that width (CSS Conditional 5, section 4.1).
    let contained = d.has(CONTAINED) || size_container(cx, b) > 0;
    let (min, max) = match contained {
        true => {
            let w = Some(d.style.intrinsic_size[0])
                .filter(|w| !w.is_nan())
                .unwrap_or(0.0);
            (w, w)
        }
        false => (min, max),
    };
    let out = v.set(b);
    out.min = min;
    out.max = max.max(min);
}

/// The content height of `b`'s parent when its style fixes it in pixels,
/// for percentage heights before layout; NaN otherwise.
fn fixed_parent_height(cx: &Cx, b: u32) -> f32 {
    if !matches!(cx.style(b).height, Size::Lp(lp) if lp.has_pct()) {
        return f32::NAN;
    }
    let p = cx.style(cx.boxes.get(b).parent);
    match p.height {
        Size::Lp(lp) if !lp.has_pct() => {
            let bp = p.padding[0].px + p.padding[2].px + p.border[0] + p.border[2];
            if p.border_box {
                (lp.px - bp).max(0.0)
            } else {
                lp.px
            }
        }
        _ => f32::NAN,
    }
}

/// Step 2: sizes the boxes `b` lays out, now that its width is known.
pub fn size_children(cx: &Cx, v: &mut View, b: u32) {
    let d = cx.boxes.get(b);
    match d.kind {
        Kind::Flex => flex::size_children(cx, v, b),
        Kind::Grid => grid::size_children(cx, v, b),
        Kind::Table => table::size_children(cx, v, b),
        Kind::Ortho => vertical::size_children(cx, v, b),
        Kind::Block | Kind::Cell | Kind::Caption if d.has(IFC) => inline::size_children(cx, v, b),
        Kind::Block | Kind::Cell | Kind::Caption => block::size_children(cx, v, b),
        _ => {}
    }
}

/// Step 3: places the boxes `b` lays out and works out its height.
pub fn finish(cx: &Cx, v: &mut View, b: u32) {
    let d = cx.boxes.get(b);
    match d.kind {
        Kind::Flex => flex::finish(cx, v, b),
        Kind::Grid => grid::finish(cx, v, b),
        Kind::Table => table::finish(cx, v, b),
        Kind::Ortho => vertical::finish(cx, v, b),
        Kind::Replaced => {
            let out = v.get(b);
            let size = replaced_size(cx, b, out.content_w(), f32::NAN, out.avail_h);
            let h = if out.fixed_h.is_nan() {
                size[1] + out.bp()[1]
            } else {
                out.fixed_h
            };
            let out = v.set(b);
            out.h = h;
            // A field's text is one line, centred in its content box, and
            // its baseline is that line's. A check box's is its border's
            // bottom.
            out.baseline = if d.has(FIELD) {
                let s = &d.style;
                let m = cx.shaper.metrics(&s.font);
                let lh = s.line_height_px(m.normal_line());
                let content = h - out.bp()[1];
                let top = out.padding[0] + out.border[0] + (content - lh) / 2.0;
                top + (lh - (m.ascent + m.descent)) / 2.0 + m.ascent
            } else if d.has(CHECK) {
                h
            } else if d.has(UNLOADED) && d.style.height == Size::Auto {
                // The bottom of the icon that Chrome puts in it.
                out.content_y() + d.natural[1]
            } else {
                f32::NAN
            };
            out.last_baseline = out.baseline;
            out.mt = Collapse::of(out.margin[0]);
            out.mb = Collapse::of(out.margin[2]);
        }
        Kind::Block | Kind::Cell | Kind::Caption => block::finish(cx, v, b, None),
        _ => {}
    }
    if d.style.contains_layout || d.has(SKIPPED) {
        let out = v.set(b);
        (out.baseline, out.last_baseline) = (f32::NAN, f32::NAN);
    }
}

/// Steps 2 and 3 for `b` and everything it lays out, top to bottom.
/// `b`'s width must be set.
pub fn layout_tree(cx: &Cx, v: &mut View, b: u32) {
    size_children(cx, v, b);
    let mut kids = Vec::new();
    cx.kids(b, false, &mut kids);
    for k in kids {
        layout_tree(cx, v, k);
    }
    finish(cx, v, b);
}

/// Step 1 for `b` and everything below it, bottom to top.
pub fn intrinsic_tree(cx: &Cx, v: &mut View, b: u32) {
    let mut kids = Vec::new();
    cx.kids(b, true, &mut kids);
    for k in kids {
        intrinsic_tree(cx, v, k);
    }
    intrinsic(cx, v, b);
}

/// Lays `b` out again at border-box width `w`, with a fixed border-box
/// height if `h` is not NaN, if either changed.
pub fn relayout(cx: &Cx, v: &mut View, b: u32, w: f32, h: f32) {
    let out = v.get(b);
    let same_h = (out.fixed_h.is_nan() && h.is_nan()) || out.fixed_h == h;
    if out.w == w && same_h && (h.is_nan() || out.h == h) {
        return;
    }
    // A block given only a new height keeps its layout, unless a child
    // sizes itself by a percentage of that height.
    if out.w == w && !h.is_nan() && cx.kind(b) == Kind::Block {
        let pct = |size: Size| matches!(size, Size::Lp(lp) if lp.has_pct());
        let follows = cx.boxes.children(b).any(|c| {
            let s = cx.style(c);
            pct(s.height) || pct(s.min_height) || pct(s.max_height)
        });
        if !follows {
            let out = v.set(b);
            out.fixed_h = h;
            out.h = h;
            return;
        }
    }
    let out = v.set(b);
    out.w = w;
    out.fixed_h = h;
    layout_tree(cx, v, b);
}

/// How a box's width is decided when it is `auto`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fit {
    /// Fill the containing block, as blocks in the flow do.
    Fill,
    /// Shrink to fit the content, within this much room (margin box).
    Shrink(f32),
}

/// Resolves a horizontal margin, padding or border against containing
/// block width `cbw`.
pub fn sides(cx: &Cx, b: u32, cbw: f32) -> ([f32; 4], [f32; 4], [f32; 4]) {
    let s = cx.style(b);
    let margin = std::array::from_fn(|i| s.margin[i].map_or(0.0, |m| m.of(cbw)));
    let padding = std::array::from_fn(|i| s.padding[i].of(cbw).max(0.0));
    (margin, padding, s.border)
}

/// Whether `b`'s parent, which lines up its children by its own text
/// direction, runs right to left. A flex container moves its items itself.
fn rtl_flow(cx: &Cx, b: u32) -> bool {
    let parent = cx.boxes.get(b).parent;
    b != 0 && cx.style(parent).rtl && cx.kind(parent) != Kind::Flex
}

/// Sets `b`'s margins, padding, border and width, inside a containing
/// block `cbw` wide (and `cbh` high, if definite).
pub fn set_width(cx: &Cx, v: &mut View, b: u32, cbw: f32, cbh: f32, fit: Fit) {
    let s = cx.style(b);
    let (mut margin, padding, border) = sides(cx, b, cbw);
    let bp = padding[1] + padding[3] + border[1] + border[3];
    let content = content_width(cx, v, b, cbw, cbh, fit, &margin, bp);
    // Auto margins take the room left over in the flow.
    if fit == Fit::Fill && !cbw.is_nan() {
        let rest = cbw - content - bp - margin[1] - margin[3];
        // With no room left, auto margins are zero (CSS 2 section 10.3.3).
        let autos = (s.margin[3].is_none(), s.margin[1].is_none());
        match if rest < 0.0 { (false, false) } else { autos } {
            (true, true) => {
                margin[3] = rest / 2.0;
                margin[1] = rest - rest / 2.0;
            }
            (true, false) => margin[3] += rest,
            (false, true) => margin[1] += rest,
            // Over-constrained: the end margin gives way, and the end is
            // the left in a right-to-left containing block.
            (false, false) if rtl_flow(cx, b) => margin[3] += rest,
            (false, false) => margin[1] += rest,
        }
    }
    let out = v.set(b);
    out.margin = margin;
    out.padding = padding;
    out.border = border;
    out.w = content + bp;
    out.avail_h = cbh;
}

/// The content width of `b` (before auto margins), in a containing block
/// `cbw` wide.
#[allow(clippy::too_many_arguments)]
fn content_width(
    cx: &Cx,
    v: &View,
    b: u32,
    cbw: f32,
    cbh: f32,
    fit: Fit,
    margin: &[f32; 4],
    bp: f32,
) -> f32 {
    let s = cx.style(b);
    let out = v.get(b);
    let shrink = |room: f32| {
        let room = room - margin[1] - margin[3] - bp;
        out.max.min(out.min.max(room))
    };
    let replaced = cx.kind(b) == Kind::Replaced;
    let width = match s.width {
        Size::Lp(lp) if !lp.has_pct() || !cbw.is_nan() => {
            let w = lp.of(cbw);
            Some(if s.border_box { w - bp } else { w })
        }
        // A replaced box's content sizes are its size with no width set,
        // which a set height and its ratio may decide.
        Size::MinContent | Size::MaxContent | Size::FitContent if replaced => None,
        Size::MinContent => Some(out.min),
        Size::MaxContent => Some(out.max),
        Size::FitContent => Some(shrink(if cbw.is_nan() { f32::INFINITY } else { cbw })),
        Size::Stretch if !cbw.is_nan() => Some((cbw - margin[1] - margin[3] - bp).max(0.0)),
        Size::Auto => ratio_width(cx, v, b, cbh),
        _ => None,
    };
    let w = match width {
        Some(w) => w,
        None if replaced => replaced_size(cx, b, f32::NAN, cbw, cbh)[0],
        None => match fit {
            Fit::Fill if !cbw.is_nan() => cbw - margin[1] - margin[3] - bp,
            Fit::Fill => out.max,
            Fit::Shrink(room) => shrink(room),
        },
    };
    clamp_width(cx, v, b, w, cbw, bp)
}

/// The content width an `aspect-ratio` carries over from a set height.
fn ratio_width(cx: &Cx, v: &View, b: u32, cbh: f32) -> Option<f32> {
    let s = cx.style(b);
    let (r, [ox, oy]) = box_ratio(cx, b)?;
    let bpy = s.padding[0].px + s.padding[2].px + s.border[0] + s.border[2];
    let h = s.height.definite(cbh)?;
    let h = if s.border_box { h - bpy } else { h };
    // The height's own limits come first.
    let h = clamp_height(cx, v, b, h.max(0.0), f32::NAN);
    Some(((h + oy) * r - ox).max(0.0))
}

/// Applies `min-width` and `max-width` to content width `w`.
pub fn clamp_width(cx: &Cx, v: &View, b: u32, w: f32, cbw: f32, bp: f32) -> f32 {
    let s = cx.style(b);
    let out = v.get(b);
    // The content width that fills the containing block, less the box's
    // own margins (which may not be set on it yet).
    let room = || {
        let m = sides(cx, b, cbw).0;
        cbw - m[1] - m[3] - bp
    };
    let limit = |size: Size| match size {
        Size::Lp(lp) if !lp.has_pct() || !cbw.is_nan() => {
            let x = lp.of(cbw);
            Some(if s.border_box { x - bp } else { x })
        }
        Size::MinContent => Some(out.min),
        Size::MaxContent => Some(out.max),
        Size::FitContent => Some(out.max.min(out.min.max(room()))),
        Size::Stretch if !cbw.is_nan() => Some(room()),
        _ => None,
    };
    let mut w = w;
    if let Some(max) = limit(s.max_width) {
        w = w.min(max);
    }
    if let Some(min) = limit(s.min_width) {
        w = w.max(min);
    }
    w.max(0.0)
}

/// The border-box height of `b`, given the height of its content.
pub fn used_height(cx: &Cx, v: &View, b: u32, content: f32) -> f32 {
    let out = v.get(b);
    if !out.fixed_h.is_nan() {
        return out.fixed_h;
    }
    // A box sized as if empty is as tall as its `contain-intrinsic-size` says.
    let contained = cx.has(b, CONTAINED) || size_container(cx, b) == 2;
    let content = match contained {
        true => Some(cx.style(b).intrinsic_size[1])
            .filter(|h| !h.is_nan())
            .unwrap_or(0.0),
        false => content,
    };
    let bp = out.bp()[1];
    let h = definite_height(cx, v, b).unwrap_or(content);
    let s = cx.style(b);
    // A height from `aspect-ratio` still grows to fit what is inside.
    let h = if s.height == Size::Auto && s.min_height == Size::Auto && !s.clips {
        h.max(content)
    } else {
        h
    };
    clamp_height(cx, v, b, h, content) + bp
}

/// [`BoxStyle::container`] of a box it applies to: not a part of a table.
fn size_container(cx: &Cx, b: u32) -> u8 {
    match cx.kind(b) {
        Kind::Block | Kind::Flex | Kind::Grid => cx.style(b).container,
        _ => 0,
    }
}

/// Applies `min-height` and `max-height` to content height `h`, where
/// `content` is the height of what is inside (NaN if not known yet).
pub fn clamp_height(cx: &Cx, v: &View, b: u32, h: f32, content: f32) -> f32 {
    let s = cx.style(b);
    let out = v.get(b);
    let bp = out.bp()[1];
    let limit = |size: Size| match size {
        Size::MinContent | Size::MaxContent | Size::FitContent if !content.is_nan() => {
            Some(content)
        }
        Size::Stretch => stretch_height(out, bp),
        size => size
            .definite(out.avail_h)
            .map(|x| if s.border_box { x - bp } else { x }),
    };
    let mut h = h;
    if let Some(max) = limit(s.max_height) {
        h = h.min(max);
    }
    if let Some(min) = limit(s.min_height) {
        h = h.max(min);
    }
    h.max(0.0)
}

/// The content height that fills the available height, margins
/// included, if that height is known.
fn stretch_height(out: &Out, bp: f32) -> Option<f32> {
    let h = out.avail_h - out.margin[0] - out.margin[2] - bp;
    (!h.is_nan()).then(|| h.max(0.0))
}

/// `b`'s content height, if it is known before its content is laid out.
/// The height that percentage heights of `b`'s children resolve against,
/// NaN if it is not definite. An anonymous block is looked through to its
/// parent, as in Chrome.
pub fn percent_base(cx: &Cx, v: &View, mut b: u32) -> f32 {
    loop {
        let d = cx.boxes.get(b);
        if d.node.is_some() || d.kind != Kind::Block || d.parent == NONE {
            break;
        }
        b = d.parent;
    }
    definite_height(cx, v, b).unwrap_or(f32::NAN)
}

pub fn definite_height(cx: &Cx, v: &View, b: u32) -> Option<f32> {
    let s = cx.style(b);
    let out = v.get(b);
    let bp = out.bp()[1];
    if !out.fixed_h.is_nan() {
        return Some((out.fixed_h - bp).max(0.0));
    }
    if b == 0 {
        return Some(cx.viewport[1]);
    }
    if s.height == Size::Stretch {
        return stretch_height(out, bp).map(|h| clamp_height(cx, v, b, h, f32::NAN));
    }
    let set = s.height.definite(out.avail_h);
    // A percentage of a height that is not known acts as `auto`.
    let auto = s.height == Size::Auto || (set.is_none() && matches!(s.height, Size::Lp(_)));
    if let (true, Some((r, _))) = (auto, box_ratio(cx, b)) {
        // An `aspect-ratio` carries the width over, of the border box with
        // `box-sizing: border-box`: with the box's used padding, as a
        // percentage of padding is known by now.
        let [ox, oy] = match s.border_box {
            true => [
                out.padding[1] + out.padding[3] + out.border[1] + out.border[3],
                out.padding[0] + out.padding[2] + out.border[0] + out.border[2],
            ],
            false => [0.0; 2],
        };
        let h = ((out.content_w() + ox) / r - oy).max(0.0);
        return Some(clamp_height(cx, v, b, h, f32::NAN));
    }
    let h = set?;
    let h = if s.border_box { h - bp } else { h };
    Some(clamp_height(cx, v, b, h, f32::NAN))
}

/// The `aspect-ratio` of a box that is not replaced, and what to add to
/// its content box to get the box the ratio is of.
pub fn box_ratio(cx: &Cx, b: u32) -> Option<(f32, [f32; 2])> {
    let s = cx.style(b);
    let (r, _) = s.ratio.filter(|_| cx.kind(b) != Kind::Replaced)?;
    let off = if s.border_box {
        [
            s.padding[1].px + s.padding[3].px + s.border[1] + s.border[3],
            s.padding[0].px + s.padding[2].px + s.border[0] + s.border[2],
        ]
    } else {
        [0.0; 2]
    };
    Some((r, off))
}

/// A replaced element's content width and height. `width` is its used
/// width if that is known already (NaN if not; infinite for its natural
/// width before its own width limits); `cbw` and `cbh` are the
/// containing block's sizes, for percentages (NaN if not known). Its
/// aspect ratio carries a size, and limits on it, from one axis to the
/// other (CSS 2 section 10.4).
pub fn replaced_size(cx: &Cx, b: u32, width: f32, cbw: f32, cbh: f32) -> [f32; 2] {
    let d = cx.boxes.get(b);
    let s = &d.style;
    let text_sized = d.has(TEXT_SIZED);
    let ratio_only = d.has(RATIO_ONLY);
    let [nw, nh] = if text_sized {
        field_size(cx, s, d.natural, !d.has(FIELD))
    } else if ratio_only {
        [f32::NAN; 2]
    } else {
        d.natural
    };
    // Form controls have a natural size but no natural ratio.
    let natural = match ratio_only {
        true => Some(d.natural[0]),
        false => (nw > 0.0 && nh > 0.0 && !text_sized && !d.has(NO_RATIO)).then_some(nw / nh),
    };
    let bpx = s.padding[1].px + s.padding[3].px + s.border[1] + s.border[3];
    let bpy = s.padding[0].px + s.padding[2].px + s.border[0] + s.border[2];
    // The ratio, and what to add to the content box to get the box it is
    // the ratio of: the border box for `aspect-ratio` with `box-sizing:
    // border-box`.
    let (ratio, [ox, oy]) = match s.ratio {
        Some((_, true)) if natural.is_some() => (natural, [0.0; 2]),
        Some((r, _)) if s.border_box => (Some(r), [bpx, bpy]),
        Some((r, _)) => (Some(r), [0.0; 2]),
        None => (natural, [0.0; 2]),
    };
    // An unloaded image keeps room for its icon, unless the other side is
    // too short to show it.
    let least = |side: f32| match d.has(UNLOADED) && side >= nw {
        true => nw,
        false => 0.0,
    };
    let to_h = |w: f32, r: f32| ((w + ox) / r - oy).max(least(w));
    let to_w = |h: f32, r: f32| ((h + oy) * r - ox).max(least(h));
    // What `stretch` gives on each axis: the containing block less the
    // box's margins, borders and padding (none if the block is not sized).
    let m = sides(cx, b, cbw)
        .0
        .map(|x| if x.is_nan() { 0.0 } else { x });
    let fill =
        |base: f32, margins: f32, bp: f32| (!base.is_nan()).then(|| (base - margins - bp).max(0.0));
    let fill_w = fill(cbw, m[1] + m[3], bpx);
    let fill_h = fill(cbh, m[0] + m[2], bpy);
    let size = |size: Size, base: f32, bp: f32, fill: Option<f32>| match size {
        Size::Stretch => fill,
        size => size
            .definite(base)
            .map(|x| if s.border_box { (x - bp).max(0.0) } else { x }),
    };
    let natural_w = width == f32::INFINITY;
    // Its own min-content and max-content width (asked for with an
    // infinite `width`) leave out its `width`, which its contribution adds.
    let width = match (natural_w, width.is_nan()) {
        (true, _) => None,
        (false, true) => size(s.width, cbw, bpx, fill_w),
        (false, false) => Some(width),
    };
    let height = size(s.height, cbh, bpy, fill_h);
    let fallback_w = if nw.is_nan() { 300.0 } else { nw };
    let fallback_h = if nh.is_nan() { 150.0 } else { nh };
    // A replaced box is as wide at its min-content size as at its
    // max-content one: the size it would have with no limits, which is
    // what `min-content`, `max-content` and `fit-content` limits mean.
    let own_w = match (height, ratio) {
        (Some(h), Some(r)) => to_w(h, r),
        _ if nw.is_nan() && !nh.is_nan() => ratio.map_or(fallback_w, |r| to_w(nh, r)),
        _ => fallback_w,
    };
    let own_h = match (width, ratio) {
        (Some(w), Some(r)) => to_h(w, r),
        _ if nh.is_nan() && !nw.is_nan() => ratio.map_or(fallback_h, |r| to_h(nw, r)),
        _ => fallback_h,
    };
    let keyword = |l: Size| matches!(l, Size::MinContent | Size::MaxContent | Size::FitContent);
    let limit = |l: Size, base: f32, bp: f32, own: f32, fill: Option<f32>| match keyword(l) {
        true => Some(own),
        false => size(l, base, bp, fill),
    };
    let width_limit = |l: Size| limit(l, cbw, bpx, own_w, fill_w).filter(|_| !natural_w);
    let min_w = width_limit(s.min_width).unwrap_or(0.0);
    let max_w = width_limit(s.max_width).map_or(f32::INFINITY, |m| m.max(min_w));
    let min_h = limit(s.min_height, cbh, bpy, own_h, fill_h).unwrap_or(0.0);
    let max_h =
        limit(s.max_height, cbh, bpy, own_h, fill_h).map_or(f32::INFINITY, |m| m.max(min_h));
    // A set size keeps within its own limits before the ratio carries it
    // to the other axis.
    let width = width.map(|w| w.clamp(min_w, max_w));
    let height = height.map(|h| h.clamp(min_h, max_h));
    match (width, height, ratio) {
        (Some(w), Some(h), _) => [w, h],
        (Some(w), None, Some(r)) => [w, to_h(w, r).clamp(min_h, max_h)],
        (Some(w), None, None) => [w, fallback_h.clamp(min_h, max_h)],
        (None, Some(h), Some(r)) => [to_w(h, r).clamp(min_w, max_w), h],
        (None, Some(h), None) => [fallback_w.clamp(min_w, max_w), h],
        (None, None, None) => [
            fallback_w.clamp(min_w, max_w),
            fallback_h.clamp(min_h, max_h),
        ],
        (None, None, Some(r)) => {
            let (w, h) = match (nw.is_nan(), nh.is_nan()) {
                (false, _) => (nw, to_h(nw, r)),
                (true, false) => (to_w(nh, r), nh),
                // With only a ratio (an svg's `viewBox`), it fills the
                // width, as Chrome does.
                (true, true) => {
                    let w = fill_w.filter(|_| !natural_w).unwrap_or(fallback_w);
                    (w, to_h(w, r))
                }
            };
            // Fit the box the ratio is of, then go back to the content box.
            let [w, h] = fit_ratio(
                w + ox,
                h + oy,
                r,
                [min_w + ox, max_w + ox],
                [min_h + oy, max_h + oy],
            );
            [(w - ox).max(0.0), (h - oy).max(0.0)]
        }
    }
}

/// The content size of a form control from the letters and lines in its
/// natural size (see [`TEXT_SIZED`]), in its own font, as Chrome sizes
/// them: a line is the font's line height; a letter is the font's average
/// letter, which Chrome reads from the font and which is about half an em
/// in most fonts and 0.6 of one in monospace fonts. A negative letter
/// count is a button's or list of choices' text: a field leaves room
/// past its letters for wide ones, a list of choices for its arrow, and a
/// text area for its scroll bar.
fn field_size(cx: &Cx, s: &BoxStyle, [letters, lines]: [f32; 2], area: bool) -> [f32; 2] {
    let m = cx.shaper.metrics(&s.font);
    let lh = s.line_height_px(m.normal_line());
    let mono = s.font.families.first().is_some_and(|f| {
        matches!(f, prism_css::Family::Generic(2))
            || matches!(f, prism_css::Family::Named(n) if n.to_ascii_lowercase().contains("mono"))
    });
    let letter = s.font.size * if mono { 0.6 } else { 0.5 };
    if area {
        return [letters * letter + 15.0, lines * lh];
    }
    match (letters < 0.0, lines < 0.0) {
        // A list of choices (-1 lines): its longest choice, its arrow and
        // a pixel of room above and below.
        (_, true) => [letters.abs() * letter + 24.0, lh + 2.0],
        (true, false) => [-letters * letter, lh],
        (false, false) => [letters * letter + 0.9 * s.font.size, lh],
    }
}

/// Fits a `w` by `h` box with ratio `r` inside width and height limits,
/// keeping the ratio where it can (the table in CSS 2 section 10.4).
fn fit_ratio(
    w: f32,
    h: f32,
    r: f32,
    [min_w, max_w]: [f32; 2],
    [min_h, max_h]: [f32; 2],
) -> [f32; 2] {
    let (wide, narrow) = (w > max_w, w < min_w);
    let (tall, short) = (h > max_h, h < min_h);
    match (wide, narrow, tall, short) {
        (true, _, true, _) if max_w / w <= max_h / h => [max_w, (max_w / r).max(min_h)],
        (true, _, true, _) => [(max_h * r).max(min_w), max_h],
        (_, true, _, true) if min_w / w <= min_h / h => [(min_h * r).min(max_w), min_h],
        (_, true, _, true) => [min_w, (min_w / r).min(max_h)],
        (_, true, true, _) => [min_w, max_h],
        (true, _, _, true) => [max_w, min_h],
        (true, ..) => [max_w, (max_w / r).max(min_h)],
        (_, true, ..) => [min_w, (min_w / r).min(max_h)],
        (.., true, _) => [(max_h * r).max(min_w), max_h],
        (.., true) => [(min_h * r).min(max_w), min_h],
        _ => [w, h],
    }
}

/// A box's outer min-content or max-content width: the room it asks for
/// in its parent, margins included.
pub fn contribution(cx: &Cx, v: &View, b: u32, max: bool) -> f32 {
    let s = cx.style(b);
    let out = v.get(b);
    let fixed = |lp: Option<crate::style::Lp>| lp.map_or(0.0, |l| l.px);
    let bp = s.padding[1].px + s.padding[3].px + s.border[1] + s.border[3];
    let margins = fixed(s.margin[1]) + fixed(s.margin[3]);
    // A replaced box, like an image, takes a percentage `width` or
    // `max-width` as a percentage of zero when asking for its least room,
    // so `max-width: 100%` lets it shrink (CSS Sizing 3, section 5.2.2).
    let zero_pct = !max && cx.kind(b) == Kind::Replaced && !cx.has(b, UNLOADED);
    let content = match s.width {
        Size::Lp(lp) if !lp.has_pct() || zero_pct => {
            if s.border_box {
                lp.px - bp
            } else {
                lp.px
            }
        }
        Size::MinContent => out.min,
        Size::MaxContent => out.max,
        _ if max => out.max,
        _ => out.min,
    };
    // A limit that is a length or a content keyword; `fit-content` is the
    // content size being asked for.
    let limit = |size: Size| match size {
        Size::Lp(lp) if !lp.has_pct() || zero_pct => {
            Some(if s.border_box { lp.px - bp } else { lp.px })
        }
        Size::MinContent => Some(out.min),
        Size::MaxContent => Some(out.max),
        Size::FitContent => Some(if max { out.max } else { out.min }),
        _ => None,
    };
    let content = limit(s.max_width).map_or(content, |m| content.min(m));
    let content = limit(s.min_width).map_or(content, |m| content.max(m));
    content.max(0.0) + bp + margins
}
