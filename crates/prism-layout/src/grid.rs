// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! CSS grid: items placed in rows and columns of tracks.
//!
//! Step 2 places the items and sizes the columns, so each item's width is
//! known; step 3 sizes the rows from the items' heights and places
//! everything.

use crate::layout::{
    Collapse, Cx, Extra, Fit, View, clamp_height, clamp_width, contribution, definite_height,
    layout_tree, relayout, set_width, used_height,
};
use crate::style::{
    Align, BoxStyle, Lp, SAFE_CONTENT, SAFE_ITEMS, SAFE_JUSTIFY_CONTENT, SAFE_JUSTIFY_ITEMS,
    SAFE_JUSTIFY_SELF, SAFE_SELF, SELF_JUSTIFY_ITEMS, SELF_JUSTIFY_SELF, Size,
};
use crate::tree::{ABS, Kind, TEXT_SIZED};
use prism_css::{Areas, Breadth, Grid, Line, Repeat, Track, kw};
use std::sync::Arc;

/// One end of a track's size.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Br {
    Fixed(Lp),
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
}

/// A track's sizing function.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Def {
    min: Br,
    max: Br,
    /// `fit-content(limit)`.
    fit: Option<Lp>,
    /// An empty `auto-fit` track, collapsed with the gaps beside it.
    gone: bool,
}

const AUTO: Def = Def {
    min: Br::Auto,
    max: Br::Auto,
    fit: None,
    gone: false,
};

fn breadth(b: &Breadth) -> Br {
    match b {
        Breadth::Length(v) => Lp::value(v).map_or(Br::Auto, Br::Fixed),
        Breadth::Fr(f) => Br::Fr(*f),
        Breadth::Auto => Br::Auto,
        Breadth::MinContent => Br::MinContent,
        Breadth::MaxContent => Br::MaxContent,
    }
}

fn def(size: &prism_css::Size) -> Def {
    match size {
        prism_css::Size::One(b) => {
            let b = breadth(b);
            let min = if matches!(b, Br::Fr(_)) { Br::Auto } else { b };
            Def {
                min,
                max: b,
                fit: None,
                gone: false,
            }
        }
        prism_css::Size::MinMax(a, b) => {
            let min = breadth(a);
            let min = if matches!(min, Br::Fr(_)) {
                Br::Auto
            } else {
                min
            };
            Def {
                min,
                max: breadth(b),
                fit: None,
                gone: false,
            }
        }
        prism_css::Size::FitContent(v) => Def {
            min: Br::Auto,
            max: Br::MaxContent,
            fit: Lp::value(v),
            gone: false,
        },
    }
}

/// An axis's explicit tracks, with the names of the lines between them.
#[derive(Debug, Clone, Default)]
struct Template {
    defs: Vec<Def>,
    names: Vec<Vec<Box<str>>>,
    /// Tracks of `grid-auto-rows` / `grid-auto-columns`, used in turn.
    auto: Vec<Def>,
    /// Which explicit tracks an `auto-fit` repeat made.
    auto_fit: Vec<bool>,
}

impl Template {
    /// Reads a track list; `room` decides how many times `auto-fill` and
    /// `auto-fit` repeat: a length (NaN if unknown) to fit in, and whether
    /// it is a minimum to fill rather than a size not to pass.
    /// `areas` adds the lines named areas bring, along `axis` (0 for
    /// rows, 2 for columns).
    fn new(
        list: Option<&Arc<Grid>>,
        auto: Option<&Arc<Grid>>,
        areas: Option<&Arc<Grid>>,
        axis: usize,
        room: (f32, bool),
        gap: f32,
        sub: u32,
    ) -> Template {
        let mut t = Template {
            names: vec![Vec::new()],
            ..Template::default()
        };
        match list.map(|g| &**g) {
            Some(Grid::Tracks(list)) => {
                for track in list {
                    t.push(track, room, gap, list);
                }
            }
            // A subgrid has as many tracks as it spans of its parent's;
            // their sizes are the parent's.
            Some(Grid::Subgrid) => {
                for _ in 0..sub {
                    t.defs.push(AUTO);
                    t.auto_fit.push(false);
                    t.names.push(Vec::new());
                }
            }
            _ => {}
        }
        if let Some(Grid::Tracks(list)) = auto.map(|g| &**g) {
            for track in list {
                if let Track::Size(s) = track {
                    t.auto.push(def(s));
                }
            }
        }
        if t.auto.is_empty() {
            t.auto.push(AUTO);
        }
        if let Some(Grid::Areas(a)) = areas.map(|g| &**g) {
            t.add_areas(a, axis);
        }
        t
    }

    /// Grows the explicit grid to fit named areas, sizing new tracks like
    /// implicit ones, and names the lines `name-start` and `name-end`.
    fn add_areas(&mut self, a: &Areas, axis: usize) {
        let count = if axis == 0 {
            a.rows.len()
        } else {
            a.cols as usize
        };
        let first = self.defs.len();
        while self.defs.len() < count {
            let k = (self.defs.len() - first) % self.auto.len();
            self.defs.push(self.auto[k]);
            self.auto_fit.push(false);
            self.names.push(Vec::new());
        }
        for (name, lines) in &a.named {
            let [start, end] = [lines[axis], lines[axis + 1]].map(|l| l as usize);
            self.names[start].push(format!("{name}-start").into());
            self.names[end].push(format!("{name}-end").into());
        }
    }

    fn push(&mut self, track: &Track, room: (f32, bool), gap: f32, all: &[Track]) {
        match track {
            Track::Names(n) => self
                .names
                .last_mut()
                .expect("there is a line")
                .extend(n.iter().cloned()),
            Track::Size(s) => {
                self.defs.push(def(s));
                self.auto_fit.push(false);
                self.names.push(Vec::new());
            }
            Track::Repeat(r, inner) => {
                let times = match r {
                    Repeat::Times(n) => *n as usize,
                    _ => auto_repeat(inner, all, room, gap),
                };
                let first = self.defs.len();
                for _ in 0..times {
                    for t in inner {
                        self.push(t, room, gap, all);
                    }
                }
                if matches!(r, Repeat::AutoFit) {
                    self.auto_fit[first..].fill(true);
                }
            }
        }
    }

    /// The track at `i`, counting from the explicit grid's start.
    fn def(&self, i: i32) -> Def {
        if i >= 0 && (i as usize) < self.defs.len() {
            return self.defs[i as usize];
        }
        let n = self.auto.len() as i32;
        let k = if i >= 0 {
            (i - self.defs.len() as i32) % n
        } else {
            (n + i % n) % n
        };
        self.auto[k as usize]
    }

    /// The line `name`'s `nth` occurrence (counting from 1, or from the
    /// end if negative).
    fn named(&self, name: &str, nth: i32) -> i32 {
        let found: Vec<i32> = (0..self.names.len())
            .filter(|&i| self.names[i].iter().any(|n| &**n == name))
            .map(|i| i as i32)
            .collect();
        let explicit = self.defs.len() as i32;
        if nth > 0 {
            found
                .get(nth as usize - 1)
                .copied()
                .unwrap_or(explicit + nth - found.len() as i32)
        } else {
            let k = found.len() as i32 + nth;
            if k >= 0 { found[k as usize] } else { k }
        }
    }
}

/// How many times `repeat(auto-fill, ...)` repeats in `room`.
fn auto_repeat(inner: &[Track], all: &[Track], room: (f32, bool), gap: f32) -> usize {
    let (avail, fill) = room;
    if avail.is_nan() {
        return 1;
    }
    // A track's fixed maximum, but never under its fixed minimum, nor
    // under 1px, so that there is an end to how many fit (CSS Grid 2,
    // section 7.2.3.2; 1px as in Chrome).
    let size = |t: &Track| match t {
        Track::Size(s) => {
            let d = def(s);
            let at = |b: Br| match b {
                Br::Fixed(lp) => lp.of(avail),
                _ => 0.0,
            };
            match d.max {
                Br::Fixed(_) => at(d.max).max(at(d.min)).max(1.0),
                _ => at(d.min).max(1.0),
            }
        }
        _ => 0.0,
    };
    // The length of tracks and a gap after each.
    let length = |ts: &[Track]| -> f32 {
        let one = |t: &Track| match t {
            Track::Size(_) => size(t) + gap,
            _ => 0.0,
        };
        ts.iter()
            .map(|t| match t {
                Track::Repeat(Repeat::Times(n), inner) => {
                    *n as f32 * inner.iter().map(one).sum::<f32>()
                }
                _ => one(t),
            })
            .sum()
    };
    let one = length(inner);
    let fixed = length(all);
    if one <= 0.0 {
        return 1;
    }
    let times = (avail - fixed + gap) / one;
    (if fill { times.ceil() } else { times.floor() } as usize).max(1)
}

/// The room auto repeats fit in along one axis: the content size if
/// known, else the largest size allowed, else the smallest one to fill.
/// Percentages in those limits are of `base`, when it is known.
fn repeat_room(
    border_box: bool,
    avail: f32,
    [max, min]: [Size; 2],
    bp: f32,
    base: f32,
) -> (f32, bool) {
    if !avail.is_nan() {
        return (avail, false);
    }
    let px = |size: Size| match size {
        Size::Lp(lp) if !lp.has_pct() || !base.is_nan() => {
            let px = lp.of(base);
            Some(if border_box { (px - bp).max(0.0) } else { px })
        }
        _ => None,
    };
    match (px(max), px(min)) {
        (Some(max), min) => (max.max(min.unwrap_or(0.0)), false),
        (None, Some(min)) => (min, true),
        (None, None) => (f32::NAN, false),
    }
}

/// The line a placement names, if it names one rather than a span or
/// `auto`.
fn line(t: &Template, l: Option<&Line>, end: bool) -> Option<i32> {
    let l = l?;
    if l.span {
        return None;
    }
    match (&l.name, l.number) {
        // A lone name first means the edge of the area it names.
        (Some(name), 0) => {
            let edge = format!("{name}-{}", if end { "end" } else { "start" });
            let has = |n: &str| t.names.iter().any(|ns| ns.iter().any(|x| &**x == n));
            Some(t.named(if has(&edge) { &edge } else { name }, 1))
        }
        (Some(name), n) => Some(t.named(name, n)),
        (None, 0) => None,
        (None, n) if n > 0 => Some(n - 1),
        (None, n) => Some(t.defs.len() as i32 + 1 + n),
    }
}

fn span(l: Option<&Line>) -> Option<i32> {
    l.filter(|l| l.span).map(|l| l.number.max(1))
}

/// How many tracks a span `l` crosses from line `from`, forward or back.
/// `span 2 name` runs to the second line called `name`; lines past the
/// explicit grid all count as having every name (CSS Grid 8.3.1).
fn span_from(t: &Template, from: i32, l: Option<&Line>, forward: bool) -> i32 {
    let Some(n) = span(l) else { return 1 };
    let Some(name) = l.and_then(|l| l.name.as_deref()) else {
        return n;
    };
    let explicit = t.defs.len() as i32;
    let named = |i: i32| {
        !(0..=explicit).contains(&i)
            || t.names
                .get(i as usize)
                .is_some_and(|ns| ns.iter().any(|x| &**x == name))
    };
    let step = if forward { 1 } else { -1 };
    let (mut i, mut seen) = (from, 0);
    while seen < n {
        i += step;
        seen += named(i) as i32;
    }
    (i - from).abs()
}

/// A span alone, with no line to count from, crosses as many tracks as it
/// says; a span to a named line counts as 1 (CSS Grid 8.3.1).
fn lone_span(l: Option<&Line>) -> Option<i32> {
    span(l).map(|n| {
        if l.is_some_and(|l| l.name.is_some()) {
            1
        } else {
            n
        }
    })
}

/// Where an item goes along one axis: a line, a span, or nothing yet.
fn resolve(t: &Template, start: Option<&Line>, end: Option<&Line>) -> (Option<i32>, i32) {
    match (line(t, start, false), line(t, end, true)) {
        (Some(s), Some(e)) if e < s => (Some(e), s - e),
        (Some(s), Some(e)) => (Some(s), (e - s).max(1)),
        (Some(s), None) => (Some(s), span_from(t, s, end, true)),
        (None, Some(e)) => {
            let n = span_from(t, e, start, false);
            (Some(e - n), n)
        }
        (None, None) => (None, lone_span(start).or(lone_span(end)).unwrap_or(1)),
    }
}

fn grid_line(g: &Option<Arc<Grid>>) -> Option<&Line> {
    match g.as_deref() {
        Some(Grid::Line(l)) => Some(l),
        _ => None,
    }
}

/// The lines an absolute child's area runs between along one axis;
/// `None` is the container's padding edge.
fn abs_lines(t: &Template, start: Option<&Line>, end: Option<&Line>) -> [Option<i32>; 2] {
    match (line(t, start, false), line(t, end, true)) {
        (Some(s), Some(e)) if e < s => [Some(e), Some(s)],
        (Some(s), Some(e)) => [Some(s), Some(e.max(s + 1))],
        (Some(s), None) => [Some(s), span(end).map(|_| s + span_from(t, s, end, true))],
        (None, Some(e)) => [
            span(start).map(|_| e - span_from(t, e, start, false)),
            Some(e),
        ],
        (None, None) => [None, None],
    }
}

/// An item's area: first row, rows spanned, first column, columns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub item: u32,
    pub row: u32,
    pub rows: u32,
    pub col: u32,
    pub cols: u32,
}

/// A grid's placement and track sizes.
#[derive(Debug, Clone, Default)]
pub struct GridData {
    pub areas: Vec<Area>,
    /// Where each column and row starts, from the content box, with one
    /// more entry for the end.
    pub col_at: Vec<[f32; 2]>,
    pub row_at: Vec<[f32; 2]>,
    /// The rows a parent grid gave this one, whose rows are `subgrid`.
    given: Option<Vec<[f32; 2]>>,
    row_defs: Vec<Def>,
    /// The lines around each absolute child's area: first row, last row,
    /// first column, last column (`None` for the padding edge).
    abs_lines: Vec<(u32, [Option<i32>; 4])>,
    /// Each absolute child's area, its containing block: x, y, width and
    /// height from the padding box.
    pub abs: Vec<(u32, [f32; 4])>,
}

fn gap(g: Option<Lp>, base: f32) -> f32 {
    g.map_or(0.0, |g| if base.is_nan() { g.px } else { g.of(base) })
}

/// Places the items of grid `b`, given the sizes that decide auto
/// repeats.
/// `pct_h` is the containing block's height, for percentage `min-height`
/// and `max-height`, or NaN. `bp` is the grid's padding and borders across
/// and down, to turn border-box limits into content sizes, if known.
fn place(
    cx: &Cx,
    b: u32,
    [w, h]: [f32; 2],
    pct_h: f32,
    bp: Option<[f32; 2]>,
    sub: Option<Subgrid>,
) -> (Vec<Area>, Vec<Def>, Vec<Def>, Abs) {
    let s = cx.style(b);
    // Else the fixed parts of them.
    let bp = bp.unwrap_or_else(|| {
        [[1, 3], [0, 2]].map(|[i, j]| s.padding[i].px + s.padding[j].px + s.border[i] + s.border[j])
    });
    let cols_t = Template::new(
        s.grid_columns.as_ref(),
        s.grid_auto_columns.as_ref(),
        s.grid_areas.as_ref(),
        2,
        repeat_room(s.border_box, w, [s.max_width, s.min_width], bp[0], f32::NAN),
        gap(s.column_gap, w),
        sub.as_ref()
            .and_then(|s| s.cols.as_ref())
            .map_or(0, |c| c.len() as u32),
    );
    let rows_t = Template::new(
        s.grid_rows.as_ref(),
        s.grid_auto_rows.as_ref(),
        s.grid_areas.as_ref(),
        0,
        repeat_room(s.border_box, h, [s.max_height, s.min_height], bp[1], pct_h),
        gap(s.row_gap, h),
        sub.as_ref().map_or(0, |s| s.rows),
    );
    let mut kids = Vec::new();
    cx.kids(b, false, &mut kids);
    kids.sort_by_key(|&c| cx.style(c).order);
    let column_flow = matches!(
        s.grid_auto_flow,
        kw::grid_auto_flow::COLUMN | kw::grid_auto_flow::COLUMN_DENSE
    );
    let dense = matches!(
        s.grid_auto_flow,
        kw::grid_auto_flow::DENSE | kw::grid_auto_flow::COLUMN_DENSE
    );
    // (row, rows, col, cols) with unknown starts as None.
    let mut want: Vec<(Option<i32>, i32, Option<i32>, i32)> = kids
        .iter()
        .map(|&c| {
            let l = &cx.style(c).grid_lines;
            let (r, rs) = resolve(&rows_t, grid_line(&l[0]), grid_line(&l[1]));
            let (c, cs) = resolve(&cols_t, grid_line(&l[2]), grid_line(&l[3]));
            (r, rs, c, cs)
        })
        .collect();
    // Lines before the explicit grid push everything along.
    let row_shift = -want.iter().filter_map(|w| w.0).min().unwrap_or(0).min(0);
    let col_shift = -want.iter().filter_map(|w| w.2).min().unwrap_or(0).min(0);
    for w in &mut want {
        w.0 = w.0.map(|r| r + row_shift);
        w.2 = w.2.map(|c| c + col_shift);
    }
    // Work in (major, minor): rows then columns for row flow.
    let flip = |w: (Option<i32>, i32, Option<i32>, i32)| {
        if column_flow { (w.2, w.3, w.0, w.1) } else { w }
    };
    let mut minor_count = if column_flow {
        rows_t.defs.len() as i32 + row_shift
    } else {
        cols_t.defs.len() as i32 + col_shift
    };
    for w in &want {
        let (_, _, mi, ms) = flip(*w);
        minor_count = minor_count.max(mi.unwrap_or(0) + ms).max(ms);
    }
    let minor_count = minor_count.max(1) as usize;
    let mut used: Vec<Vec<bool>> = Vec::new();
    let fits = |used: &Vec<Vec<bool>>, ma: i32, ms: i32, mi: i32, mis: i32| {
        (ma..ma + ms).all(|r| {
            (mi..mi + mis).all(|c| {
                used.get(r as usize)
                    .is_none_or(|row| !row.get(c as usize).copied().unwrap_or(false))
            })
        })
    };
    let mark = |used: &mut Vec<Vec<bool>>, ma: i32, ms: i32, mi: i32, mis: i32| {
        for r in ma..ma + ms {
            while used.len() <= r as usize {
                used.push(Vec::new());
            }
            let row = &mut used[r as usize];
            for c in mi..mi + mis {
                if row.len() <= c as usize {
                    row.resize(c as usize + 1, false);
                }
                row[c as usize] = true;
            }
        }
    };
    let mut placed: Vec<Option<(i32, i32, i32, i32)>> = vec![None; want.len()];
    // Items fixed on both axes first, then those fixed on the major axis.
    for (i, w) in want.iter().enumerate() {
        let (ma, ms, mi, mis) = flip(*w);
        if let (Some(ma), Some(mi)) = (ma, mi) {
            mark(&mut used, ma, ms, mi, mis);
            placed[i] = Some((ma, ms, mi, mis));
        }
    }
    let mut cursors: Vec<i32> = Vec::new();
    for (i, w) in want.iter().enumerate() {
        let (ma, ms, mi, mis) = flip(*w);
        if let (Some(ma), None) = (ma, mi) {
            let start = if dense {
                0
            } else {
                cursors.get(ma as usize).copied().unwrap_or(0)
            };
            let mut c = start;
            while !fits(&used, ma, ms, c, mis) {
                c += 1;
            }
            mark(&mut used, ma, ms, c, mis);
            if cursors.len() <= ma as usize {
                cursors.resize(ma as usize + 1, 0);
            }
            cursors[ma as usize] = c + mis;
            placed[i] = Some((ma, ms, c, mis));
        }
    }
    // Items placed on their row (or column) above widen the grid too.
    let minor_count = placed
        .iter()
        .flatten()
        .fold(minor_count, |n, p| n.max((p.2 + p.3) as usize));
    let (mut cur_ma, mut cur_mi) = (0i32, 0i32);
    for (i, w) in want.iter().enumerate() {
        if placed[i].is_some() {
            continue;
        }
        let (_, ms, mi, mis) = flip(*w);
        if dense {
            (cur_ma, cur_mi) = (0, 0);
        }
        match mi {
            Some(mi) => {
                if mi < cur_mi {
                    cur_ma += 1;
                }
                while !fits(&used, cur_ma, ms, mi, mis) {
                    cur_ma += 1;
                }
                cur_mi = mi;
                mark(&mut used, cur_ma, ms, mi, mis);
                placed[i] = Some((cur_ma, ms, mi, mis));
            }
            None => {
                let mis = mis.min(minor_count as i32);
                loop {
                    if cur_mi + mis > minor_count as i32 {
                        cur_mi = 0;
                        cur_ma += 1;
                    }
                    if fits(&used, cur_ma, ms, cur_mi, mis) {
                        break;
                    }
                    cur_mi += 1;
                }
                mark(&mut used, cur_ma, ms, cur_mi, mis);
                placed[i] = Some((cur_ma, ms, cur_mi, mis));
                cur_mi += mis;
            }
        }
    }
    let areas: Vec<Area> = kids
        .iter()
        .zip(placed)
        .map(|(&c, p)| {
            let (ma, ms, mi, mis) = p.expect("every item is placed");
            let (r, rs, co, cs) = if column_flow {
                (mi, mis, ma, ms)
            } else {
                (ma, ms, mi, mis)
            };
            Area {
                item: c,
                row: r as u32,
                rows: rs as u32,
                col: co as u32,
                cols: cs as u32,
            }
        })
        .collect();
    let rows = areas
        .iter()
        .map(|a| a.row + a.rows)
        .max()
        .unwrap_or(0)
        .max(rows_t.defs.len() as u32 + row_shift as u32);
    let cols = areas
        .iter()
        .map(|a| a.col + a.cols)
        .max()
        .unwrap_or(0)
        .max(cols_t.defs.len() as u32 + col_shift as u32);
    // `auto-fit` tracks no item spans collapse.
    let defs = |t: &Template, n: u32, shift: i32, spans: &dyn Fn(&Area) -> (u32, u32)| {
        (0..n as i32)
            .map(|i| {
                let k = i - shift;
                let fit = k >= 0 && t.auto_fit.get(k as usize).copied().unwrap_or(false);
                let used = || {
                    areas.iter().any(|a| {
                        let (at, span) = spans(a);
                        (at..at + span).contains(&(i as u32))
                    })
                };
                match fit && !used() {
                    true => Def {
                        min: Br::Fixed(Lp::px(0.0)),
                        max: Br::Fixed(Lp::px(0.0)),
                        fit: None,
                        gone: true,
                    },
                    false => t.def(k),
                }
            })
            .collect()
    };
    let row_defs = defs(&rows_t, rows, row_shift, &|a| (a.row, a.rows));
    let col_defs = defs(&cols_t, cols, col_shift, &|a| (a.col, a.cols));
    // Absolute children take no part in placement, and lines outside the
    // grid count as its padding edges.
    let inside = |l: Option<i32>, shift: i32, n: u32| {
        l.map(|l| l + shift).filter(|&l| l >= 0 && l <= n as i32)
    };
    let abs = cx
        .boxes
        .children(b)
        .filter(|&c| cx.has(c, ABS))
        .map(|c| {
            let l = &cx.style(c).grid_lines;
            let [r0, r1] = abs_lines(&rows_t, grid_line(&l[0]), grid_line(&l[1]));
            let [c0, c1] = abs_lines(&cols_t, grid_line(&l[2]), grid_line(&l[3]));
            let r = |l| inside(l, row_shift, rows);
            let c_ = |l| inside(l, col_shift, cols);
            (c, [r(r0), r(r1), c_(c0), c_(c1)])
        })
        .collect();
    (areas, row_defs, col_defs, abs)
}

type Abs = Vec<(u32, [Option<i32>; 4])>;

/// Where line `l` is along an axis whose tracks are `at`, from the
/// padding box, as the start or `end` of an area. `None` is the padding
/// box's own edge; `padding` is the padding before the content box and
/// `size` the padding box's length.
fn line_at(at: &[[f32; 2]], l: Option<i32>, end: bool, padding: f32, size: f32) -> f32 {
    let Some(l) = l else {
        return if end { size } else { 0.0 };
    };
    let l = l as usize;
    padding
        + match (end, at.get(l), l.checked_sub(1).and_then(|p| at.get(p))) {
            (true, _, Some(t)) => t[1],
            (false, Some(t), _) => t[0],
            (_, None, Some(t)) => t[1],
            (_, Some(t), None) => t[0],
            (_, None, None) => 0.0,
        }
}

/// What an item asks of the tracks it spans: where, and its min-content
/// and max-content sizes (margin box).
struct Ask {
    at: u32,
    span: u32,
    /// The item's minimum contribution, for tracks with an `auto` minimum.
    least: f32,
    /// Its min-content and max-content contributions.
    min: f32,
    max: f32,
    /// It scrolls along the axis and its minimum is `auto`: under a
    /// min-content constraint it asks only its minimum contribution, as
    /// in Chrome.
    scrolls: bool,
}

/// What each item asks of the columns it spans. `base` is the width
/// percentages are of (NaN if not known). A subgrid asks what its own items
/// do, each of the columns it is in, with the subgrid's edges for those next
/// to them (CSS Grid 2, section 9).
fn col_asks(cx: &Cx, v: &View, areas: &[Area], defs: &[Def], gap: f32, base: f32) -> Vec<Ask> {
    let mut out = Vec::with_capacity(areas.len());
    for a in areas {
        let is_sub = |axis: &Option<Arc<Grid>>| matches!(axis.as_deref(), Some(Grid::Subgrid));
        let s = cx.style(a.item);
        if cx.kind(a.item) == Kind::Grid && is_sub(&s.grid_columns) {
            let sub = Subgrid {
                cols: Some(vec![[0.0; 2]; a.cols as usize]),
                rows: if is_sub(&s.grid_rows) { a.rows } else { 0 },
            };
            let (inner, ..) = place(cx, a.item, [f32::NAN; 2], f32::NAN, None, Some(sub));
            // Items past its edges, in tracks a subgrid does not have.
            let held = inner.iter().filter(|i| i.col + i.cols <= a.cols);
            let held: Vec<Area> = held.copied().collect();
            if !held.is_empty() {
                let own = &defs[a.col as usize..(a.col + a.cols) as usize];
                let first = out.len();
                out.extend(col_asks(cx, v, &held, own, gap, base));
                let px = |lp: Option<Lp>| lp.map_or(0.0, |l| l.px);
                let edge = |i: usize| px(s.margin[i]) + s.border[i] + s.padding[i].px;
                let gaps = gap_change(
                    s.column_gap,
                    cx.style(cx.boxes.get(a.item).parent).column_gap,
                );
                for ask in &mut out[first..] {
                    widen(ask, a.cols, [edge(3), edge(1)], gaps);
                    ask.at += a.col;
                }
                continue;
            }
        }
        let min = contribution(cx, v, a.item, false);
        out.push(Ask {
            at: a.col,
            span: a.cols,
            least: least(cx, a.item, 0, min, room_of(defs, a.col, a.cols, gap, base)),
            min,
            max: contribution(cx, v, a.item, true),
            scrolls: scrolls_with_auto_min(cx, a.item, 0),
        });
    }
    out
}

/// Adds to what an item of a subgrid across `n` tracks asks of them, counted
/// from the subgrid's first: the subgrid's `edges` where the item is next to
/// them, else half of the difference in gaps.
fn widen(ask: &mut Ask, n: u32, edges: [f32; 2], gaps: f32) {
    let start = if ask.at == 0 { edges[0] } else { gaps / 2.0 };
    let end = match ask.at + ask.span == n {
        true => edges[1],
        false => gaps / 2.0,
    };
    for size in [&mut ask.least, &mut ask.min, &mut ask.max] {
        *size += start + end;
    }
}

fn scrolls_with_auto_min(cx: &Cx, item: u32, axis: usize) -> bool {
    let s = cx.style(item);
    let min = [s.min_width, s.min_height][axis];
    s.scrolls[axis] && min == Size::Auto
}

/// What the tracks `at..at + span` allow an item's automatic minimum: the
/// most the area can be when every track has a fixed most (`Some`), no
/// limit (`None`), or nothing (`Some(NEG_INFINITY)`) when the item spans
/// a flexible track and others (CSS Grid 6.6).
fn room_of(defs: &[Def], at: u32, span: u32, gap: f32, base: f32) -> Option<f32> {
    let spanned = &defs[at as usize..(at + span) as usize];
    if span > 1 && spanned.iter().any(|d| matches!(d.max, Br::Fr(_))) {
        return Some(f32::NEG_INFINITY);
    }
    spanned
        .iter()
        .try_fold(gap * (span - 1) as f32, |sum, d| match d.max {
            Br::Fixed(lp) if !(lp.has_pct() && base.is_nan()) => Some(sum + lp.of(base)),
            _ => None,
        })
}

/// An item's minimum contribution along `axis` (0 across, 1 down; CSS
/// Grid 6.6 and 11.5): its margin box at its `min-width` (or
/// `min-height`). An `auto` minimum is its content size, held to the
/// `room` its area allows; it is 0 for a box that scrolls along the
/// axis. An item with a fixed or content size gives its usual
/// contribution, `min`.
fn least(cx: &Cx, item: u32, axis: usize, min: f32, room: Option<f32>) -> f32 {
    let s = cx.style(item);
    let (size, min_size) = match axis {
        0 => (s.width, s.min_width),
        _ => (s.height, s.min_height),
    };
    // Only a size that is `auto` or depends on the area works this way.
    if !matches!(size, Size::Auto | Size::Stretch) && !matches!(size, Size::Lp(lp) if lp.has_pct())
    {
        return min;
    }
    let [a, b] = if axis == 0 { [1, 3] } else { [0, 2] };
    let fixed = |lp: Option<Lp>| lp.map_or(0.0, |l| l.px);
    let bp = s.padding[a].px + s.padding[b].px + s.border[a] + s.border[b];
    let outside = bp + fixed(s.margin[a]) + fixed(s.margin[b]);
    // A percentage is of the area, which is not known yet, so counts as 0.
    let content = match min_size {
        Size::Lp(lp) => match s.border_box {
            true => lp.px - bp,
            false => lp.px,
        },
        Size::Auto if s.scrolls[axis] => 0.0,
        Size::Auto => room.map_or(min, |r| min.min(r)) - outside,
        _ => return min,
    };
    content.max(0.0) + outside
}

/// The kind of room the tracks are sized in.
#[derive(Clone, Copy, PartialEq)]
enum Room {
    MinContent,
    MaxContent,
    Definite(f32),
}

/// Sizes one axis's tracks (CSS Grid 12.3-12.7, simplified for items
/// spanning several tracks).
fn size_tracks(defs: &[Def], asks: &[Ask], room: Room, gap: f32, stretch: bool) -> Vec<f32> {
    let n = defs.len();
    let pct_base = match room {
        Room::Definite(w) => w,
        _ => f32::NAN,
    };
    let fixed = |lp: Lp| {
        if pct_base.is_nan() && lp.has_pct() {
            None
        } else {
            Some(lp.of(pct_base))
        }
    };
    let mut base = vec![0.0f32; n];
    let mut limit = vec![f32::INFINITY; n];
    for (i, d) in defs.iter().enumerate() {
        if let Br::Fixed(lp) = d.min {
            base[i] = fixed(lp).unwrap_or(0.0);
        }
        if let Br::Fixed(lp) = d.max {
            limit[i] = fixed(lp).unwrap_or(f32::INFINITY);
        }
    }
    let flexible = |i: usize| matches!(defs[i].max, Br::Fr(_));
    let intrinsic_min = |i: usize| !matches!(defs[i].min, Br::Fixed(lp) if fixed(lp).is_some());
    let intrinsic_max =
        |i: usize| !matches!(defs[i].max, Br::Fixed(lp) if fixed(lp).is_some()) && !flexible(i);
    // Asked-for sizes, by span so smaller spans come first.
    let mut order: Vec<usize> = (0..asks.len()).collect();
    order.sort_by_key(|&k| asks[k].span);
    let mut grown = vec![f32::NEG_INFINITY; n];
    for &k in &order {
        let a = &asks[k];
        let span = a.at as usize..(a.at + a.span) as usize;
        let crosses_flex = span.clone().any(flexible);
        if a.span > 1 && crosses_flex {
            continue;
        }
        let gaps = gap * (a.span - 1) as f32;
        let min_ask = match room {
            Room::MaxContent => a.max,
            _ => a.min,
        };
        // The minimums: first every track with a content-sized minimum
        // grows to fit the item's least size, then those whose minimum is
        // `max-content` grow on to fit its max-content size (CSS Grid
        // 12.5, step 3).
        let cap = |grown: &[f32], i: usize| match grown[i] > f32::NEG_INFINITY {
            true => grown[i],
            false => limit[i],
        };
        let targets: Vec<usize> = span.clone().filter(|&i| intrinsic_min(i)).collect();
        let want = targets
            .iter()
            .map(|&i| {
                // A percentage of a size that is not known yet acts as
                // `auto` (CSS Grid 7.2.1).
                let auto = match defs[i].min {
                    Br::Auto => true,
                    Br::Fixed(lp) => fixed(lp).is_none(),
                    _ => false,
                };
                match room {
                    _ if !auto => min_ask,
                    Room::Definite(_) => a.least,
                    // A box that scrolls asks no more than its minimum
                    // contribution of a min-content size.
                    Room::MinContent if a.scrolls => a.least,
                    // Under a content constraint, the item's content size
                    // held to a fixed most, but never below its minimum
                    // contribution.
                    _ if a.span == 1 => min_ask.min(limit[i]).max(a.least),
                    _ => min_ask,
                }
            })
            .fold(f32::NEG_INFINITY, f32::max);
        let most: Vec<usize> = span
            .clone()
            .filter(|&i| defs[i].min == Br::MaxContent)
            .collect();
        for (targets, want) in [(targets, want), (most, a.max)] {
            let have: f32 = span.clone().map(|i| base[i]).sum::<f32>() + gaps;
            if targets.is_empty() || want <= have {
                continue;
            }
            // Up to each track's growth limit so far first (one no item has
            // sized yet has none), then past it, equally.
            let rest = grow_to_caps(&mut base, &targets, want - have, |i| cap(&grown, i));
            for &i in &targets {
                base[i] += rest / targets.len() as f32;
            }
        }
        // The maximums: first every content-sized track's growth limit
        // grows to fit the item's min-content size, then those that may
        // grow to max-content (`auto`, `max-content`, `fit-content()`) grow
        // on to fit its max-content size.
        let targets: Vec<usize> = span.clone().filter(|&i| intrinsic_max(i)).collect();
        let most: Vec<usize> = targets
            .iter()
            .copied()
            .filter(|&i| defs[i].max != Br::MinContent)
            .collect();
        for (pass, targets) in [targets, most].into_iter().enumerate() {
            if targets.is_empty() {
                continue;
            }
            let now = |grown: &[f32], i: usize| match grown[i] > f32::NEG_INFINITY {
                true => grown[i],
                false => base[i],
            };
            let have: f32 = span
                .clone()
                .map(
                    |i| match grown[i] > f32::NEG_INFINITY || !limit[i].is_finite() {
                        true => now(&grown, i),
                        false => limit[i],
                    },
                )
                .sum::<f32>()
                + gaps;
            for &i in &targets {
                let want = match (pass, defs[i].fit) {
                    (0, _) => a.min,
                    (_, Some(lp)) => a.max.min(fixed(lp).unwrap_or(a.max)).max(a.min),
                    _ => a.max,
                };
                let add = ((want - have) / targets.len() as f32).max(0.0);
                grown[i] = grown[i].max(now(&grown, i) + add);
            }
        }
    }
    for i in 0..n {
        if intrinsic_max(i) {
            limit[i] = if grown[i] > f32::NEG_INFINITY {
                grown[i]
            } else {
                base[i]
            };
        }
        if limit[i] < base[i] {
            limit[i] = base[i];
        }
    }
    // Items crossing flexible tracks raise their minimums.
    for a in asks {
        let span = a.at as usize..(a.at + a.span) as usize;
        let flex: Vec<usize> = span
            .clone()
            .filter(|&i| flexible(i) && intrinsic_min(i))
            .collect();
        if flex.is_empty() {
            continue;
        }
        let ask = match room {
            Room::MaxContent => a.max,
            Room::MinContent => a.min,
            Room::Definite(_) => a.least,
        };
        let have: f32 = span.map(|i| base[i]).sum::<f32>() + gap * (a.span - 1) as f32;
        if ask > have {
            // By their flex factors, as `1fr 2fr` share in that ratio.
            let fr = |i: usize| match defs[i].max {
                Br::Fr(f) => f,
                _ => 0.0,
            };
            let sum: f32 = flex.iter().map(|&i| fr(i)).sum();
            for &i in &flex {
                base[i] += (ask - have)
                    * if sum > 0.0 {
                        fr(i) / sum
                    } else {
                        1.0 / flex.len() as f32
                    };
            }
        }
    }
    // Collapsed tracks take their gaps with them.
    let shown = defs.iter().filter(|d| !d.gone).count();
    let gaps = gap * shown.saturating_sub(1) as f32;
    // Grow tracks towards their limits.
    match room {
        Room::Definite(avail) => {
            let mut free = avail - base.iter().sum::<f32>() - gaps;
            while free > 0.001 {
                let growing: Vec<usize> = (0..n)
                    .filter(|&i| !flexible(i) && limit[i] > base[i] + 0.001)
                    .collect();
                if growing.is_empty() {
                    break;
                }
                let share = free / growing.len() as f32;
                for &i in &growing {
                    let add = share.min(limit[i] - base[i]);
                    base[i] += add;
                    free -= add;
                }
            }
        }
        Room::MaxContent => {
            for i in 0..n {
                if !flexible(i) && limit[i].is_finite() {
                    base[i] = limit[i];
                }
            }
        }
        Room::MinContent => {}
    }
    // Flexible tracks.
    let frs: Vec<usize> = (0..n).filter(|&i| flexible(i)).collect();
    if !frs.is_empty() {
        let fr = |i: usize| match defs[i].max {
            Br::Fr(f) => f,
            _ => 0.0,
        };
        let size = match room {
            Room::Definite(avail) => {
                let mut inflexible = vec![false; n];
                loop {
                    let left = avail
                        - gaps
                        - (0..n)
                            .filter(|&i| !flexible(i) || inflexible[i])
                            .map(|i| base[i])
                            .sum::<f32>();
                    let sum: f32 = frs
                        .iter()
                        .filter(|&&i| !inflexible[i])
                        .map(|&i| fr(i))
                        .sum::<f32>();
                    let unit = left.max(0.0) / sum.max(1.0);
                    let mut changed = false;
                    for &i in &frs {
                        if !inflexible[i] && base[i] > unit * fr(i) {
                            inflexible[i] = true;
                            changed = true;
                        }
                    }
                    if !changed || frs.iter().all(|&i| inflexible[i]) {
                        break unit;
                    }
                }
            }
            // Under a min-content constraint flexible tracks stay at their
            // minimums (CSS Grid 12.7).
            Room::MinContent => 0.0,
            Room::MaxContent => {
                let mut unit = 0.0f32;
                // A track's own size asks base / factor, with factors below
                // 1 counting as 1 (CSS Grid 12.7.1).
                for &i in &frs {
                    unit = unit.max(base[i] / fr(i).max(1.0));
                }
                for a in asks {
                    let span = a.at as usize..(a.at + a.span) as usize;
                    let sum: f32 = span.clone().map(fr).sum();
                    if sum <= 0.0 {
                        continue;
                    }
                    let rest: f32 = span.filter(|&i| !flexible(i)).map(|i| base[i]).sum::<f32>()
                        + gap * (a.span - 1) as f32;
                    unit = unit.max((a.max - rest) / sum.max(1.0));
                }
                unit
            }
        };
        for &i in &frs {
            base[i] = base[i].max(size * fr(i));
        }
    }
    // `auto` tracks stretch into what is left.
    if let (Room::Definite(avail), true) = (room, stretch) {
        let free = avail - base.iter().sum::<f32>() - gaps;
        let autos: Vec<usize> = (0..n).filter(|&i| defs[i].max == Br::Auto).collect();
        if free > 0.0 && !autos.is_empty() {
            for &i in &autos {
                base[i] += free / autos.len() as f32;
            }
        }
    }
    base
}

/// Where each track starts and ends, with free space spread by `align`.
/// The length of tracks with gaps between those not collapsed.
fn length(sizes: &[f32], defs: &[Def], gap: f32) -> f32 {
    let shown = defs.iter().filter(|d| !d.gone).count();
    sizes.iter().sum::<f32>() + gap * shown.saturating_sub(1) as f32
}

fn positions(sizes: &[f32], defs: &[Def], gap: f32, free: f32, align: Align) -> Vec<[f32; 2]> {
    let n = defs.iter().filter(|d| !d.gone).count() as f32;
    let (start, between) = match align {
        Align::End | Align::FlexEnd | Align::Right => (free, 0.0),
        Align::Center => (free / 2.0, 0.0),
        Align::SpaceBetween if n > 1.0 && free > 0.0 => (0.0, free / (n - 1.0)),
        Align::SpaceAround if free > 0.0 => (free / n / 2.0, free / n),
        Align::SpaceEvenly if free > 0.0 => (free / (n + 1.0), free / (n + 1.0)),
        _ => (0.0, 0.0),
    };
    let mut x = start;
    let mut first = true;
    sizes
        .iter()
        .zip(defs)
        .map(|(s, d)| {
            if d.gone {
                return [x, x];
            }
            if !first {
                x += gap + between;
            }
            first = false;
            let track = [x, x + s];
            x += s;
            track
        })
        .collect()
}

/// The free room to align tracks in: with `safe` alignment, tracks that
/// overflow sit at the start instead (CSS Box Alignment 4.4).
fn safe(free: f32, safe: bool) -> f32 {
    if safe && free < 0.0 { 0.0 } else { free }
}

fn stretches(a: Align) -> bool {
    matches!(a, Align::Normal | Align::Stretch)
}

/// Whether `b` is a text field (an `<input>`, `<select>` or `<textarea>`),
/// which Chrome stretches in a grid area though it lays it out as a
/// replaced box.
fn text_field(cx: &Cx, b: u32) -> bool {
    cx.kind(b) == Kind::Replaced && cx.has(b, TEXT_SIZED)
}

/// Whether an item stretches to fill its area: `normal` acts as `start`
/// for one with an `aspect-ratio`, which keeps its own proportions.
fn fills(cx: &Cx, item: u32, a: Align) -> bool {
    a == Align::Stretch || (a == Align::Normal && crate::layout::box_ratio(cx, item).is_none())
}

/// Shares `extra` equally among `tracks`, none past its `cap`, and
/// returns what is left once every one is at its cap.
fn grow_to_caps(base: &mut [f32], tracks: &[usize], extra: f32, cap: impl Fn(usize) -> f32) -> f32 {
    let mut left = extra.max(0.0);
    let mut open: Vec<usize> = tracks
        .iter()
        .copied()
        .filter(|&i| cap(i) > base[i])
        .collect();
    while left > 0.001 && !open.is_empty() {
        let share = left / open.len() as f32;
        open.retain(|&i| {
            let add = share.min(cap(i) - base[i]);
            base[i] += add;
            left -= add;
            cap(i) > base[i] + 0.001
        });
    }
    left
}

/// The width or height an area spans.
fn span_size(at: &[[f32; 2]], start: u32, n: u32) -> f32 {
    let (first, last) = (start as usize, (start + n) as usize - 1);
    match (at.get(first), at.get(last.min(at.len().saturating_sub(1)))) {
        (Some(a), Some(b)) => b[1] - a[0],
        _ => 0.0,
    }
}

/// What a grid takes from its parent grid on the axes that are `subgrid`:
/// the columns its area spans, from its own content box, and how many
/// rows it spans (0 when its rows are its own).
#[derive(Clone)]
struct Subgrid {
    cols: Option<Vec<[f32; 2]>>,
    rows: u32,
}

fn subgrid(cx: &Cx, v: &View, b: u32) -> Option<Subgrid> {
    let s = cx.style(b);
    let cols = matches!(s.grid_columns.as_deref(), Some(Grid::Subgrid));
    let rows = has_subgrid_rows(cx, b);
    if !cols && !rows {
        return None;
    }
    let parent = cx.boxes.get(b).parent;
    let Some(Extra::Grid(d)) = v.get(parent).extra.as_deref() else {
        return None;
    };
    let a = d.areas.iter().find(|a| a.item == b)?;
    let gaps = gap_change(s.column_gap, cx.style(parent).column_gap);
    let cols = match cols {
        true => Some(taken(&d.col_at, a.col, a.cols, edges(v, b, 0), gaps)?),
        false => None,
    };
    let rows = if rows { a.rows } else { 0 };
    Some(Subgrid { cols, rows })
}

fn has_subgrid_rows(cx: &Cx, b: u32) -> bool {
    cx.kind(b) == Kind::Grid && matches!(cx.style(b).grid_rows.as_deref(), Some(Grid::Subgrid))
}

/// `b`'s margin, border and padding at the start and end of its columns
/// (axis 0) or rows (1).
fn edges(v: &View, b: u32, axis: usize) -> [f32; 2] {
    let o = v.get(b);
    [[3, 1], [0, 2]][axis].map(|i| o.margin[i] + o.border[i] + o.padding[i])
}

/// How much wider a subgrid's gap is than its parent's; `normal` takes the
/// parent's.
fn gap_change(own: Option<Lp>, parent: Option<Lp>) -> f32 {
    own.map_or(0.0, |g| g.px - gap(parent, f32::NAN))
}

/// The `n` tracks of `at` from `first` on, as a subgrid sees them: from its
/// content box, the outer two cut short by its `edges`, and half of the
/// difference in gaps taken from each side of an inner line (CSS Grid 2,
/// section 9).
fn taken(at: &[[f32; 2]], first: u32, n: u32, edges: [f32; 2], gaps: f32) -> Option<Vec<[f32; 2]>> {
    let tracks = at.get(first as usize..(first + n) as usize)?;
    let start = tracks.first()?[0] + edges[0];
    let mut own: Vec<[f32; 2]> = tracks
        .iter()
        .map(|[a, b]| [a - start + gaps / 2.0, b - start - gaps / 2.0])
        .collect();
    own[0][0] = 0.0;
    own[n as usize - 1][1] = tracks[n as usize - 1][1] - edges[1] - start;
    Some(own)
}

/// What the items of `b`, a subgrid across `rows` rows from `at` on, ask of
/// those rows, which its parent sizes: each its own height, with the
/// subgrid's edges for those next to them.
fn subgrid_asks(cx: &Cx, v: &View, b: u32, at: u32, rows: u32, out: &mut Vec<Ask>) {
    let Some(Extra::Grid(d)) = v.get(b).extra.as_deref() else {
        return;
    };
    let gaps = gap_change(
        cx.style(b).row_gap,
        cx.style(cx.boxes.get(b).parent).row_gap,
    );
    for a in &d.areas {
        let row = a.row.min(rows - 1);
        let span = a.rows.min(rows - row);
        let first = out.len();
        match has_subgrid_rows(cx, a.item) {
            true => subgrid_asks(cx, v, a.item, row, span, out),
            false => {
                let h = v.get(a.item).outer_h();
                out.push(Ask {
                    at: row,
                    span,
                    least: h,
                    min: h,
                    max: h,
                    scrolls: false,
                });
            }
        }
        for ask in &mut out[first..] {
            widen(ask, rows, edges(v, b, 1), gaps);
            ask.at += at;
        }
    }
}

/// Step 1: places the items and sizes the columns at their narrowest and
/// widest.
pub fn intrinsic(cx: &Cx, v: &mut View, b: u32) -> (f32, f32) {
    let s = cx.style(b);
    let (areas, _, cols, _) = place(cx, b, [f32::NAN; 2], f32::NAN, None, None);
    let g = gap(s.column_gap, f32::NAN);
    let asks = col_asks(cx, v, &areas, &cols, g, f32::NAN);
    let gaps = g * cols.iter().filter(|d| !d.gone).count().saturating_sub(1) as f32;
    let min: f32 = size_tracks(&cols, &asks, Room::MinContent, g, false)
        .iter()
        .sum::<f32>()
        + gaps;
    let max: f32 = size_tracks(&cols, &asks, Room::MaxContent, g, false)
        .iter()
        .sum::<f32>()
        + gaps;
    (min, max)
}

pub(crate) fn self_align(container: Align, item: Align) -> Align {
    match (item, container) {
        (Align::Auto, Align::Legacy) => Align::Normal,
        (Align::Auto, c) => c,
        (a, _) => a,
    }
}

/// An item's `justify-self`, with `self-start` and `self-end`, which follow
/// the item's own direction, swapped when it runs the other way from the grid.
fn justify_self(s: &BoxStyle, st: &BoxStyle) -> Align {
    let js = self_align(s.justify_items, st.justify_self);
    let says_self = match st.justify_self {
        Align::Auto => s.unsafe_align & SELF_JUSTIFY_ITEMS != 0,
        _ => st.unsafe_align & SELF_JUSTIFY_SELF != 0,
    };
    match js {
        Align::Start if says_self && st.rtl != s.rtl => Align::End,
        Align::End if says_self && st.rtl != s.rtl => Align::Start,
        other => other,
    }
}

/// Whether an item's self-alignment says `safe`: by its own `*-self`
/// (`own`, with flag `own_bit`), or by the grid's `*-items` when that is `auto`.
fn safe_self(s: &BoxStyle, st: &BoxStyle, own: Align, items_bit: u16, own_bit: u16) -> bool {
    match own {
        Align::Auto => s.unsafe_align & items_bit != 0,
        _ => st.unsafe_align & own_bit != 0,
    }
}

/// Step 2: places the items, sizes the columns and sets item widths.
pub fn size_children(cx: &Cx, v: &mut View, b: u32) {
    let s = cx.style(b);
    let out = v.get(b);
    let cbw = out.content_w();
    let cbh = definite_height(cx, v, b).unwrap_or(f32::NAN);
    let sub = subgrid(cx, v, b);
    let (areas, row_defs, col_defs, abs_lines) =
        place(cx, b, [cbw, cbh], out.avail_h, Some(out.bp()), sub.clone());

    let g = gap(s.column_gap, cbw);
    let asks = col_asks(cx, v, &areas, &col_defs, g, cbw);
    let sizes = size_tracks(
        &col_defs,
        &asks,
        Room::Definite(cbw),
        g,
        stretches(s.justify_content),
    );
    let used = length(&sizes, &col_defs, g);
    let free = safe(cbw - used, s.unsafe_align & SAFE_JUSTIFY_CONTENT != 0);
    // Columns run from the inline start, so in right-to-left text `left`
    // is their end and `right` their start.
    let justify = match (s.justify_content, s.rtl) {
        (Align::Left, true) => Align::End,
        (Align::Right, true) => Align::Start,
        (a, _) => a,
    };
    let col_at = match sub.and_then(|s| s.cols) {
        Some(at) => at,
        None => positions(&sizes, &col_defs, g, free, justify),
    };
    for a in &areas {
        let w = span_size(&col_at, a.col, a.cols);
        let st = cx.style(a.item);
        let js = self_align(s.justify_items, st.justify_self);
        // Auto margins take the free room, so the item keeps its own width.
        let auto_h = st.margin[1].is_none() || st.margin[3].is_none();
        let field = text_field(cx, a.item);
        let fill = stretches(js) && !auto_h && (cx.kind(a.item) != Kind::Replaced || field);
        set_width(
            cx,
            v,
            a.item,
            w,
            f32::NAN,
            if fill { Fit::Fill } else { Fit::Shrink(w) },
        );
        // A text field stretches across its area as a block would.
        // Filling put the room it left into its end margin, which goes
        // back to the one it sets.
        if fill && field && st.width == Size::Auto {
            let margin = crate::layout::sides(cx, a.item, w).0;
            let bp = v.get(a.item).bp()[0];
            let content = (w - margin[1] - margin[3] - bp).max(0.0);
            let content = clamp_width(cx, v, a.item, content, w, bp);
            let o = v.set(a.item);
            o.w = content + bp;
            o.margin = margin;
        }
        v.set(a.item).fixed_h = f32::NAN;
    }
    let data = GridData {
        areas,
        col_at,
        row_at: Vec::new(),
        given: None,
        row_defs,
        abs_lines,
        abs: Vec::new(),
    };
    v.set(b).extra = Some(Arc::new(Extra::Grid(data)));
}

/// Step 3: sizes the rows, stretches and places the items.
pub fn finish(cx: &Cx, v: &mut View, b: u32) {
    let s = cx.style(b);
    let out = v.get(b).clone();
    let (x0, y0) = (out.content_x(), out.content_y());
    let cbw = out.content_w();
    let cbh = definite_height(cx, v, b).unwrap_or(f32::NAN);
    let Some(Extra::Grid(d)) = out.extra.as_deref() else {
        return;
    };
    let mut d = d.clone();
    let g = gap(s.row_gap, cbh);
    // Items aligned to their first baseline move down so the baselines in
    // a row line up; that shim counts toward the row's height.
    let first_baseline = |c: u32| {
        let o = v.get(c);
        o.margin[0] + if o.baseline.is_nan() { o.h } else { o.baseline }
    };
    let by_baseline = |c: u32| self_align(s.align_items, cx.style(c).align_self) == Align::Baseline;
    let mut row_baseline: Vec<f32> = Vec::new();
    for a in d.areas.iter().filter(|a| by_baseline(a.item)) {
        let r = a.row as usize;
        if row_baseline.len() <= r {
            row_baseline.resize(r + 1, f32::NAN);
        }
        row_baseline[r] = row_baseline[r].max(first_baseline(a.item));
    }
    // Items aligned to their last baseline likewise move up from the end
    // of their area, so the room below their last baselines matches.
    let below_last = |c: u32| {
        let o = v.get(c);
        let lb = if o.last_baseline.is_nan() {
            o.h
        } else {
            o.last_baseline
        };
        o.h - lb + o.margin[2]
    };
    let by_last = |c: u32| self_align(s.align_items, cx.style(c).align_self) == Align::LastBaseline;
    let mut row_below: Vec<f32> = Vec::new();
    for a in d.areas.iter().filter(|a| by_last(a.item)) {
        let r = (a.row + a.rows - 1) as usize;
        if row_below.len() <= r {
            row_below.resize(r + 1, f32::NAN);
        }
        row_below[r] = row_below[r].max(below_last(a.item));
    }
    let shim: Vec<f32> = d
        .areas
        .iter()
        .map(|a| match (by_baseline(a.item), by_last(a.item)) {
            (true, _) => row_baseline[a.row as usize] - first_baseline(a.item),
            (_, true) => row_below[(a.row + a.rows - 1) as usize] - below_last(a.item),
            _ => 0.0,
        })
        .collect();
    // A subgrid's items size the rows it spans, not the subgrid itself.
    let takes_rows = |c: u32| has_subgrid_rows(cx, c);
    let mut asks: Vec<Ask> = d
        .areas
        .iter()
        .zip(&shim)
        .filter(|(a, _)| !takes_rows(a.item))
        .map(|(a, shim)| {
            let h = v.get(a.item).outer_h() + shim;
            let room = room_of(&d.row_defs, a.row, a.rows, g, cbh);
            Ask {
                at: a.row,
                span: a.rows,
                least: least(cx, a.item, 1, h, room),
                min: h,
                max: h,
                scrolls: scrolls_with_auto_min(cx, a.item, 1),
            }
        })
        .collect();
    for a in d.areas.iter().filter(|a| takes_rows(a.item)) {
        subgrid_asks(cx, v, a.item, a.row, a.rows, &mut asks);
    }
    let room = if cbh.is_nan() {
        Room::MaxContent
    } else {
        Room::Definite(cbh)
    };
    let stretch = stretches(s.align_content);
    let mut sizes = size_tracks(&d.row_defs, &asks, room, g, stretch);
    let mut g = g;
    let used = length(&sizes, &d.row_defs, g);
    let h = used_height(cx, v, b, used);
    // With no set height, `min-height` or `max-height` can still leave
    // room to align the rows in, or too little.
    let mut free = if cbh.is_nan() {
        h - out.bp()[1] - used
    } else {
        cbh - used
    };
    // With an unknown height, percentage rows and gaps count as auto and
    // 0 to find the height, then take their share of it. Flexible rows that
    // would make the grid shorter than its `min-height` or taller than its
    // `max-height` share that height instead (CSS Grid 12.7.1).
    let pct = |br: Br| matches!(br, Br::Fixed(lp) if lp.has_pct());
    let pct_rows = d.row_defs.iter().any(|t| pct(t.min) || pct(t.max));
    let fr_rows = d.row_defs.iter().any(|t| matches!(t.max, Br::Fr(_)));
    let clamped = fr_rows && (h - out.bp()[1] - used).abs() > 0.01;
    if cbh.is_nan() && (pct_rows || clamped || s.row_gap.is_some_and(|g| g.has_pct())) {
        let content = h - out.bp()[1];
        g = gap(s.row_gap, content);
        sizes = size_tracks(&d.row_defs, &asks, Room::Definite(content), g, stretch);
        free = content - length(&sizes, &d.row_defs, g);
    }
    let free = safe(free, s.unsafe_align & SAFE_CONTENT != 0);
    let given = d.given.clone();
    d.row_at = given.unwrap_or_else(|| positions(&sizes, &d.row_defs, g, free, s.align_content));
    // The grid's own baseline comes from its first row: a baseline-aligned
    // item there if any, else the first item in grid order.
    let first_row = d
        .areas
        .iter()
        .enumerate()
        .filter(|(_, a)| a.row == 0)
        .min_by_key(|(_, a)| (!by_baseline(a.item), a.col))
        .map(|(i, _)| i);
    let mut baseline = f32::NAN;
    for (i, a) in d.areas.iter().enumerate() {
        let c = a.item;
        let st = cx.style(c);
        let area_w = span_size(&d.col_at, a.col, a.cols);
        let area_h = span_size(&d.row_at, a.row, a.rows);
        let al = self_align(s.align_items, st.align_self);
        // A subgrid fills its area, whatever its alignment, and is laid out
        // again on the rows it spans.
        if takes_rows(c) {
            let gaps = gap_change(st.row_gap, s.row_gap);
            let rows = taken(&d.row_at, a.row, a.rows, edges(v, c, 1), gaps);
            if let (Some(Extra::Grid(sub)), Some(rows)) = (v.get(c).extra.as_deref(), rows) {
                let mut sub = sub.clone();
                for item in &mut sub.areas {
                    item.row = item.row.min(a.rows - 1);
                    item.rows = item.rows.min(a.rows - item.row);
                }
                sub.given = Some(rows);
                let o = v.set(c);
                o.extra = Some(Arc::new(Extra::Grid(sub)));
                o.fixed_h = (area_h - o.margin[0] - o.margin[2]).max(0.0);
                finish(cx, v, c);
            }
        }
        // A percentage height is of the grid area, known only now.
        let pct = |size: Size| matches!(size, Size::Lp(lp) if lp.has_pct());
        if pct(st.height) || pct(st.min_height) || pct(st.max_height) {
            v.set(c).avail_h = area_h;
            layout_tree(cx, v, c);
        }
        let o = v.get(c).clone();
        let auto_v = st.margin[0].is_none() || st.margin[2].is_none();
        let stretchy = cx.kind(c) != Kind::Replaced || text_field(cx, c);
        if fills(cx, c, al) && st.height == Size::Auto && !auto_v && stretchy {
            let h = (area_h - o.margin[0] - o.margin[2] - o.bp()[1]).max(0.0);
            let h = clamp_height(cx, v, c, h, (o.h - o.bp()[1]).max(0.0)) + o.bp()[1];
            if (h - o.h).abs() > 0.001 || o.fixed_h.is_nan() {
                relayout(cx, v, c, o.w, h);
            }
        }
        let o = v.get(c).clone();
        let free_h = area_h - o.outer_h();
        // A `safe` item too tall for its area keeps to the start.
        let al = match free_h < 0.0 && safe_self(s, st, st.align_self, SAFE_ITEMS, SAFE_SELF) {
            true => Align::Start,
            false => al,
        };
        let dy = match (st.margin[0].is_none(), st.margin[2].is_none()) {
            (true, true) => free_h.max(0.0) / 2.0,
            (true, false) => free_h.max(0.0),
            (false, true) => 0.0,
            _ => match al {
                Align::End | Align::FlexEnd => free_h,
                Align::Center => free_h / 2.0,
                Align::Baseline => shim[i],
                Align::LastBaseline => free_h - shim[i],
                _ => 0.0,
            },
        };
        let free_w = area_w - o.outer_w();
        let js = match free_w < 0.0
            && safe_self(
                s,
                st,
                st.justify_self,
                SAFE_JUSTIFY_ITEMS,
                SAFE_JUSTIFY_SELF,
            ) {
            true => Align::Start,
            false => justify_self(s, st),
        };
        // How far from the area's start edge, which is its right edge in
        // right-to-left text.
        let from_start = match js {
            Align::End | Align::FlexEnd => free_w,
            Align::Center => free_w / 2.0,
            Align::Right if !s.rtl => free_w,
            Align::Left if s.rtl => free_w,
            _ => 0.0,
        };
        // Auto margins share the free room (never less than none).
        let dx = match (st.margin[3].is_none(), st.margin[1].is_none()) {
            (true, true) => free_w.max(0.0) / 2.0,
            (true, false) => free_w.max(0.0),
            (false, true) => 0.0,
            _ if s.rtl => free_w - from_start,
            _ => from_start,
        };
        let start = d.col_at.get(a.col as usize).map_or(0.0, |t| t[0]);
        let left = if s.rtl { cbw - start - area_w } else { start };
        let x = x0 + left + dx + o.margin[3];
        let y = y0 + d.row_at.get(a.row as usize).map_or(0.0, |t| t[0]) + dy + o.margin[0];
        if first_row == Some(i) {
            baseline = y + if o.baseline.is_nan() { o.h } else { o.baseline };
        }
        let w = v.set(c);
        w.x = x;
        w.y = y;
        w.lp = b;
    }
    let pad = v.get(b).padding;
    let padding_box = [
        out.w - out.border[1] - out.border[3],
        h - out.border[0] - out.border[2],
    ];
    d.abs = d
        .abs_lines
        .iter()
        .map(|&(c, [r0, r1, c0, c1])| {
            // Columns run from the start edge: the right one in
            // right-to-left text.
            let pad_start = if s.rtl { pad[1] } else { pad[3] };
            let size = padding_box[0];
            let x0 = line_at(&d.col_at, c0, false, pad_start, size);
            let x1 = line_at(&d.col_at, c1, true, pad_start, size);
            let [x0, x1] = if s.rtl {
                [size - x1, size - x0]
            } else {
                [x0, x1]
            };
            let y0 = line_at(&d.row_at, r0, false, pad[0], padding_box[1]);
            let y1 = line_at(&d.row_at, r1, true, pad[0], padding_box[1]);
            (c, [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)])
        })
        .collect();
    for c in cx.boxes.children(b) {
        if cx.has(c, ABS) {
            // An absolute child starts from the padding box's corner.
            let border = v.get(b).border;
            let o = v.set(c);
            o.static_pos = [border[3], border[0]];
            o.lp = b;
        }
    }
    let o = v.set(b);
    o.h = h;
    o.baseline = baseline;
    // Chrome gives a grid's first baseline as its last one too, which is
    // what a block around it, like an inline-block, lines up by.
    o.last_baseline = baseline;
    o.mt = Collapse::of(o.margin[0]);
    o.mb = Collapse::of(o.margin[2]);
    o.through = false;
    o.extra = Some(Arc::new(Extra::Grid(d)));
}
