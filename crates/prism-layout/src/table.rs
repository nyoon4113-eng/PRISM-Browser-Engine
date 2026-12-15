// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tables: cells in a grid of rows and columns.
//!
//! Step 1 builds the grid and measures each column at its narrowest and
//! widest; step 2 shares the table's width among the columns (CSS 2.1
//! 17.5.2, auto and fixed layout); step 3 works out the row heights, lines
//! the cells up by `vertical-align` and places rows and captions.
//!
//! Captions go inside the table box, above or below the grid. Collapsed
//! borders are worked out once, on the box tree ([`collapse_borders`]).

use crate::layout::{
    Collapse, Cx, Extra, Fit, View, contribution, definite_height, set_width, sides, used_height,
};
use crate::style::{Size, VAlign};
use crate::tree::{ABS, Boxes, Kind};
use std::sync::Arc;

/// A cell's place in the grid.
#[derive(Debug, Clone, Copy)]
pub struct CellAt {
    pub cell: u32,
    pub row: u32,
    pub rows: u32,
    pub col: u32,
    pub cols: u32,
    /// The cell spans more than one column in the markup, even if those
    /// columns merged into one.
    pub spanned: bool,
}

/// A table's grid and sizes.
#[derive(Debug, Clone, Default)]
pub struct TableData {
    pub cells: Vec<CellAt>,
    /// The row boxes, and the row group each is in.
    pub rows: Vec<(u32, u32)>,
    pub col_min: Vec<f32>,
    pub col_max: Vec<f32>,
    /// A column's percentage width, as a fraction (0 for none).
    pub col_pct: Vec<f32>,
    /// Whether a cell gives the column a fixed width.
    pub col_fixed: Vec<bool>,
    /// Where each column starts and how wide it is, from the content box.
    pub col_at: Vec<f32>,
    pub col_w: Vec<f32>,
    pub row_at: Vec<f32>,
    pub row_h: Vec<f32>,
}

/// With `border-collapse: collapse`, neighbouring borders become one
/// (CSS 2.1, 17.6.2): on each edge of the grid the widest border of the
/// cells, rows, row groups and table that meet there wins. Each cell keeps
/// half of the edges around it, and the table half of its outer edges, so
/// the halves of one edge add up to it. Rows and row groups keep none, and
/// the table keeps no padding. Done once on the box tree, so layout sees
/// the borders as they are drawn.
pub fn collapse_borders(boxes: &mut Boxes, table: u32) {
    let (cells, rows) = place(boxes, table);
    let (nr, nc) = (
        rows.len(),
        cells.iter().map(|c| c.col + c.cols).max().unwrap_or(0) as usize,
    );
    let border = |b: u32| boxes.get(b).style.border;
    let own = border(table);
    // `h[r * nc + c]`: the edge above row `r` in column `c`; `v[r * (nc +
    // 1) + c]`: the edge left of column `c` in row `r`.
    let mut h = vec![0.0f32; (nr + 1) * nc];
    let mut v = vec![0.0f32; nr * (nc + 1)];
    let widen = |edges: &mut [f32], i: usize, w: f32| edges[i] = edges[i].max(w);
    for c in 0..nc {
        widen(&mut h, c, own[0]);
        widen(&mut h, nr * nc + c, own[2]);
    }
    for (r, &(row, group)) in rows.iter().enumerate() {
        let (rb, gb) = (border(row), border(group));
        let first = r == 0 || rows[r - 1].1 != group;
        let last = r + 1 == nr || rows[r + 1].1 != group;
        let top = if first { rb[0].max(gb[0]) } else { rb[0] };
        let bottom = if last { rb[2].max(gb[2]) } else { rb[2] };
        for c in 0..nc {
            widen(&mut h, r * nc + c, top);
            widen(&mut h, (r + 1) * nc + c, bottom);
        }
        let at = r * (nc + 1);
        widen(&mut v, at, own[3].max(rb[3]).max(gb[3]));
        widen(&mut v, at + nc, own[1].max(rb[1]).max(gb[1]));
    }
    let span = |c: &CellAt| {
        let (r, c0) = (c.row as usize, c.col as usize);
        (r, r + c.rows as usize, c0, c0 + c.cols as usize)
    };
    for c in &cells {
        let (b, (r0, r1, c0, c1)) = (border(c.cell), span(c));
        for col in c0..c1 {
            widen(&mut h, r0 * nc + col, b[0]);
            widen(&mut h, r1 * nc + col, b[2]);
        }
        for row in r0..r1 {
            widen(&mut v, row * (nc + 1) + c0, b[3]);
            widen(&mut v, row * (nc + 1) + c1, b[1]);
        }
    }
    let widest = |it: &mut dyn Iterator<Item = f32>| it.fold(0.0f32, f32::max);
    let mut halves = Vec::with_capacity(cells.len());
    for c in &cells {
        let (r0, r1, c0, c1) = span(c);
        let side = [
            widest(&mut (c0..c1).map(|col| h[r0 * nc + col])),
            widest(&mut (r0..r1).map(|row| v[row * (nc + 1) + c1])),
            widest(&mut (c0..c1).map(|col| h[r1 * nc + col])),
            widest(&mut (r0..r1).map(|row| v[row * (nc + 1) + c0])),
        ];
        halves.push((c.cell, side.map(|w| w / 2.0)));
    }
    for &(row, group) in &rows {
        halves.push((row, [0.0; 4]));
        halves.push((group, [0.0; 4]));
    }
    let outer = if nr == 0 || nc == 0 {
        own
    } else {
        [
            widest(&mut h[..nc].iter().copied()),
            widest(&mut (0..nr).map(|r| v[r * (nc + 1) + nc])),
            widest(&mut h[nr * nc..].iter().copied()),
            widest(&mut (0..nr).map(|r| v[r * (nc + 1)])),
        ]
    };
    halves.push((table, outer.map(|w| w / 2.0)));
    for (b, half) in halves {
        let style = Arc::make_mut(&mut boxes.list[b as usize].style);
        style.border = half;
        if b == table {
            style.padding = [crate::style::Lp::ZERO; 4];
        }
    }
}

fn spacing(cx: &Cx, b: u32) -> [f32; 2] {
    let s = cx.style(b);
    if s.border_collapse {
        [0.0; 2]
    } else {
        s.border_spacing
    }
}

/// Places the cells of table `b` in its grid: the cells, and the rows
/// with the row group each is in.
fn place(boxes: &Boxes, b: u32) -> (Vec<CellAt>, Vec<(u32, u32)>) {
    let mut d = TableData::default();
    let mut taken: Vec<Vec<bool>> = Vec::new();
    for group in boxes
        .children(b)
        .filter(|&c| boxes.get(c).kind == Kind::RowGroup)
    {
        let first = d.rows.len();
        let group_rows: Vec<u32> = boxes
            .children(group)
            .filter(|&r| boxes.get(r).kind == Kind::Row)
            .collect();
        for &row in &group_rows {
            let r = d.rows.len();
            d.rows.push((row, group));
            if taken.len() <= r {
                taken.resize(r + 1, Vec::new());
            }
            let mut col = 0usize;
            for cell in boxes
                .children(row)
                .filter(|&c| boxes.get(c).kind == Kind::Cell)
            {
                while taken[r].get(col).copied().unwrap_or(false) {
                    col += 1;
                }
                let [cols, rows] = boxes.get(cell).span;
                let cols = cols.max(1) as usize;
                let left = first + group_rows.len() - r;
                let rows = if rows == 0 {
                    left
                } else {
                    (rows as usize).min(left)
                }
                .max(1);
                for rr in r..r + rows {
                    if taken.len() <= rr {
                        taken.resize(rr + 1, Vec::new());
                    }
                    if taken[rr].len() < col + cols {
                        taken[rr].resize(col + cols, false);
                    }
                    for t in &mut taken[rr][col..col + cols] {
                        *t = true;
                    }
                }
                d.cells.push(CellAt {
                    cell,
                    row: r as u32,
                    rows: rows as u32,
                    col: col as u32,
                    cols: cols as u32,
                    spanned: cols > 1,
                });
                col += cols;
            }
        }
    }
    (d.cells, d.rows)
}

/// Places the cells of table `b` in its grid, and gives each column the
/// width its `<col>` sets.
fn build(cx: &Cx, b: u32) -> (TableData, Vec<Size>) {
    let (cells, rows) = place(cx.boxes, b);
    let mut d = TableData {
        cells,
        rows,
        ..TableData::default()
    };
    // In auto layout, columns that no cell starts in and no `<col>` gives
    // a width merge into the one before them (CSS Tables 3, "track
    // merging"): a lone `colspan=2` cell makes one column, not two.
    let fixed = fixed_layout(cx, b);
    let cols = cx.boxes.columns.iter().filter(|c| c.table == b);
    let widths: Vec<Size> = cols
        .flat_map(|c| std::iter::repeat_n(c.width, c.span as usize))
        .collect();
    let used = d.cells.iter().map(|c| c.col + c.cols).max().unwrap_or(0) as usize;
    let n = used.max(widths.len());
    let mut starts = vec![fixed; n + 1];
    for (k, w) in widths.iter().enumerate() {
        starts[k] |= matches!(w, Size::Lp(lp) if lp.px != 0.0 || lp.has_pct());
    }
    d.cells.iter().for_each(|c| starts[c.col as usize] = true);
    starts[n] = true;
    let mut at = vec![0u32; n + 1];
    for k in 1..=n {
        at[k] = at[k - 1] + u32::from(starts[k - 1]);
    }
    for c in &mut d.cells {
        (c.col, c.cols) = (
            at[c.col as usize],
            at[(c.col + c.cols) as usize] - at[c.col as usize],
        );
    }
    let n = at[n] as usize;
    let mut col_width = Vec::new();
    if !widths.is_empty() {
        col_width = vec![Size::Auto; n];
        for (k, &w) in widths.iter().enumerate() {
            if starts[k] {
                col_width[at[k] as usize] = w;
            }
        }
    }
    d.col_min = vec![0.0; n];
    d.col_max = vec![0.0; n];
    d.col_pct = vec![0.0; n];
    d.col_fixed = vec![false; n];
    (d, col_width)
}

/// What a cell asks of the columns it spans (CSS Tables 3, 3.9): its
/// narrowest and widest border box, its percentage width, and whether a
/// fixed `width` sets the widest.
struct CellWidths {
    min: f32,
    max: f32,
    pct: f32,
    fixed: bool,
    /// The fixed `width` as a border box, or 0.
    width: f32,
    /// What a percentage `width` leaves out: the padding and border,
    /// unless `box-sizing` is `border-box`.
    pad: f32,
}

/// Measures cell `c`. Its `width` sets its widest but never its
/// narrowest; `min-width` and `max-width` bound both.
fn cell_widths(cx: &Cx, v: &View, c: u32) -> CellWidths {
    let o = v.get(c);
    let s = cx.style(c);
    let bp = s.padding[1].px + s.padding[3].px + o.border[1].max(0.0) + o.border[3].max(0.0);
    let bp = bp.max(s.padding[1].px + s.padding[3].px + s.border[1] + s.border[3]);
    let fixed = |size: Size| match size {
        Size::Lp(lp) if !lp.has_pct() => Some(if s.border_box {
            lp.px.max(bp)
        } else {
            lp.px + bp
        }),
        _ => None,
    };
    let (width, min_w, max_w) = (fixed(s.width), fixed(s.min_width), fixed(s.max_width));
    let min = (o.min + bp).max(min_w.unwrap_or(0.0));
    let want = width
        .unwrap_or(o.max + bp)
        .min(max_w.unwrap_or(f32::INFINITY));
    let pct = match s.width {
        Size::Lp(lp) if lp.pct > 0.0 => lp.pct,
        _ => 0.0,
    };
    CellWidths {
        min,
        max: want.max(min),
        pct,
        fixed: width.is_some(),
        width: width.unwrap_or(0.0),
        pad: if s.border_box { 0.0 } else { bp },
    }
}

/// Step 1: measures the columns.
pub fn intrinsic(cx: &Cx, v: &mut View, b: u32) -> (f32, f32) {
    let (mut d, col_width) = build(cx, b);
    let [sx, _] = spacing(cx, b);
    let n = d.col_min.len();
    // A column with a fixed cell is as wide as its widest fixed cell (or
    // its narrowest content); other cells only set how narrow it can be.
    let mut free_max = vec![0.0f32; n];
    let mut fixed_max = vec![0.0f32; n];
    let mut spans: Vec<(CellAt, CellWidths)> = Vec::new();
    let fixed_layout = fixed_layout(cx, b);
    // `<col>` widths come first; in fixed layout they win over cells.
    let mut by_col = vec![false; n];
    for (k, width) in col_width.into_iter().enumerate() {
        match width {
            Size::Lp(lp) if lp.has_pct() => d.col_pct[k] = lp.pct,
            Size::Lp(lp) => {
                d.col_fixed[k] = true;
                fixed_max[k] = lp.px;
                if fixed_layout {
                    (d.col_min[k], free_max[k]) = (lp.px, lp.px);
                }
            }
            _ => continue,
        }
        by_col[k] = fixed_layout;
    }
    for at in d.cells.clone() {
        let m = cell_widths(cx, v, at.cell);
        if fixed_layout {
            // Only the first row counts: a fixed width is the column's
            // width whatever is inside; a span is shared evenly, less the
            // spacing inside it.
            if at.row != 0 {
                continue;
            }
            let n = at.cols as f32;
            let inside = |x: f32| ((x - sx * (n - 1.0)) / n).max(0.0);
            for k in at.col as usize..(at.col + at.cols) as usize {
                if by_col[k] {
                    continue;
                }
                d.col_fixed[k] = m.fixed;
                d.col_pct[k] = m.pct / n;
                // A percentage column also needs its cell's padding, but
                // a spanning cell shares out only its percentage.
                d.col_min[k] = match (m.fixed, m.pct > 0.0) {
                    (true, _) => inside(m.width),
                    (_, true) if at.cols == 1 => m.pad,
                    _ => 0.0,
                };
                free_max[k] = if m.fixed { d.col_min[k] } else { inside(m.max) };
            }
            continue;
        }
        if at.spanned {
            spans.push((at, m));
            continue;
        }
        let k = at.col as usize;
        d.col_min[k] = d.col_min[k].max(m.min);
        d.col_pct[k] = d.col_pct[k].max(m.pct);
        match m.fixed {
            true => fixed_max[k] = fixed_max[k].max(m.max),
            false => free_max[k] = free_max[k].max(m.max),
        }
        d.col_fixed[k] |= m.fixed;
    }
    for k in 0..n {
        d.col_max[k] = match d.col_fixed[k] && !fixed_layout {
            true => fixed_max[k],
            false => free_max[k],
        }
        .max(d.col_min[k]);
    }
    // Spanning cells, narrowest span first, share what the columns lack.
    spans.sort_by_key(|(at, _)| at.cols);
    for (at, m) in spans {
        let span = at.col as usize..(at.col + at.cols) as usize;
        let gaps = sx * (at.cols - 1) as f32;
        let have_pct: f32 = d.col_pct[span.clone()].iter().sum();
        let no_pct: Vec<usize> = span.clone().filter(|&k| d.col_pct[k] == 0.0).collect();
        if m.pct > have_pct && !no_pct.is_empty() {
            let total: f32 = no_pct.iter().map(|&k| d.col_max[k]).sum();
            for &k in &no_pct {
                let share = match total > 0.0 {
                    true => d.col_max[k] / total,
                    false => 1.0 / no_pct.len() as f32,
                };
                d.col_pct[k] = (m.pct - have_pct) * share;
            }
        }
        // The cell's narrowest and widest, less the spacing inside it,
        // are shared out as a table's width would be (as Chrome does).
        let cols = Cols {
            min: &d.col_min[span.clone()],
            max: &d.col_max[span.clone()],
            pct: &d.col_pct[span.clone()],
            fixed: &d.col_fixed[span.clone()],
        };
        let mins = distribute(&cols, (m.min - gaps).max(0.0), true);
        let maxs = distribute(&cols, (m.max - gaps).max(0.0), m.fixed);
        for (j, k) in span.enumerate() {
            d.col_min[k] = d.col_min[k].max(mins[j]);
            d.col_max[k] = d.col_max[k].max(maxs[j]).max(d.col_min[k]);
        }
    }
    let edges = if n > 0 { sx * (n + 1) as f32 } else { 0.0 };
    let mut min = d.col_min.iter().sum::<f32>() + edges;
    let mut max = widest(&d) + edges;
    for c in cx
        .boxes
        .children(b)
        .filter(|&c| cx.kind(c) == Kind::Caption)
    {
        min = min.max(contribution(cx, v, c, false));
        max = max.max(min);
    }
    v.set(b).extra = Some(Arc::new(Extra::Table(d)));
    (min, max)
}

/// How wide the columns want to be together: percentage columns need the
/// rest of the table to be wide enough that they get their share.
fn widest(d: &TableData) -> f32 {
    let sum: f32 = d.col_max.iter().sum();
    let pct: f32 = d.col_pct.iter().sum::<f32>().min(1.0);
    if pct <= 0.0 {
        return sum;
    }
    let others: f32 = (0..d.col_max.len())
        .filter(|&k| d.col_pct[k] == 0.0)
        .map(|k| d.col_max[k])
        .sum();
    let mut w = sum;
    if pct < 1.0 {
        w = w.max(others / (1.0 - pct));
    }
    for (k, &p) in d.col_pct.iter().enumerate() {
        if p > 0.0 {
            w = w.max(d.col_max[k] / p);
        }
    }
    w
}

fn data(v: &View, b: u32) -> TableData {
    match v.get(b).extra.as_deref() {
        Some(Extra::Table(d)) => d.clone(),
        _ => TableData::default(),
    }
}

/// Step 2: shares the width among the columns and sizes the cells.
pub fn size_children(cx: &Cx, v: &mut View, b: u32) {
    let mut d = data(v, b);
    let [sx, _] = spacing(cx, b);
    let n = d.col_min.len();
    // A table is never narrower than its columns need.
    if v.get(b).content_w() < v.get(b).min {
        let bp = v.get(b).bp()[0];
        v.set(b).w = v.get(b).min + bp;
    }
    let out = v.get(b);
    let cw = out.content_w();
    let avail = (cw - if n > 0 { sx * (n + 1) as f32 } else { 0.0 }).max(0.0);
    d.col_w = match fixed_layout(cx, b) {
        true => fixed_widths(&d, avail),
        false => auto_widths(&d, avail),
    };
    let mut x = sx;
    d.col_at = Vec::with_capacity(n);
    for w in &d.col_w {
        d.col_at.push(x);
        x += w + sx;
    }
    for at in &d.cells {
        let span = at.col as usize..(at.col + at.cols) as usize;
        let w: f32 = d.col_w[span].iter().sum::<f32>() + sx * (at.cols - 1) as f32;
        let (_, padding, border) = sides(cx, at.cell, cw);
        let o = v.set(at.cell);
        o.margin = [0.0; 4];
        o.padding = padding;
        o.border = border;
        o.w = w;
        o.avail_h = f32::NAN;
        o.fixed_h = f32::NAN;
    }
    for c in cx
        .boxes
        .children(b)
        .filter(|&c| cx.kind(c) == Kind::Caption)
    {
        set_width(cx, v, c, cw, f32::NAN, Fit::Fill);
    }
    v.set(b).extra = Some(Arc::new(Extra::Table(d)));
}

/// Column widths for `table-layout: auto` (CSS Tables 3, 3.9.3).
fn auto_widths(d: &TableData, avail: f32) -> Vec<f32> {
    let cols = Cols {
        min: &d.col_min,
        max: &d.col_max,
        pct: &d.col_pct,
        fixed: &d.col_fixed,
    };
    distribute(&cols, avail, true)
}

/// The measures of a run of columns.
struct Cols<'a> {
    min: &'a [f32],
    max: &'a [f32],
    pct: &'a [f32],
    fixed: &'a [bool],
}

/// Shares width `avail` among columns: grow them from their narrowest,
/// first percentage columns to their share of `avail`, then fixed ones to
/// their width, then the rest to their widest, and share anything left
/// over. Fixed columns take a share of what is left only if `to_fixed`.
/// Used for the table's own width and for what a spanning cell asks of
/// the columns it spans.
fn distribute(c: &Cols, avail: f32, to_fixed: bool) -> Vec<f32> {
    let n = c.min.len();
    let pct = |k: usize| c.pct[k] > 0.0;
    let pct_w = |k: usize| c.min[k].max(c.pct[k] * avail);
    // Each guess: how wide each column is once its group has grown.
    let guess = |stage: u8| -> Vec<f32> {
        (0..n)
            .map(|k| match (stage, pct(k), c.fixed[k]) {
                (0, _, _) => c.min[k],
                (_, true, _) => pct_w(k),
                (1, false, _) | (2, false, false) => c.min[k],
                _ => c.max[k],
            })
            .collect()
    };
    let mut lo = guess(0);
    for stage in 1..4 {
        let hi = guess(stage);
        let (a, b): (f32, f32) = (lo.iter().sum(), hi.iter().sum());
        if avail <= b {
            let t = if b > a {
                ((avail - a) / (b - a)).max(0.0)
            } else {
                0.0
            };
            return lo.iter().zip(&hi).map(|(&l, &h)| l + (h - l) * t).collect();
        }
        lo = hi;
    }
    // Wider than every column wants: auto columns with content take the
    // rest by how wide they want to be, else empty auto columns equally
    // (as Chrome does), else fixed ones, else percentage ones by share.
    let extra = avail - lo.iter().sum::<f32>();
    let auto = |k: usize| !pct(k) && !c.fixed[k];
    let groups: [&dyn Fn(usize) -> Option<f32>; 4] = [
        &|k| (auto(k) && c.max[k] > 0.0).then_some(c.max[k]),
        &|k| auto(k).then_some(1.0),
        &|k| (to_fixed && !pct(k) && c.fixed[k]).then_some(c.max[k]),
        &|k| pct(k).then_some(c.pct[k]),
    ];
    share(&mut lo, extra, &groups);
    lo
}

/// Column widths for `table-layout: fixed`: fixed columns get their
/// width and percentage columns their share; what is left goes to the
/// auto columns equally, else to the fixed ones by width, else to the
/// percentage ones by share. Percentage columns give way when there is
/// too little.
fn fixed_widths(d: &TableData, avail: f32) -> Vec<f32> {
    let n = d.col_min.len();
    let pct = |k: usize| d.col_pct[k] > 0.0 && !d.col_fixed[k];
    let set: f32 = (0..n)
        .filter(|&k| d.col_fixed[k])
        .map(|k| d.col_min[k])
        .sum();
    // A percentage column wants its share of the table plus its cell's
    // padding; if they want more than is left, all shrink alike.
    let want = |k: usize| d.col_pct[k] * avail + d.col_min[k];
    let pct_want: f32 = (0..n).filter(|&k| pct(k)).map(want).sum();
    let pct_room = (avail - set).max(0.0);
    let scale = if pct_want > pct_room {
        pct_room / pct_want
    } else {
        1.0
    };
    let mut w: Vec<f32> = (0..n)
        .map(|k| match (d.col_fixed[k], pct(k)) {
            (true, _) => d.col_min[k],
            (_, true) => want(k) * scale,
            _ => 0.0,
        })
        .collect();
    let extra = avail - w.iter().sum::<f32>();
    if extra <= 0.0 {
        return w;
    }
    let groups: [&dyn Fn(usize) -> Option<f32>; 3] = [
        &|k| (!d.col_fixed[k] && !pct(k)).then_some(1.0),
        &|k| d.col_fixed[k].then_some(d.col_min[k]),
        &|k| pct(k).then_some(want(k)),
    ];
    share(&mut w, extra, &groups);
    w
}

/// Gives `extra` to the first of `groups` that has a column with weight,
/// by the weights it gives them; if every group that has columns weighs
/// nothing, the first shares equally (so a 0px column grows only last).
fn share(w: &mut [f32], extra: f32, groups: &[&dyn Fn(usize) -> Option<f32>]) {
    let mut first = None;
    for group in groups {
        let weights: Vec<Option<f32>> = (0..w.len()).map(group).collect();
        let count = weights.iter().flatten().count();
        if count == 0 {
            continue;
        }
        let total: f32 = weights.iter().flatten().sum();
        if total <= 0.0 {
            first.get_or_insert((weights, count));
            continue;
        }
        for (k, x) in weights.iter().enumerate() {
            if let Some(x) = x {
                w[k] += extra * x / total;
            }
        }
        return;
    }
    if let Some((weights, count)) = first {
        for (k, x) in weights.iter().enumerate() {
            if x.is_some() {
                w[k] += extra / count as f32;
            }
        }
    }
}

/// Whether table `b` lays out its columns from its first row alone:
/// `table-layout: fixed` with a width that is not `auto`.
fn fixed_layout(cx: &Cx, b: u32) -> bool {
    let s = cx.style(b);
    s.fixed_table && s.width != Size::Auto
}

/// What row distribution needs to know about a row.
#[derive(Default, Clone, Copy)]
struct RowInfo {
    /// A fixed `height`, which `height` holds.
    fixed: bool,
    height: f32,
    /// A percentage `height`, as a fraction (0 for none).
    pct: f32,
    /// Nothing in the row (outside spanning cells) has any height.
    empty: bool,
    /// A cell that spans rows starts in this row.
    origin: bool,
}

impl RowInfo {
    fn with_height(self, height: f32) -> RowInfo {
        RowInfo { height, ..self }
    }
}

/// Grows rows `span` by `extra` in all (CSS Tables 3, row layout, as
/// browsers do it). Percentage rows first grow to their share of `base`
/// (when it is known); for a cell that spans rows from row `start`, rows
/// where other spanning cells start take it equally; then rows with
/// content and no fixed height, by height; then empty rows (the last one
/// alone, for a spanning cell); then the fixed rows, by height.
fn grow_rows(
    row_h: &mut [f32],
    rows: &[RowInfo],
    span: std::ops::Range<usize>,
    extra: f32,
    start: Option<usize>,
    base: f32,
) {
    let mut extra = extra;
    let span: Vec<usize> = span.collect();
    if !base.is_nan() {
        let want: Vec<(usize, f32)> = span
            .iter()
            .filter(|&&r| rows[r].pct > 0.0)
            .map(|&r| (r, (rows[r].pct * base - row_h[r]).max(0.0)))
            .collect();
        let total: f32 = want.iter().map(|w| w.1).sum();
        if total > 0.0 {
            let k = (extra / total).min(1.0);
            for &(r, w) in &want {
                row_h[r] += w * k;
            }
            extra -= total * k;
        }
        if extra <= 0.0 {
            return;
        }
    }
    let free = |r: usize| !rows[r].fixed && (base.is_nan() || rows[r].pct == 0.0);
    let pick = |f: &dyn Fn(usize) -> bool| -> Vec<usize> {
        span.iter().copied().filter(|&r| f(r)).collect()
    };
    let origins = match start {
        Some(s) => pick(&|r| rows[r].origin && r != s),
        None => Vec::new(),
    };
    let by_height = |row_h: &mut [f32], set: &[usize], extra: f32| {
        let total: f32 = set.iter().map(|&r| row_h[r]).sum();
        for &r in set {
            row_h[r] += extra
                * if total > 0.0 {
                    row_h[r] / total
                } else {
                    1.0 / set.len() as f32
                };
        }
    };
    if !origins.is_empty() {
        for &r in &origins {
            row_h[r] += extra / origins.len() as f32;
        }
        return;
    }
    let full = pick(&|r| free(r) && !rows[r].empty);
    if !full.is_empty() {
        return by_height(row_h, &full, extra);
    }
    let empty = match start {
        Some(_) => pick(&|r| rows[r].empty)
            .last()
            .map(|&r| vec![r])
            .unwrap_or_default(),
        None => pick(&|r| free(r) && rows[r].empty),
    };
    if !empty.is_empty() {
        for &r in &empty {
            row_h[r] += extra / empty.len() as f32;
        }
        return;
    }
    let rest = pick(&|r| !rows[r].empty);
    match rest.is_empty() {
        true => by_height(row_h, &span, extra),
        false => by_height(row_h, &rest, extra),
    }
}

/// Where a cell's baseline is, for lining up a row: its first line's, or
/// the bottom of its content box.
fn cell_baseline(v: &View, c: u32) -> f32 {
    let o = v.get(c);
    if o.baseline.is_nan() {
        o.h - o.padding[2] - o.border[2]
    } else {
        o.baseline
    }
}

/// Step 3: sizes the rows and places cells, rows and captions.
pub fn finish(cx: &Cx, v: &mut View, b: u32) {
    let out = v.get(b).clone();
    let (x0, y0) = (out.content_x(), out.content_y());
    let mut d = data(v, b);
    let [sx, sy] = spacing(cx, b);
    let n_rows = d.rows.len();
    // Cells' own heights, before rows stretch them.
    for at in &d.cells {
        if !v.get(at.cell).fixed_h.is_nan() {
            let w = v.get(at.cell).w;
            let o = v.set(at.cell);
            o.fixed_h = f32::NAN;
            o.w = w;
            crate::layout::layout_tree(cx, v, at.cell);
        }
        // A cell's `height` is the least it takes: taller content wins.
        let o = v.get(at.cell);
        let content = o.natural_h + o.bp()[1];
        if content > o.h {
            v.set(at.cell).h = content;
        }
    }
    let mut row_h = vec![0.0f32; n_rows];
    let mut row_base = vec![0.0f32; n_rows];
    let mut below = vec![0.0f32; n_rows];
    let mut rows: Vec<RowInfo> = d
        .rows
        .iter()
        .map(|&(row, _)| match cx.style(row).height {
            Size::Lp(lp) if lp.has_pct() => RowInfo {
                pct: lp.pct,
                ..RowInfo::default()
            },
            Size::Lp(lp) => RowInfo {
                fixed: true,
                ..RowInfo::default()
            }
            .with_height(lp.px),
            _ => RowInfo::default(),
        })
        .collect();
    for (r, info) in rows.iter().enumerate() {
        row_h[r] = info.height;
    }
    for at in d.cells.iter().filter(|c| c.rows == 1) {
        let o = v.get(at.cell);
        let r = at.row as usize;
        if cx.style(at.cell).vertical_align == VAlign::Baseline {
            let a = cell_baseline(v, at.cell);
            row_base[r] = row_base[r].max(a);
            below[r] = below[r].max(o.h - a);
        }
        let mut h = o.h;
        if let Some(x) = cx.style(at.cell).height.definite(f32::NAN) {
            h = h.max(if cx.style(at.cell).border_box {
                x
            } else {
                x + o.bp()[1]
            });
        }
        row_h[r] = row_h[r].max(h);
    }
    for r in 0..n_rows {
        row_h[r] = row_h[r].max(row_base[r] + below[r]);
        rows[r].empty = row_h[r] == 0.0;
    }
    for at in d.cells.iter().filter(|c| c.rows > 1) {
        rows[at.row as usize].origin = true;
    }
    // Cells that span rows, inner and higher ones first, then taller.
    let mut spans: Vec<CellAt> = d.cells.iter().filter(|c| c.rows > 1).copied().collect();
    spans.sort_by(|a, b| {
        let key = |c: &CellAt| (c.row + c.rows, std::cmp::Reverse(c.row));
        key(a)
            .cmp(&key(b))
            .then(v.get(b.cell).h.total_cmp(&v.get(a.cell).h))
    });
    for at in spans {
        let h = v.get(at.cell).h;
        let span = at.row as usize..(at.row + at.rows) as usize;
        let have: f32 = row_h[span.clone()].iter().sum::<f32>() + sy * (at.rows - 1) as f32;
        if h > have {
            grow_rows(
                &mut row_h,
                &rows,
                span,
                h - have,
                Some(at.row as usize),
                f32::NAN,
            );
        }
    }
    // A row group's height is the least its rows take up.
    for group in cx
        .boxes
        .children(b)
        .filter(|&c| cx.kind(c) == Kind::RowGroup)
    {
        let span: Vec<usize> = (0..n_rows).filter(|&r| d.rows[r].1 == group).collect();
        let (Some(&first), Some(&last)) = (span.first(), span.last()) else {
            continue;
        };
        let Some(h) = cx.style(group).height.definite(f32::NAN) else {
            continue;
        };
        let have: f32 = row_h[first..=last].iter().sum::<f32>() + sy * (last - first) as f32;
        if h > have {
            let base = h - sy * (last - first) as f32;
            grow_rows(&mut row_h, &rows, first..last + 1, h - have, None, base);
        }
    }
    let spaced = |row_h: &[f32]| row_h.iter().sum::<f32>() + sy * (n_rows + 1) as f32;
    // Rows with no columns and no height take no room, spacing included.
    let grid_h = |row_h: &[f32]| {
        let empty = d.col_min.is_empty() && row_h.iter().all(|&h| h == 0.0);
        if n_rows == 0 || empty {
            0.0
        } else {
            spaced(row_h)
        }
    };
    let captions: Vec<u32> = cx
        .boxes
        .children(b)
        .filter(|&c| cx.kind(c) == Kind::Caption)
        .collect();
    let caption_h: f32 = captions.iter().map(|&c| v.get(c).outer_h()).sum();
    if let Some(h) = definite_height(cx, v, b) {
        let free = h - caption_h - spaced(&row_h);
        if free > 0.0 && n_rows > 0 {
            let base = h - caption_h - spaced(&vec![0.0; n_rows]);
            grow_rows(&mut row_h, &rows, 0..n_rows, free, None, base);
        }
    }
    // Captions above, then the grid, then captions below.
    let mut y = y0;
    for &c in captions.iter().filter(|&&c| !cx.style(c).caption_bottom) {
        let o = v.get(c).clone();
        let w = v.set(c);
        w.x = x0 + o.margin[3];
        w.y = y + o.margin[0];
        w.lp = b;
        y += o.outer_h();
    }
    let grid_top = y;
    d.row_at = Vec::with_capacity(n_rows);
    let mut ry = grid_top + sy;
    for &h in &row_h {
        d.row_at.push(ry);
        ry += h + sy;
    }
    let mut baseline = f32::NAN;
    for at in &d.cells {
        let span = at.row as usize..(at.row + at.rows) as usize;
        let h: f32 = row_h[span].iter().sum::<f32>() + sy * (at.rows - 1) as f32;
        // How tall its content makes it, whatever `height` it sets.
        let o = v.get(at.cell);
        let natural = match o.natural_h.is_nan() {
            true => o.h,
            false => o.natural_h + o.bp()[1],
        };
        let r = at.row as usize;
        let shift = match cx.style(at.cell).vertical_align {
            VAlign::Middle => (h - natural) / 2.0,
            VAlign::Bottom => h - natural,
            VAlign::Baseline => row_base[r] - cell_baseline(v, at.cell),
            _ => 0.0,
        }
        .max(0.0);
        let cell_base = cell_baseline(v, at.cell) + shift;
        if r == 0 && baseline.is_nan() {
            baseline = d.row_at[0] + cell_base;
        }
        let o = v.set(at.cell);
        o.x = x0 + d.col_at[at.col as usize];
        o.y = d.row_at[r];
        o.h = h;
        o.fixed_h = h;
        o.shift = shift;
        if !o.baseline.is_nan() {
            o.baseline += shift;
        }
        o.lp = b;
    }
    // Rows with no columns are as wide as the table's content box.
    let (grid_w, gx) = if d.col_w.is_empty() {
        (out.content_w(), 0.0)
    } else {
        (
            d.col_w.iter().sum::<f32>() + sx * (d.col_w.len() - 1) as f32,
            sx,
        )
    };
    for (r, &(row, _)) in d.rows.iter().enumerate() {
        let o = v.set(row);
        o.x = x0 + gx;
        o.y = d.row_at[r];
        o.w = grid_w;
        o.h = row_h[r];
        o.lp = b;
    }
    for group in cx
        .boxes
        .children(b)
        .filter(|&c| cx.kind(c) == Kind::RowGroup)
    {
        let rows: Vec<usize> = (0..n_rows).filter(|&r| d.rows[r].1 == group).collect();
        let (top, bottom) = match (rows.first(), rows.last()) {
            (Some(&f), Some(&l)) => (d.row_at[f], d.row_at[l] + row_h[l]),
            _ => (grid_top, grid_top),
        };
        let o = v.set(group);
        o.x = x0 + gx;
        o.y = top;
        o.w = grid_w;
        o.h = bottom - top;
        o.lp = b;
    }
    y = grid_top + grid_h(&row_h);
    for &c in captions.iter().filter(|&&c| cx.style(c).caption_bottom) {
        let o = v.get(c).clone();
        let w = v.set(c);
        w.x = x0 + o.margin[3];
        w.y = y + o.margin[0];
        w.lp = b;
        y += o.outer_h();
    }
    for c in cx.boxes.children(b) {
        if cx.has(c, ABS) {
            let o = v.set(c);
            o.static_pos = [x0, y0];
            o.lp = b;
        }
    }
    d.row_h = row_h;
    let h = used_height(cx, v, b, y - y0);
    let o = v.set(b);
    o.h = h;
    o.baseline = baseline;
    o.last_baseline = baseline;
    o.mt = Collapse::of(o.margin[0]);
    o.mb = Collapse::of(o.margin[2]);
    o.through = false;
    o.extra = Some(Arc::new(Extra::Table(d)));
}
