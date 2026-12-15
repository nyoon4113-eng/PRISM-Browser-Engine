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
//! Captions go inside the table box, above or below the grid. With
//! collapsed borders, each box keeps half of its own border, which is
//! right when neighbouring borders match.

use crate::layout::{
    Collapse, Cx, Extra, Fit, View, contribution, definite_height, set_width, sides, used_height,
};
use crate::style::{Size, VAlign};
use crate::tree::{ABS, Kind};
use std::sync::Arc;

/// A cell's place in the grid.
#[derive(Debug, Clone, Copy)]
pub struct CellAt {
    pub cell: u32,
    pub row: u32,
    pub rows: u32,
    pub col: u32,
    pub cols: u32,
}

/// A table's grid and sizes.
#[derive(Debug, Clone, Default)]
pub struct TableData {
    pub cells: Vec<CellAt>,
    /// The row boxes, and the row group each is in.
    pub rows: Vec<(u32, u32)>,
    pub col_min: Vec<f32>,
    pub col_max: Vec<f32>,
    /// Columns with a cell of their own that sets a width: they take no
    /// share of the room left over while other columns can.
    pub col_sized: Vec<bool>,
    /// Where each column starts and how wide it is, from the content box.
    pub col_at: Vec<f32>,
    pub col_w: Vec<f32>,
    pub row_at: Vec<f32>,
    pub row_h: Vec<f32>,
}

/// With collapsed borders, a table or cell keeps half of each border.
pub fn collapsed_border(cx: &Cx, b: u32, border: &mut [f32; 4]) {
    let table = if cx.kind(b) == Kind::Table {
        b
    } else {
        let mut t = cx.boxes.get(b).parent;
        while t != crate::tree::NONE && cx.kind(t) != Kind::Table {
            t = cx.boxes.get(t).parent;
        }
        t
    };
    if table != crate::tree::NONE && cx.style(table).border_collapse {
        for side in border.iter_mut() {
            *side /= 2.0;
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

/// Places the cells of table `b` in its grid.
fn build(cx: &Cx, b: u32) -> TableData {
    let mut d = TableData::default();
    let mut taken: Vec<Vec<bool>> = Vec::new();
    for group in cx
        .boxes
        .children(b)
        .filter(|&c| cx.kind(c) == Kind::RowGroup)
    {
        let first = d.rows.len();
        let group_rows: Vec<u32> = cx
            .boxes
            .children(group)
            .filter(|&r| cx.kind(r) == Kind::Row)
            .collect();
        for &row in &group_rows {
            let r = d.rows.len();
            d.rows.push((row, group));
            if taken.len() <= r {
                taken.resize(r + 1, Vec::new());
            }
            let mut col = 0usize;
            for cell in cx.boxes.children(row).filter(|&c| cx.kind(c) == Kind::Cell) {
                while taken[r].get(col).copied().unwrap_or(false) {
                    col += 1;
                }
                let [cols, rows] = cx.boxes.get(cell).span;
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
                });
                col += cols;
            }
        }
    }
    let n = d.cells.iter().map(|c| c.col + c.cols).max().unwrap_or(0) as usize;
    d.col_min = vec![0.0; n];
    d.col_max = vec![0.0; n];
    d.col_sized = vec![false; n];
    d
}

/// A cell's narrowest and widest border box.
fn cell_widths(cx: &Cx, v: &View, c: u32) -> (f32, f32) {
    let o = v.get(c);
    let s = cx.style(c);
    let bp = s.padding[1].px + s.padding[3].px + o.border[1].max(0.0) + o.border[3].max(0.0);
    let bp = bp.max(s.padding[1].px + s.padding[3].px + s.border[1] + s.border[3]);
    let min = (o.min + bp).max(contribution(cx, v, c, false));
    let max = contribution(cx, v, c, true).max(min);
    (min, max)
}

/// Step 1: measures the columns.
pub fn intrinsic(cx: &Cx, v: &mut View, b: u32) -> (f32, f32) {
    let mut d = build(cx, b);
    let [sx, _] = spacing(cx, b);
    let mut order: Vec<usize> = (0..d.cells.len()).collect();
    order.sort_by_key(|&i| d.cells[i].cols);
    for i in order {
        let at = d.cells[i];
        let (min, max) = cell_widths(cx, v, at.cell);
        let span = at.col as usize..(at.col + at.cols) as usize;
        if at.cols == 1 {
            if matches!(cx.style(at.cell).width, Size::Lp(_)) {
                d.col_sized[at.col as usize] = true;
            }
            d.col_min[at.col as usize] = d.col_min[at.col as usize].max(min);
            d.col_max[at.col as usize] = d.col_max[at.col as usize].max(max);
            continue;
        }
        let gaps = sx * (at.cols - 1) as f32;
        let have_min: f32 = d.col_min[span.clone()].iter().sum::<f32>() + gaps;
        let have_max: f32 = d.col_max[span.clone()].iter().sum::<f32>() + gaps;
        let n = at.cols as f32;
        let weights: Vec<f32> = span.clone().map(|k| d.col_max[k]).collect();
        let total: f32 = weights.iter().sum();
        for (j, k) in span.enumerate() {
            let share = if total > 0.0 {
                weights[j] / total
            } else {
                1.0 / n
            };
            if min > have_min {
                d.col_min[k] += (min - have_min) * share;
            }
            if max > have_max {
                d.col_max[k] += (max - have_max) * share;
            }
            d.col_max[k] = d.col_max[k].max(d.col_min[k]);
        }
    }
    let n = d.col_min.len();
    let edges = if n > 0 { sx * (n + 1) as f32 } else { 0.0 };
    let mut min = d.col_min.iter().sum::<f32>() + edges;
    let mut max = d.col_max.iter().sum::<f32>() + edges;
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

fn data(v: &View, b: u32) -> TableData {
    match v.get(b).extra.as_deref() {
        Some(Extra::Table(d)) => d.clone(),
        _ => TableData::default(),
    }
}

/// Step 2: shares the width among the columns and sizes the cells.
pub fn size_children(cx: &Cx, v: &mut View, b: u32) {
    let s = cx.style(b);
    let mut d = data(v, b);
    let [sx, _] = spacing(cx, b);
    let n = d.col_min.len();
    // A table is never narrower than its columns need.
    let need = if s.fixed_table && s.width != Size::Auto {
        let set = fixed_widths(cx, &d, 0.0, v.get(b).content_w());
        set.iter().sum::<f32>() + if n > 0 { sx * (n + 1) as f32 } else { 0.0 }
    } else {
        v.get(b).min
    };
    if v.get(b).content_w() < need {
        let bp = v.get(b).bp()[0];
        v.set(b).w = need + bp;
    }
    let out = v.get(b);
    let cw = out.content_w();
    let avail = (cw - if n > 0 { sx * (n + 1) as f32 } else { 0.0 }).max(0.0);
    let sum_min: f32 = d.col_min.iter().sum();
    let sum_max: f32 = d.col_max.iter().sum();
    d.col_w = if s.fixed_table && s.width != Size::Auto {
        fixed_widths(cx, &d, avail, cw)
    } else if avail >= sum_max {
        // Room left over goes to the columns that set no width, by how
        // wide they would like to be; to every column if all set one.
        let extra = avail - sum_max;
        let free = |k: usize| !d.col_sized[k] || d.col_sized.iter().all(|&s| s);
        let weight: f32 = (0..n).filter(|&k| free(k)).map(|k| d.col_max[k]).sum();
        let count = (0..n).filter(|&k| free(k)).count() as f32;
        (0..n)
            .map(|k| {
                let m = d.col_max[k];
                m + match (free(k), weight > 0.0) {
                    (false, _) => 0.0,
                    (true, true) => extra * m / weight,
                    (true, false) => extra / count,
                }
            })
            .collect()
    } else if avail >= sum_min && sum_max > sum_min {
        let k = (avail - sum_min) / (sum_max - sum_min);
        d.col_min
            .iter()
            .zip(&d.col_max)
            .map(|(&lo, &hi)| lo + (hi - lo) * k)
            .collect()
    } else {
        d.col_min.clone()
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

/// Column widths for `table-layout: fixed`: from the first row's cells,
/// with the rest shared equally.
fn fixed_widths(cx: &Cx, d: &TableData, avail: f32, cw: f32) -> Vec<f32> {
    let n = d.col_min.len();
    let mut w: Vec<Option<f32>> = vec![None; n];
    for at in d.cells.iter().filter(|c| c.row == 0) {
        let s = cx.style(at.cell);
        if let Some(x) = s.width.definite(cw) {
            let bp = s.padding[1].of(cw) + s.padding[3].of(cw) + s.border[1] + s.border[3];
            let x = if s.border_box { x } else { x + bp };
            for k in at.col..at.col + at.cols {
                w[k as usize] = Some(x / at.cols as f32);
            }
        }
    }
    let fixed: f32 = w.iter().flatten().sum();
    let free = w.iter().filter(|x| x.is_none()).count();
    let rest = if free > 0 {
        ((avail - fixed) / free as f32).max(0.0)
    } else {
        0.0
    };
    let mut out: Vec<f32> = w.iter().map(|x| x.unwrap_or(rest)).collect();
    let total: f32 = out.iter().sum();
    if free == 0 && total > 0.0 && total < avail {
        for x in &mut out {
            *x *= avail / total;
        }
    }
    out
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
    }
    let mut row_h = vec![0.0f32; n_rows];
    let mut row_base = vec![0.0f32; n_rows];
    let mut below = vec![0.0f32; n_rows];
    for (r, &(row, _)) in d.rows.iter().enumerate() {
        if let Size::Lp(lp) = cx.style(row).height
            && !lp.has_pct()
        {
            row_h[r] = lp.px;
        }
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
    }
    for at in d.cells.iter().filter(|c| c.rows > 1) {
        let h = v.get(at.cell).h;
        let span = at.row as usize..(at.row + at.rows) as usize;
        let have: f32 = row_h[span.clone()].iter().sum::<f32>() + sy * (at.rows - 1) as f32;
        if h > have {
            let add = (h - have) / at.rows as f32;
            for r in span {
                row_h[r] += add;
            }
        }
    }
    let grid_h = |row_h: &[f32]| {
        if n_rows == 0 {
            0.0
        } else {
            row_h.iter().sum::<f32>() + sy * (n_rows + 1) as f32
        }
    };
    let captions: Vec<u32> = cx
        .boxes
        .children(b)
        .filter(|&c| cx.kind(c) == Kind::Caption)
        .collect();
    let caption_h: f32 = captions.iter().map(|&c| v.get(c).outer_h()).sum();
    if let Some(h) = definite_height(cx, v, b) {
        let free = h - caption_h - grid_h(&row_h);
        if free > 0.0 && n_rows > 0 {
            let total: f32 = row_h.iter().sum();
            for x in &mut row_h {
                *x += if total > 0.0 {
                    free * *x / total
                } else {
                    free / n_rows as f32
                };
            }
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
        let natural = v.get(at.cell).h;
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
    let grid_w = if d.col_w.is_empty() {
        0.0
    } else {
        d.col_w.iter().sum::<f32>() + sx * (d.col_w.len() - 1) as f32
    };
    for (r, &(row, _)) in d.rows.iter().enumerate() {
        let o = v.set(row);
        o.x = x0 + sx;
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
        o.x = x0 + sx;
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
