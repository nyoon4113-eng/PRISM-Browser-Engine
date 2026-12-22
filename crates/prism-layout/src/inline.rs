// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Inline layout: text and inline boxes flowing into lines.
//!
//! A block whose children sit in lines owns a paragraph: the text of all
//! its inline descendants, with spaces collapsed, shaped in one go by the
//! [`Shaper`](crate::text::Shaper) when its widths are measured (step 1).
//! Step 3 breaks the paragraph into lines that fit the block's width,
//! lines them up vertically by `vertical-align` and horizontally by
//! `text-align`, and keeps the result as fragments for paint.

use crate::block::Floats;
use crate::layout::{
    Collapse, Cx, Extra, Fit, Out, View, contribution, definite_height, percent_base, set_width,
    sides, used_height,
};
use crate::style::{BoxStyle, Display, EvenLines, LEFT, LineHeight, Lp, Size, VAlign};
use crate::text::{Break, Metrics, Run, Shaped};
use crate::tree::{ABS, BFC, BLOCK_IN_INLINE, FLOAT, IFC, Kind, NONE};
use prism_css::kw;
use std::ops::Range;
use std::sync::Arc;

/// One step of a paragraph, in text order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seg {
    /// A piece of shaped text, by its place in [`Shaped::pieces`].
    Piece(u32),
    /// The start and end of an inline box.
    Open(u32),
    Close(u32),
    /// An inline-block, image or other box that sits in a line whole.
    Atomic(u32),
    Float(u32),
    Abs(u32),
    /// `<br>`.
    Break(u32),
    /// A block inside an inline box: a line of its own.
    Block(u32),
}

/// A shaped paragraph.
#[derive(Debug)]
pub struct Para {
    pub text: String,
    pub shaped: Shaped,
    pub segs: Vec<Seg>,
    /// The text box each run of `shaped` came from.
    pub run_box: Vec<u32>,
}

/// A paragraph broken into lines.
#[derive(Debug, Default)]
pub struct Lines {
    pub lines: Vec<Line>,
    pub frags: Vec<Frag>,
}

/// One line, from the top of its block's border box.
#[derive(Debug, Clone)]
pub struct Line {
    pub y: f32,
    pub h: f32,
    /// From the line's top.
    pub baseline: f32,
    pub frags: Range<u32>,
}

/// Something drawn in a line, placed from the top-left corner of the
/// paragraph's block (its border box).
#[derive(Debug, Clone)]
pub struct Frag {
    pub kind: FragKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Where the baseline is, from the block's top.
    pub baseline: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FragKind {
    /// Glyphs of a text box: a range of [`Shaped::glyphs`].
    Text { b: u32, glyphs: Range<u32> },
    /// The part of an inline box on this line, with padding and border;
    /// `first` and `last` say whether it starts and ends here.
    Inline { b: u32, first: bool, last: bool },
}

/// Gives the paragraph of `b`, building and shaping it if needed.
fn para(cx: &Cx, v: &mut View, b: u32) -> Arc<Extra> {
    if let Some(e) = &v.get(b).extra
        && matches!(**e, Extra::Lines(..))
    {
        return e.clone();
    }
    let p = build(cx, b);
    let e = Arc::new(Extra::Lines(p, None));
    v.set(b).extra = Some(e.clone());
    e
}

fn para_of(extra: &Extra) -> &Para {
    match extra {
        Extra::Lines(p, _) => p,
        _ => unreachable!("only blocks with lines have paragraphs"),
    }
}

/// Collects and shapes the paragraph of block `b`.
fn build(cx: &Cx, b: u32) -> Para {
    let mut c = Collect {
        cx,
        text: String::new(),
        runs: Vec::new(),
        run_box: Vec::new(),
        segs: Vec::new(),
        space: true,
    };
    c.children(b);
    // A collapsible space at the very end goes.
    if c.space
        && let Some(r) = c.runs.last_mut()
        && r.range.end == c.text.len()
        && c.text.ends_with(' ')
        && cx.style(c.run_box[c.run_box.len() - 1]).space.collapse
    {
        c.text.pop();
        r.range.end -= 1;
    }
    let style = cx.style(b);
    let shaped = cx.shaper.shape(&c.text, &c.runs, style.rtl);
    // Each run's pieces replace its place holder.
    let mut by_run: Vec<Range<u32>> = vec![0..0; c.runs.len()];
    let mut start = 0;
    for (i, p) in shaped.pieces.iter().enumerate() {
        let r = p.run as usize;
        if i == 0 || shaped.pieces[i - 1].run as usize != r {
            start = i as u32;
        }
        by_run[r] = start..i as u32 + 1;
    }
    let mut segs = Vec::with_capacity(shaped.pieces.len() + c.segs.len());
    for s in c.segs {
        match s {
            // A run's place holder: Piece(run number).
            Seg::Piece(run) => segs.extend(by_run[run as usize].clone().map(Seg::Piece)),
            s => segs.push(s),
        }
    }
    Para {
        text: c.text,
        shaped,
        segs,
        run_box: c.run_box,
    }
}

struct Collect<'a> {
    cx: &'a Cx<'a>,
    text: String,
    runs: Vec<Run>,
    run_box: Vec<u32>,
    segs: Vec<Seg>,
    /// Whether the text so far ends in a space a following space would
    /// collapse into (or is at a line start).
    space: bool,
}

impl Collect<'_> {
    fn children(&mut self, b: u32) {
        let cx = self.cx;
        for c in cx.boxes.children(b) {
            let d = cx.boxes.get(c);
            match d.kind {
                Kind::Marker => {}
                Kind::Text => self.text(c),
                Kind::Break => {
                    self.segs.push(Seg::Break(c));
                    self.space = true;
                }
                _ if d.has(ABS) => self.segs.push(Seg::Abs(c)),
                _ if d.has(FLOAT) => self.segs.push(Seg::Float(c)),
                _ if d.has(BLOCK_IN_INLINE) => {
                    self.segs.push(Seg::Block(c));
                    self.space = true;
                }
                Kind::Inline => {
                    self.segs.push(Seg::Open(c));
                    self.children(c);
                    self.segs.push(Seg::Close(c));
                }
                _ => {
                    self.segs.push(Seg::Atomic(c));
                    self.space = false;
                }
            }
        }
    }

    fn text(&mut self, b: u32) {
        let s = self.cx.style(b);
        let raw = self.cx.boxes.text_of(b);
        self.text.reserve(raw.len());
        let start = self.text.len();
        let transform = s.text_transform;
        let mut word_start = self.text.is_empty() || self.space;
        let push = |out: &mut String, ch: char, word_start: bool| {
            use kw::text_transform as t;
            match transform {
                t::UPPERCASE => out.extend(ch.to_uppercase()),
                t::LOWERCASE => out.extend(ch.to_lowercase()),
                t::CAPITALIZE if word_start => out.extend(ch.to_uppercase()),
                _ => out.push(ch),
            }
        };
        // Most text: spaces collapse and letters stay as they are, so whole
        // words are copied at once.
        let plain = s.space.collapse && s.space.join_lines && transform == kw::text_transform::NONE;
        let is_space = |b: &u8| matches!(b, b' ' | b'\n' | b'\t' | b'\x0c' | b'\r');
        let mut rest = if plain { raw } else { "" };
        while let Some(first) = rest.as_bytes().first() {
            let spaces = is_space(first);
            let same = |b: &u8| is_space(b) == spaces;
            let end = rest.bytes().position(|b| !same(&b)).unwrap_or(rest.len());
            if !spaces {
                self.text.push_str(&rest[..end]);
            } else if !self.space {
                self.text.push(' ');
            }
            self.space = spaces;
            rest = &rest[end..];
        }
        let mut chars = if plain { "" } else { raw }.chars().peekable();
        while let Some(ch) = chars.next() {
            let ch = if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    continue;
                }
                '\n'
            } else {
                ch
            };
            if s.space.collapse {
                match ch {
                    '\n' if !s.space.join_lines => {
                        // pre-line: a forced break, with the spaces before it gone.
                        if self.text.len() > start && self.text.ends_with(' ') {
                            self.text.pop();
                        }
                        self.text.push('\n');
                        self.space = true;
                    }
                    ' ' | '\n' | '\t' | '\x0c' => {
                        if !self.space {
                            self.text.push(' ');
                            self.space = true;
                        }
                    }
                    _ => {
                        push(&mut self.text, ch, word_start);
                        self.space = false;
                    }
                }
            } else {
                push(&mut self.text, ch, word_start);
                self.space = ch == '\n';
            }
            word_start = ch.is_whitespace() || ch == '-';
        }
        if self.text.len() == start {
            return;
        }
        let run = self.runs.len() as u32;
        self.runs.push(Run {
            range: start..self.text.len(),
            font: s.font.clone(),
            letter_spacing: s.letter_spacing,
            word_spacing: s.word_spacing.of(s.font.size),
            break_all: s.break_all,
            keep_all: s.keep_all,
        });
        self.run_box.push(b);
        self.segs.push(Seg::Piece(run));
    }
}

/// The width an inline box adds where it starts and where it ends:
/// margin, border and padding.
fn edges(v: &View, b: u32) -> (f32, f32) {
    let o = v.get(b);
    (
        o.margin[3] + o.border[3] + o.padding[3],
        o.margin[1] + o.border[1] + o.padding[1],
    )
}

/// Whether lines may wrap after piece `i`.
fn piece_break(cx: &Cx, p: &Para, i: u32) -> Break {
    let piece = &p.shaped.pieces[i as usize];
    match piece.brk {
        Break::Allowed if !cx.style(p.run_box[piece.run as usize]).space.wrap => Break::No,
        b => b,
    }
}

/// Step 1: shapes the paragraph and measures its narrowest and widest.
pub fn intrinsic(cx: &Cx, v: &mut View, b: u32) -> (f32, f32) {
    let e = para(cx, v, b);
    let p = para_of(&e);
    let wrap = cx.style(b).space.wrap;
    let indent = cx.style(b).text_indent.px;
    let (mut min, mut max) = (0.0f32, 0.0f32);
    let (mut chunk, mut line) = (indent, indent);
    let mut hang = 0.0;
    for &s in &p.segs {
        match s {
            Seg::Piece(i) => {
                let piece = &p.shaped.pieces[i as usize];
                chunk += piece.width;
                line += piece.width;
                hang = piece.space;
                if cx.style(p.run_box[piece.run as usize]).break_min {
                    // Any letter may end the line, so the widest one is all
                    // the room it needs.
                    let glyphs = &p.shaped.glyphs;
                    let glyphs = &glyphs[piece.glyphs.start as usize..piece.glyphs.end as usize];
                    let letters = glyphs.chunk_by(|a, b| a.cluster == b.cluster);
                    let widest = letters
                        .map(|l| l.iter().map(|g| g.advance).sum())
                        .fold(0.0, f32::max);
                    min = min.max(chunk - piece.width).max(widest);
                    chunk = 0.0;
                }
                match piece_break(cx, p, i) {
                    Break::No => {}
                    Break::Allowed => {
                        min = min.max(chunk - piece.space);
                        chunk = 0.0;
                    }
                    Break::Mandatory => {
                        min = min.max(chunk - piece.space);
                        max = max.max(line - piece.space);
                        (chunk, line, hang) = (0.0, 0.0, 0.0);
                    }
                }
            }
            Seg::Open(c) => {
                let l = edges_px(cx, c).0;
                chunk += l;
                line += l;
                hang = 0.0;
            }
            Seg::Close(c) => {
                let r = edges_px(cx, c).1;
                chunk += r;
                line += r;
                hang = 0.0;
            }
            Seg::Atomic(c) | Seg::Float(c) => {
                let (cmin, cmax) = (contribution(cx, v, c, false), contribution(cx, v, c, true));
                if wrap {
                    min = min.max(chunk - hang).max(cmin);
                    chunk = 0.0;
                } else {
                    chunk += cmin;
                }
                line += cmax;
                hang = 0.0;
            }
            Seg::Break(_) | Seg::Block(_) => {
                min = min.max(chunk - hang);
                max = max.max(line - hang);
                if let Seg::Block(c) = s {
                    min = min.max(contribution(cx, v, c, false));
                    max = max.max(contribution(cx, v, c, true));
                }
                (chunk, line, hang) = (0.0, 0.0, 0.0);
            }
            Seg::Abs(_) => {}
        }
    }
    min = min.max(chunk - hang);
    max = max.max(line - hang);
    (min, max)
}

/// An inline box's start and end widths from its style alone (lengths,
/// not percentages), for measuring before widths are known.
fn edges_px(cx: &Cx, b: u32) -> (f32, f32) {
    let s = cx.style(b);
    let m = |i: usize| s.margin[i].map_or(0.0, |m| m.px);
    (
        m(3) + s.border[3] + s.padding[3].px,
        m(1) + s.border[1] + s.padding[1].px,
    )
}

/// Step 2: sizes the boxes that sit in the lines, and the sides of the
/// inline boxes.
pub fn size_children(cx: &Cx, v: &mut View, b: u32) {
    let e = para(cx, v, b);
    let p = para_of(&e);
    let out = v.get(b);
    // In columns, lines are as wide as a column.
    let cbw = out.content_w();
    let cbw = crate::block::columns(cx, b, cbw).map_or(cbw, |(_, w, _)| w);
    let cbh = percent_base(cx, v, b);
    for &s in &p.segs {
        match s {
            Seg::Open(c) => {
                let (margin, padding, border) = sides(cx, c, cbw);
                let o = v.set(c);
                o.margin = margin;
                o.padding = padding;
                o.border = border;
            }
            // Boxes in lines take no room beyond their margins, so they
            // shrink to fit; a replaced box's width comes from its image.
            Seg::Atomic(c) | Seg::Float(c) => set_width(cx, v, c, cbw, cbh, Fit::Shrink(cbw)),
            Seg::Block(c) => set_width(cx, v, c, cbw, cbh, Fit::Fill),
            _ => {}
        }
    }
}

/// An item placed on a line.
#[derive(Debug, Clone)]
struct Item {
    seg: Seg,
    /// For pieces: the glyphs, which an emergency break may split.
    glyphs: Range<u32>,
    w: f32,
    /// Spaces at the end that hang past the line's end.
    hang: f32,
    level: u8,
}

/// What a line needs to know about each inline box on it.
#[derive(Debug, Clone, Copy)]
struct BoxMetrics {
    /// Ascent and descent of its font.
    a: f32,
    d: f32,
    /// The leading (line height - (a + d)) split above and below the
    /// letters. Browsers floor the top half to a whole pixel and give the
    /// rest to the bottom, so 1px of leading all goes below.
    lead_above: f32,
    lead_below: f32,
    x_height: f32,
    font_size: f32,
    line_height: f32,
}

/// Splits `leading` into the space above the letters and below them.
fn split_leading(leading: f32) -> (f32, f32) {
    let above = (leading / 2.0).floor();
    (above, leading - above)
}

fn metrics_of(cx: &Cx, s: &BoxStyle) -> BoxMetrics {
    let m: Metrics = cx.shaper.metrics(&s.font);
    let lh = s.line_height_px(m.normal_line());
    let (lead_above, lead_below) = split_leading(lh - (m.ascent + m.descent));
    BoxMetrics {
        a: m.ascent,
        d: m.descent,
        lead_above,
        lead_below,
        x_height: m.x_height,
        font_size: s.font.size,
        line_height: lh,
    }
}

/// Which ends of `b`'s lines `text-box-trim` cuts: its own, and those of
/// the blocks it is the first (bit 1) or last (bit 2) one in, with no
/// padding or border between (CSS Inline 3, section 5.1).
fn trims(cx: &Cx, b: u32) -> u8 {
    let mut found = 0;
    for (bit, side) in [(1, 0), (2, 2)] {
        let mut c = b;
        loop {
            let s = cx.style(c);
            found |= s.text_trim & bit;
            let p = cx.boxes.get(c).parent;
            // A box's own edges stand between its line and the boxes
            // around it, but not between the line and it.
            let edge = s.padding[side] != Lp::ZERO || s.border[side] != 0.0;
            if found & bit != 0 || edge || c == 0 || cx.kind(p) != Kind::Block || cx.has(p, IFC) {
                break;
            }
            let mut flow = cx.boxes.children(p).filter(|&k| {
                !cx.has(k, ABS | FLOAT) && !matches!(cx.kind(k), Kind::Marker | Kind::Text)
            });
            let end = if bit == 1 { flow.next() } else { flow.last() };
            if end != Some(c) {
                break;
            }
            c = p;
        }
    }
    found
}

/// How far above and below the baseline `text-box-edge` cuts text in style
/// `s` to.
fn text_edges(cx: &Cx, s: &BoxStyle) -> (f32, f32) {
    use kw::text_box_edge::*;
    let m = cx.shaper.metrics(&s.font);
    let over = match s.text_edge {
        CAP_TEXT | CAP_ALPHABETIC => m.cap_height,
        EX_TEXT | EX_ALPHABETIC => m.x_height,
        _ => m.ascent,
    };
    let under = match s.text_edge {
        CAP_ALPHABETIC | EX_ALPHABETIC | TEXT_ALPHABETIC => 0.0,
        _ => m.descent,
    };
    (over, under)
}

/// How much wider than its line text may be and still fit: Chrome's
/// smallest unit of length, 1/64px.
const FIT: f32 = 1.0 / 64.0 + 1e-4;

/// Step 3: breaks the paragraph into lines and places everything on them.
/// With floats, `bx` and `by` say where `b`'s border box is among them.
/// Returns the height of the content.
pub fn finish(cx: &Cx, v: &mut View, b: u32, mut floats: Option<(&mut Floats, f32, f32)>) -> f32 {
    let e = para(cx, v, b);
    let p = para_of(&e);
    let s = cx.style(b);
    let out = v.get(b).clone();
    let (x0, y0) = (out.content_x(), out.content_y());
    let columns = crate::block::columns(cx, b, out.content_w());
    let width = columns.map_or(out.content_w(), |(_, w, _)| w);
    let root = metrics_of(cx, s);
    let strut = root.line_height;
    let mut lb = LineBuilder {
        cx,
        p,
        b,
        x0,
        lines: Lines::default(),
        y: 0.0,
        open: Vec::new(),
        first: true,
        trail: None,
        lead: None,
        top_collapses: !cx.has(b, BFC) && out.padding[0] + out.border[0] == 0.0,
        root,
        face_metrics: p
            .shaped
            .fonts
            .iter()
            .any(|&f| cx.shaper.face_metrics(f, 1.0).is_some()),
        used: Vec::new(),
        scratch: Scratch::default(),
    };
    // About one fragment for each piece of text and each box.
    lb.lines.frags.reserve(p.segs.len());
    let mut items: Vec<Item> = Vec::with_capacity(p.segs.len().min(64));
    let mut i = 0;
    let segs = &p.segs;
    // The room on the current line: its left edge and width.
    let room = |y: f32, floats: &Option<(&mut Floats, f32, f32)>| -> (f32, f32) {
        match floats {
            Some((fl, bx, by)) if !fl.is_empty() => {
                let l = bx + x0;
                let (bl, br) = fl.band(by + y0 + y, by + y0 + y + strut, l, l + width);
                (bl - l, (br - bl).max(0.0))
            }
            _ => (0.0, width),
        }
    };
    let indent = s.text_indent.of(width);
    let (mut left, mut avail) = room(0.0, &floats);
    let mut line_w = if lb.first { indent } else { 0.0 };
    let mut done_floats: Vec<u32> = Vec::new();
    // Where evened-out lines end, last first. Floats leave lines as they are.
    let mut ends = match floats.as_ref() {
        _ if s.even_lines == EvenLines::No || columns.is_some() => Vec::new(),
        Some((fl, _, by)) if fl.next_y(by + y0).is_some() => Vec::new(),
        _ => even_lines(cx, v, p, s, width, indent),
    };
    while i < segs.len() {
        let seg = segs[i];
        let mut force = false;
        match seg {
            Seg::Piece(k) => {
                let piece = &p.shaped.pieces[k as usize];
                items.push(Item {
                    seg,
                    glyphs: piece.glyphs.clone(),
                    w: piece.width,
                    hang: piece.space,
                    level: piece.level,
                });
                line_w += piece.width;
                force = piece_break(cx, p, k) == Break::Mandatory;
            }
            Seg::Open(c) | Seg::Close(c) => {
                let (l, r) = edges(v, c);
                let w = if matches!(seg, Seg::Open(_)) { l } else { r };
                items.push(Item {
                    seg,
                    glyphs: 0..0,
                    w,
                    hang: 0.0,
                    level: u8::from(s.rtl),
                });
                line_w += w;
            }
            Seg::Atomic(c) => {
                let w = v.get(c).outer_w();
                items.push(Item {
                    seg,
                    glyphs: 0..0,
                    w,
                    hang: 0.0,
                    level: u8::from(s.rtl),
                });
                line_w += w;
            }
            Seg::Float(c) => {
                if let Some((fl, bx, by)) = floats.as_mut() {
                    if !done_floats.contains(&c) {
                        done_floats.push(c);
                        let co = v.get(c).clone();
                        let l = *bx + x0;
                        let used = line_w - items.last().map_or(0.0, |it| it.hang);
                        // On this line if it fits beside what is there, else below it.
                        let fits = co.outer_w() <= avail - used + FIT;
                        let empty = !items
                            .iter()
                            .any(|it| matches!(it.seg, Seg::Piece(_) | Seg::Atomic(_)));
                        let y = if fits || empty { lb.y } else { lb.y + strut };
                        let (fx, fy) = fl.place(
                            cx.style(c),
                            co.outer_w(),
                            co.outer_h(),
                            *by + y0 + y,
                            l,
                            l + width,
                        );
                        let o = v.set(c);
                        o.x = fx - *bx + co.margin[3];
                        o.y = fy - *by + co.margin[0];
                        o.lp = b;
                        let (nl, na) = room(lb.y, &floats);
                        left = nl;
                        avail = na;
                    }
                } else {
                    let co = v.get(c).clone();
                    let o = v.set(c);
                    o.x = if cx.style(c).float == LEFT {
                        x0 + co.margin[3]
                    } else {
                        x0 + width - co.w - co.margin[1]
                    };
                    o.y = y0 + lb.y + co.margin[0];
                    o.lp = b;
                }
                items.push(Item {
                    seg,
                    glyphs: 0..0,
                    w: 0.0,
                    hang: 0.0,
                    level: 0,
                });
            }
            Seg::Abs(_) => items.push(Item {
                seg,
                glyphs: 0..0,
                w: 0.0,
                hang: 0.0,
                level: 0,
            }),
            Seg::Break(_) => {
                items.push(Item {
                    seg,
                    glyphs: 0..0,
                    w: 0.0,
                    hang: 0.0,
                    level: 0,
                });
                force = true;
            }
            Seg::Block(_) => force = true,
        }
        i += 1;
        // Lines end until what is left fits: a long word moved to a line of
        // its own may still be too wide for it.
        let whole = matches!(seg, Seg::Break(_) | Seg::Block(_));
        while !whole && line_w - items.last().map_or(0.0, |it| it.hang) > avail + FIT {
            match last_break(cx, p, &items, s.space.wrap) {
                Some(at) => {
                    // Break at the last chance; the rest starts the next line.
                    lb.line(v, &items[..at], left, avail, false, &mut floats, indent);
                    items.drain(..at);
                    line_w = items.iter().map(|it| it.w).sum();
                    (left, avail) = room(lb.y, &floats);
                    continue;
                }
                _ => {
                    // Floats beside a line leave too little room for what
                    // comes first on it: go below them. Letters that may
                    // break anywhere stay while one of them fits; text that
                    // does not wrap stays, as does a line that has text
                    // before a float in it.
                    let text = items.iter().position(|it| matches!(it.seg, Seg::Piece(_)));
                    let letter =
                        text.and_then(|t| p.shaped.glyphs.get(items[t].glyphs.start as usize));
                    let stays = !s.space.wrap
                        || s.break_anywhere && letter.is_some_and(|g| g.advance <= avail + FIT)
                        || text.is_some_and(|t| {
                            items[t..].iter().any(|it| matches!(it.seg, Seg::Float(_)))
                        });
                    if let Some((fl, _, by)) = floats.as_ref()
                        && !stays
                        && let Some(next) = fl.next_y(*by + y0 + lb.y)
                        && avail < width
                    {
                        lb.y = next - *by - y0;
                        (left, avail) = room(lb.y, &floats);
                        continue;
                    }
                    // Cut the line, and cut again while what is left is
                    // still too wide: a long word can fill many lines.
                    let mut cut_any = false;
                    while let Some(split) = emergency(cx, p, &items, avail) {
                        let mut rest = items.split_off(split.0);
                        if let Some((cut, tail)) = split.1 {
                            items.push(cut);
                            rest[0] = tail;
                        }
                        lb.line(v, &items, left, avail, false, &mut floats, indent);
                        items = rest;
                        line_w = items.iter().map(|it| it.w).sum();
                        (left, avail) = room(lb.y, &floats);
                        cut_any = true;
                        if line_w <= avail + FIT {
                            break;
                        }
                    }
                    if cut_any {
                        continue;
                    }
                    break;
                }
            }
        }
        if ends.last() == Some(&i) {
            ends.pop();
            if !force && !items.is_empty() {
                lb.line(v, &items, left, avail, false, &mut floats, indent);
                items.clear();
                (left, avail) = room(lb.y, &floats);
                line_w = 0.0;
            }
        }
        if force {
            lb.line(v, &items, left, avail, true, &mut floats, indent);
            items.clear();
            if let Seg::Block(c) = seg {
                lb.block(v, c);
            }
            (left, avail) = room(lb.y, &floats);
            line_w = 0.0;
        }
    }
    if !items.is_empty() {
        lb.line(v, &items, left, avail, true, &mut floats, indent);
    }
    let mut lines = lb.lines;
    let content = lines.lines.last().map_or(0.0, |l| l.y + l.h - y0).max(lb.y);
    let content = match columns {
        Some((n, w, gap)) if lines.lines.len() > 1 => {
            balance_lines(cx, v, b, &mut lines, n, w + gap, y0)
        }
        _ => content,
    };
    // `-webkit-line-clamp`: the box ends with its last line that counts.
    let content = match s.line_clamp {
        0 => content,
        n => lines
            .lines
            .iter()
            .filter(|l| l.h > 0.0)
            .nth(n as usize - 1)
            .map_or(content, |l| l.y + l.h - y0),
    };
    // `text-box-trim` cuts the room above the first line's text and below
    // the last one's.
    let trim = match cx.boxes.trims {
        true => trims(cx, b),
        false => 0,
    };
    let (over, under) = match trim {
        0 => (0.0, 0.0),
        _ => text_edges(cx, s),
    };
    let (mut content, mut cut) = (content, 0.0);
    if trim & 2 != 0
        && let Some(last) = lines.lines.iter().rfind(|l| l.h > 0.0)
    {
        content -= last.h - last.baseline - under;
    }
    if trim & 1 != 0
        && let Some(first) = lines.lines.iter().find(|l| l.h > 0.0)
    {
        cut = first.baseline - over;
        content -= cut;
    }
    // A last block's bottom margin joins the paragraph's when it may.
    let (trail, lead) = (lb.trail, lb.lead);
    let bottom_collapses = trail.is_some()
        && !cx.has(b, BFC)
        && out.padding[2] + out.border[2] == 0.0
        && out.fixed_h.is_nan()
        && definite_height(cx, v, b).is_none();
    let mut content = match trail {
        Some(t) if !bottom_collapses => content + t.value(),
        _ => content,
    };
    if cx.has(b, BFC) {
        if let Some((fl, _, by)) = floats.as_ref()
            && cx.has(b, crate::tree::FLOATS)
        {
            content = content.max(fl.bottom() - by - y0);
        }
        // Floats in the lines are inside too.
        for &s in &p.segs {
            if let Seg::Float(c) = s {
                let co = v.get(c);
                content = content.max(co.y + co.h + co.margin[2] - y0);
            }
        }
    }
    let h = used_height(cx, v, b, content);
    // `align-content` moves the lines down in a taller box.
    let dy = crate::block::content_shift(cx, b, h - out.bp()[1], content) - cut;
    if dy != 0.0 {
        lines.lines.iter_mut().for_each(|l| l.y += dy);
        for f in &mut lines.frags {
            f.y += dy;
            f.baseline += dy;
        }
    }
    let baseline = lines.lines.first().map_or(f32::NAN, |l| l.y + l.baseline);
    let last_baseline = lines.lines.last().map_or(f32::NAN, |l| l.y + l.baseline);
    // Lines with nothing on them count for nothing; text with no line height
    // is still there, and has a baseline, unless its font has no size.
    let bare = |l: &Line| {
        let frags = &lines.frags[l.frags.start as usize..l.frags.end as usize];
        l.h == 0.0
            && !frags
                .iter()
                .any(|f| f.h > 0.0 && matches!(f.kind, FragKind::Text { .. }))
    };
    let empty = lines.lines.iter().all(bare);
    let height = definite_height(cx, v, b);
    let no_height = (out.fixed_h.is_nan() && height.is_none()) || height == Some(0.0);
    let through = empty
        && content == 0.0
        && !cx.has(b, BFC)
        && no_height
        && out.padding[0] + out.padding[2] + out.border[0] + out.border[2] == 0.0
        && (matches!(s.min_height, Size::Auto) || s.min_height == Size::Lp(crate::style::Lp::ZERO));
    let para_arc = match &*e {
        Extra::Lines(_, _) => e.clone(),
        _ => unreachable!(),
    };
    let o = v.set(b);
    o.h = h;
    o.baseline = if empty { f32::NAN } else { baseline };
    o.last_baseline = if empty { f32::NAN } else { last_baseline };
    o.mt = Collapse::of(o.margin[0]).join(lead.unwrap_or_default());
    o.mb = Collapse::of(o.margin[2]);
    if bottom_collapses && let Some(t) = trail {
        o.mb = o.mb.join(t);
    }
    o.through = through;
    if through {
        o.mb = o.mt.join(o.mb);
    }
    // Keep the paragraph and add its lines.
    let Extra::Lines(_, _) = &*para_arc else {
        unreachable!()
    };
    o.extra = Some(Arc::new(Extra::Lines(
        match Arc::try_unwrap(para_arc) {
            Ok(Extra::Lines(p, _)) => p,
            Ok(_) => unreachable!(),
            Err(shared) => clone_para(&shared),
        },
        Some(lines),
    )));
    marker(cx, v, b);
    if dy != 0.0 {
        shift_placed(cx, v, b, b, dy);
    }
    content
}

/// Moves `b`'s lines into `n` columns `step` apart, so the tallest is as
/// short as it can be, with what is on them. Gives the content height.
fn balance_lines(
    cx: &Cx,
    v: &mut View,
    b: u32,
    lines: &mut Lines,
    n: usize,
    step: f32,
    y0: f32,
) -> f32 {
    let spans: Vec<(f32, f32)> = lines
        .lines
        .iter()
        .map(|l| (l.y - y0, l.y - y0 + l.h))
        .collect();
    let starts = crate::block::column_starts(&spans, n);
    // Each line's column and how far it rises.
    let mut moves = vec![(0.0f32, 0.0f32); spans.len()];
    let mut tallest = 0.0f32;
    for (col, &first) in starts.iter().enumerate() {
        let end = starts.get(col + 1).copied().unwrap_or(spans.len());
        let lift = spans[first].0 - spans[0].0;
        for m in &mut moves[first..end] {
            *m = (col as f32 * step, lift);
        }
        tallest = tallest.max(spans[end - 1].1 - spans[first].0);
    }
    for (line, &(dx, lift)) in lines.lines.iter_mut().zip(&moves) {
        line.y -= lift;
        for f in &mut lines.frags[line.frags.start as usize..line.frags.end as usize] {
            f.x += dx;
            f.y -= lift;
            f.baseline -= lift;
        }
    }
    // Boxes placed in the lines go with the line they start on.
    let tops: Vec<f32> = spans.iter().map(|s| s.0 + y0).collect();
    let line_of = |y: f32| tops.iter().rposition(|&t| t <= y + 0.01).unwrap_or(0);
    move_placed(cx, v, b, b, &|y| moves[line_of(y)]);
    spans[0].0.max(0.0) + tallest
}

/// Moves every box in `under` that `b`'s lines placed by what `by` gives
/// for its top: across, and up.
fn move_placed(cx: &Cx, v: &mut View, b: u32, under: u32, by: &dyn Fn(f32) -> (f32, f32)) {
    let kids: Vec<u32> = cx.boxes.children(under).collect();
    for c in kids {
        if cx.kind(c) == Kind::Marker {
            continue;
        }
        if v.get(c).lp == b {
            let abs = cx.has(c, ABS);
            let o = v.set(c);
            let y = if abs { o.static_pos[1] } else { o.y };
            let (dx, lift) = by(y);
            if abs {
                o.static_pos[0] += dx;
                o.static_pos[1] -= lift;
            } else {
                o.x += dx;
                o.y -= lift;
            }
        }
        if cx.kind(c) == Kind::Inline {
            move_placed(cx, v, b, c, by);
        }
    }
}

/// Moves down by `dy` every box in `under` that `b`'s lines placed, which
/// is everything inside its inline boxes too.
fn shift_placed(cx: &Cx, v: &mut View, b: u32, under: u32, dy: f32) {
    let kids: Vec<u32> = cx.boxes.children(under).collect();
    for c in kids {
        if cx.kind(c) == Kind::Marker {
            continue;
        }
        if v.get(c).lp == b {
            let o = v.set(c);
            if cx.has(c, ABS) {
                o.static_pos[1] += dy;
            } else {
                o.y += dy;
            }
        }
        if cx.kind(c) == Kind::Inline {
            shift_placed(cx, v, b, c, dy);
        }
    }
}

fn clone_para(e: &Extra) -> Para {
    let p = para_of(e);
    Para {
        text: p.text.clone(),
        shaped: p.shaped.clone(),
        segs: p.segs.clone(),
        run_box: p.run_box.clone(),
    }
}

/// Some segments no line may break inside, for [`even_lines`].
struct Chunk {
    /// The segment after its last.
    end: usize,
    /// How wide everything up to its end is, and the space at its end.
    upto: f32,
    hang: f32,
}

/// `text-wrap: balance` and `pretty`: the segments that lines end before,
/// last first, or none if lines simply fill up. These are Chrome's rules,
/// found by comparing its lines for some 400 random paragraphs.
fn even_lines(cx: &Cx, v: &View, p: &Para, s: &BoxStyle, width: f32, indent: f32) -> Vec<usize> {
    let skip =
        !s.space.wrap || s.line_clamp > 0 || p.segs.iter().any(|seg| matches!(seg, Seg::Float(_)));
    let mut ends = Vec::new();
    if skip {
        return ends;
    }
    let mut chunks: Vec<Chunk> = Vec::new();
    let (mut upto, mut hang) = (indent, 0.0);
    let mut may_break = false;
    for (i, &seg) in p.segs.iter().enumerate() {
        // A line may break before this segment, unless a box ends with it.
        let atomic = matches!(seg, Seg::Atomic(_));
        if (may_break && !matches!(seg, Seg::Close(_))) || (atomic && i > 0) {
            chunks.push(Chunk { end: i, upto, hang });
            may_break = false;
        }
        let mut last = i + 1 == p.segs.len();
        match seg {
            Seg::Piece(k) => {
                let piece = &p.shaped.pieces[k as usize];
                upto += piece.width;
                hang = piece.space;
                match piece_break(cx, p, k) {
                    Break::No => may_break = false,
                    Break::Allowed => may_break = true,
                    Break::Mandatory => last = true,
                }
            }
            Seg::Open(c) | Seg::Close(c) => {
                let (l, r) = edges(v, c);
                let w = if matches!(seg, Seg::Open(_)) { l } else { r };
                upto += w;
                if w != 0.0 {
                    hang = 0.0;
                }
            }
            Seg::Atomic(c) => {
                upto += v.get(c).outer_w();
                (hang, may_break) = (0.0, true);
            }
            Seg::Break(_) | Seg::Block(_) => last = true,
            Seg::Float(_) | Seg::Abs(_) => {}
        }
        if last {
            let end = i + 1;
            chunks.push(Chunk { end, upto, hang });
            even_paragraph(&chunks, s.even_lines, width, &mut ends);
            if s.even_lines == EvenLines::All {
                // Chrome balances only the text before the first `<br>`.
                break;
            }
            chunks.clear();
            (upto, hang, may_break) = (0.0, 0.0, false);
        }
    }
    ends.reverse();
    ends
}

/// The same for one run of text with no forced break in it: adds where its
/// lines end, but for the last.
fn even_paragraph(chunks: &[Chunk], which: EvenLines, width: f32, ends: &mut Vec<usize>) {
    let n = chunks.len();
    // How long a line of chunks `a..b` is.
    let long = |a: usize, b: usize| {
        let from = if a == 0 { 0.0 } else { chunks[a - 1].upto };
        chunks[b - 1].upto - from - chunks[b - 1].hang
    };
    let fits = |a: usize, b: usize| long(a, b) <= width + FIT;
    // The chunk each line starts with when every line is filled.
    let mut full = vec![0];
    for i in 1..n {
        if !fits(full[full.len() - 1], i + 1) {
            full.push(i);
        }
    }
    let last = full[full.len() - 1];
    let from = match which {
        EvenLines::All if (2..=6).contains(&full.len()) => 0,
        // One word under a third of the line: give it company.
        EvenLines::Last if full.len() > 1 && last + 1 == n && long(last, n) < width / 3.0 => {
            full.len().saturating_sub(4)
        }
        _ => return,
    };
    let first = full[from];
    // The best way to fill lines up to each chunk: how bad it is (the sum
    // of the squares of the room left over) and where its last line starts.
    let mut best: Vec<(f32, usize)> = vec![(f32::INFINITY, 0); n + 1];
    best[first] = (0.0, first);
    for end in first + 1..=n {
        let free = end == n && which == EvenLines::Last;
        for start in (first..end).rev() {
            if !fits(start, end) {
                break;
            }
            if free && start + 1 == n {
                continue;
            }
            let left = if free { 0.0 } else { width - long(start, end) };
            let bad = best[start].0 + left * left;
            if bad <= best[end].0 {
                best[end] = (bad, start);
            }
        }
    }
    if !best[n].0.is_finite() {
        return;
    }
    let mut lines = Vec::new();
    let mut at = best[n].1;
    while at > first {
        lines.push(chunks[at - 1].end);
        at = best[at].1;
    }
    ends.extend(full[1..=from].iter().map(|&i| chunks[i - 1].end));
    ends.extend(lines.into_iter().rev());
}

/// The last place before its end where a line holding `items` may break:
/// how many items go on the line.
fn last_break(cx: &Cx, p: &Para, items: &[Item], wrap: bool) -> Option<usize> {
    let mut last = None;
    let mut at = None;
    for (j, it) in items.iter().enumerate() {
        match it.seg {
            Seg::Piece(k) if piece_break(cx, p, k) == Break::Allowed => at = Some(j + 1),
            // A box that ends right where the line may break ends on it.
            Seg::Close(_) if at == Some(j) => at = Some(j + 1),
            Seg::Atomic(_) if wrap => {
                if j > 0 {
                    last = Some(j);
                }
                at = Some(j + 1);
            }
            _ => {}
        }
        if let Some(a) = at
            && a > 0
            && a < items.len()
        {
            last = Some(a);
        }
    }
    last
}

/// Splits a word too long for any line, if its style lets it break
/// anywhere: gives how many items fit, and the two halves of the item
/// that is cut.
#[allow(clippy::type_complexity)]
fn emergency(
    cx: &Cx,
    p: &Para,
    items: &[Item],
    avail: f32,
) -> Option<(usize, Option<(Item, Item)>)> {
    let mut w = 0.0;
    for (j, it) in items.iter().enumerate() {
        if w + it.w <= avail + FIT {
            w += it.w;
            continue;
        }
        let Seg::Piece(k) = it.seg else {
            return (j > 0).then_some((j, None));
        };
        let piece = &p.shaped.pieces[k as usize];
        if !cx.style(p.run_box[piece.run as usize]).break_anywhere {
            return None;
        }
        let mut cut = it.glyphs.start;
        let mut cw = 0.0;
        while cut < it.glyphs.end {
            let g = p.shaped.glyphs[cut as usize].advance;
            if w + cw + g > avail + FIT && (cut > it.glyphs.start || j > 0) {
                break;
            }
            cw += g;
            cut += 1;
        }
        if cut == it.glyphs.start {
            return (j > 0).then_some((j, None));
        }
        if cut == it.glyphs.end {
            return Some((j + 1, None));
        }
        let head = Item {
            glyphs: it.glyphs.start..cut,
            w: cw,
            hang: 0.0,
            ..it.clone()
        };
        let tail = Item {
            glyphs: cut..it.glyphs.end,
            w: it.w - cw,
            ..it.clone()
        };
        // The line ends before item `j`: its head stays on this line and
        // its tail starts the next one.
        return Some((j, Some((head, tail))));
    }
    None
}

struct LineBuilder<'a> {
    cx: &'a Cx<'a>,
    p: &'a Para,
    b: u32,
    x0: f32,
    lines: Lines,
    /// The top of the next line, from the content box's top.
    y: f32,
    /// Inline boxes still open from earlier lines.
    open: Vec<u32>,
    first: bool,
    /// The bottom margin of a block in the lines, not yet added to `y`:
    /// it collapses with the next block's top margin, or with the
    /// paragraph's bottom one if nothing with height comes after.
    trail: Option<Collapse>,
    /// The top margin of a block that comes before anything with height,
    /// which joins the paragraph's own when it may.
    lead: Option<Collapse>,
    /// Whether the paragraph's top margin joins its first block's.
    top_collapses: bool,
    root: BoxMetrics,
    /// Whether the shaper knows the metrics of the fonts the glyphs use,
    /// so lines may grow to fit them.
    face_metrics: bool,
    /// Each line's (font, inline box) pairs, kept to save allocations.
    used: Vec<(u16, u32)>,
    scratch: Scratch,
}

/// Lists each line fills anew, kept from line to line so they are not
/// allocated again.
#[derive(Default)]
struct Scratch {
    /// The inline box that holds each item, or `NONE`.
    parent_of: Vec<u32>,
    /// The inline boxes on the line.
    on_line: Vec<u32>,
    /// Each inline box's baseline from the root's (down is +), and how far
    /// it reaches above and below it.
    shift: Vec<(u32, f32, f32, f32)>,
    /// Each inline box's font metrics.
    known: Vec<(u32, BoxMetrics)>,
    /// Where each item starts.
    xs: Vec<f32>,
}

impl LineBuilder<'_> {
    /// A block inside an inline: placed on its own line.
    fn block(&mut self, v: &mut View, c: u32) {
        let out = v.get(self.b).clone();
        let co = v.get(c).clone();
        // Its margins collapse with those of a block just before it, and
        // with the paragraph's when nothing with height is in between, as
        // they would between blocks in a block.
        let before = self.y == 0.0 && self.lines.lines.iter().all(|l| l.h == 0.0);
        let mt = match self.trail.take() {
            Some(t) => t.join(co.mt),
            None => co.mt,
        };
        let gap = if before && self.top_collapses {
            self.lead = Some(self.lead.unwrap_or_default().join(mt));
            0.0
        } else {
            mt.value()
        };
        let o = v.set(c);
        o.x = out.content_x() + co.margin[3];
        o.y = out.content_y() + self.y + gap;
        o.lp = self.b;
        if co.through {
            self.trail = Some(mt.join(co.mb));
        } else {
            self.y += gap + co.h;
            self.trail = Some(co.mb);
        }
        self.first = false;
    }

    /// Places one line's items.
    #[allow(clippy::too_many_arguments)]
    fn line(
        &mut self,
        v: &mut View,
        items: &[Item],
        left: f32,
        avail: f32,
        last: bool,
        _floats: &mut Option<(&mut Floats, f32, f32)>,
        indent: f32,
    ) {
        let cx = self.cx;
        let s = cx.style(self.b);
        let out = v.get(self.b).clone();
        let y0 = out.content_y();
        // Which inline box holds each item, and the boxes on this line.
        let mut stack = std::mem::take(&mut self.open);
        let Scratch {
            mut parent_of,
            mut on_line,
            mut shift,
            mut known,
            mut xs,
        } = std::mem::take(&mut self.scratch);
        parent_of.clear();
        on_line.clear();
        on_line.extend_from_slice(&stack);
        shift.clear();
        known.clear();
        let mut content = false;
        for it in items {
            match it.seg {
                Seg::Open(c) => {
                    parent_of.push(stack.last().copied().unwrap_or(NONE));
                    stack.push(c);
                    on_line.push(c);
                    let o = v.get(c);
                    if o.margin[3]
                        + o.border[3]
                        + o.padding[3]
                        + o.margin[1]
                        + o.border[1]
                        + o.padding[1]
                        != 0.0
                    {
                        content = true;
                    }
                }
                Seg::Close(c) => {
                    if let Some(at) = stack.iter().rposition(|&x| x == c) {
                        stack.remove(at);
                    }
                    parent_of.push(stack.last().copied().unwrap_or(NONE));
                }
                Seg::Piece(_) => {
                    parent_of.push(stack.last().copied().unwrap_or(NONE));
                    if it.w - it.hang > 0.0
                        || !s.space.collapse
                        || !it.glyphs.is_empty() && it.hang == 0.0
                    {
                        content = true;
                    }
                }
                Seg::Atomic(_) | Seg::Break(_) => {
                    parent_of.push(stack.last().copied().unwrap_or(NONE));
                    content = true;
                }
                _ => parent_of.push(stack.last().copied().unwrap_or(NONE)),
            }
        }
        // Spaces-only text in a collapsing style makes no line.
        let has_text = items
            .iter()
            .any(|it| matches!(it.seg, Seg::Piece(_)) && it.w - it.hang > 0.0);
        content |= has_text;
        let first_line = self.first;
        if !content {
            // Nothing to show: absolute boxes still note where they are.
            for it in items {
                if let Seg::Abs(c) = it.seg {
                    let o = v.set(c);
                    o.static_pos = [out.content_x() + left, y0 + self.y];
                    o.lp = self.b;
                }
            }
            self.open = stack;
            return;
        }
        self.first = false;
        let find = |shift: &Vec<(u32, f32, f32, f32)>, c: u32| -> f32 {
            shift.iter().find(|e| e.0 == c).map_or(0.0, |e| e.1)
        };
        let metrics = |c: u32| {
            if c == NONE {
                self.root
            } else {
                metrics_of(cx, cx.style(c))
            }
        };
        let parent_box = |c: u32| -> u32 {
            let mut p = cx.boxes.get(c).parent;
            while p != NONE && p != self.b && cx.kind(p) != Kind::Inline {
                p = cx.boxes.get(p).parent;
            }
            if p == self.b { NONE } else { p }
        };
        let mut top_aligned: Vec<(usize, f32, f32, bool)> = Vec::new();
        let (mut top, mut bottom) = (
            -(self.root.a + self.root.lead_above),
            self.root.d + self.root.lead_below,
        );
        // A box's children and text need not work its metrics out again.
        let known_or = |known: &[(u32, BoxMetrics)], c: u32| match known.iter().find(|k| k.0 == c) {
            Some(k) => k.1,
            None => metrics(c),
        };
        for &c in &on_line {
            let up = parent_box(c);
            let m = metrics(c);
            let pm = known_or(&known, up);
            known.push((c, m));
            let above = m.a + m.lead_above;
            let below = m.d + m.lead_below;
            let rel = valign(cx.style(c).vertical_align, &m, &pm, above, below);
            let base = find(&shift, up);
            match rel {
                None => {
                    top_aligned.push((
                        shift.len(),
                        above,
                        below,
                        cx.style(c).vertical_align == VAlign::Top,
                    ));
                    shift.push((c, 0.0, above, below));
                }
                Some(r) => {
                    let sh = base + r;
                    top = top.min(sh - above);
                    bottom = bottom.max(sh + below);
                    shift.push((c, sh, above, below));
                }
            }
        }
        // A box whose `line-height` is `normal` grows to fit every real
        // font its letters use, as browsers do: a fallback font for Arabic
        // or Bengali is often taller than the box's own font.
        let glyphs = &self.p.shaped.glyphs;
        let mut used = std::mem::take(&mut self.used);
        used.clear();
        let scan = if self.face_metrics { items } else { &[] };
        for (j, it) in scan.iter().enumerate() {
            if !matches!(it.seg, Seg::Piece(_)) {
                continue;
            }
            for g in &glyphs[it.glyphs.start as usize..it.glyphs.end as usize] {
                let key = (g.font, parent_of[j]);
                if used.last() != Some(&key) && !used.contains(&key) {
                    used.push(key);
                }
            }
        }
        for &(font, c) in &used {
            let st = if c == NONE { s } else { cx.style(c) };
            let at = shift.iter().position(|e| e.0 == c);
            if !matches!(st.line_height, LineHeight::Normal)
                || at.is_some_and(|at| top_aligned.iter().any(|t| t.0 == at))
            {
                continue;
            }
            let face = self.p.shaped.fonts[font as usize];
            let Some(fm) = cx.shaper.face_metrics(face, st.font.size) else {
                continue;
            };
            let sh = at.map_or(0.0, |at| shift[at].1);
            let (gap_above, gap_below) = split_leading(fm.line_gap);
            top = top.min(sh - fm.ascent - gap_above);
            bottom = bottom.max(sh + fm.descent + gap_below);
        }
        self.used = used;
        // Atomic boxes.
        let mut atomics: Vec<(usize, u32, f32, f32, f32)> = Vec::new(); // item, box, shift, above, below
        for (j, it) in items.iter().enumerate() {
            let Seg::Atomic(c) = it.seg else { continue };
            let co = v.get(c);
            let d = cx.boxes.get(c);
            let use_last = d.kind == Kind::Block;
            let bl = if use_last {
                co.last_baseline
            } else {
                co.baseline
            };
            let above = if bl.is_nan() || (use_last && d.style.clips) {
                co.outer_h()
            } else {
                co.margin[0] + bl
            };
            let below = co.outer_h() - above;
            let pb = parent_of[j];
            let pm = metrics(pb);
            let m = BoxMetrics {
                a: above,
                d: below,
                lead_above: 0.0,
                lead_below: 0.0,
                line_height: co.outer_h(),
                ..pm
            };
            let base = find(&shift, pb);
            match valign(d.style.vertical_align, &m, &pm, above, below) {
                None => {
                    top_aligned.push((
                        usize::MAX - atomics.len(),
                        above,
                        below,
                        d.style.vertical_align == VAlign::Top,
                    ));
                    atomics.push((j, c, 0.0, above, below));
                }
                Some(r) => {
                    let sh = base + r;
                    top = top.min(sh - above);
                    bottom = bottom.max(sh + below);
                    atomics.push((j, c, sh, above, below));
                }
            }
        }
        // Boxes aligned to the line's top or bottom.
        for &(_, above, below, _) in &top_aligned {
            if above + below > bottom - top {
                bottom = top + above + below;
            }
        }
        for &(at, above, below, to_top) in &top_aligned {
            let sh = if to_top { top + above } else { bottom - below };
            if at >= usize::MAX - atomics.len() && at > shift.len() {
                atomics[usize::MAX - at].2 = sh;
            } else {
                shift[at].1 = sh;
            }
        }
        let height = bottom - top;
        let baseline = -top;
        if height > 0.0
            && let Some(t) = self.trail.take()
        {
            self.y += t.value();
        }
        let line_y = y0 + self.y;
        // Horizontal: widths, then alignment.
        let total: f32 = items.iter().map(|it| it.w).sum::<f32>()
            - items
                .iter()
                .rev()
                .find(|it| {
                    !matches!(
                        it.seg,
                        Seg::Close(_) | Seg::Abs(_) | Seg::Float(_) | Seg::Break(_)
                    )
                })
                .map_or(0.0, |it| it.hang)
            + if first_line { indent } else { 0.0 };
        let free = avail - total;
        let align = {
            use kw::text_align as t;
            let ta = s.text_align;
            let justify = ta == t::JUSTIFY && !last || ta == t::JUSTIFY_ALL;
            match ta {
                t::LEFT => 0,
                t::RIGHT => 2,
                t::CENTER => 1,
                t::END => {
                    if s.rtl {
                        0
                    } else {
                        2
                    }
                }
                _ if justify => 3,
                _ if ta == t::JUSTIFY => {
                    if s.rtl {
                        2
                    } else {
                        0
                    }
                }
                _ => {
                    if s.rtl {
                        2
                    } else {
                        0
                    }
                }
            }
        };
        let mut x = left + if first_line { indent } else { 0.0 };
        let mut extra = 0.0;
        match align {
            1 => x += (free / 2.0).max(0.0),
            2 => x += free.max(0.0),
            3 if free > 0.0 => {
                let gaps = items[..items.len().saturating_sub(1)]
                    .iter()
                    .filter(|it| matches!(it.seg, Seg::Piece(_)) && it.hang > 0.0)
                    .count();
                if gaps > 0 {
                    extra = free / gaps as f32;
                }
            }
            _ => {}
        }
        // Visual order: right-to-left runs reversed.
        let order = visual_order(items);
        xs.clear();
        xs.resize(items.len(), 0.0);
        let n = items.len();
        for &j in &order {
            xs[j] = x;
            x += items[j].w;
            if extra > 0.0
                && j + 1 < n
                && matches!(items[j].seg, Seg::Piece(_))
                && items[j].hang > 0.0
            {
                x += extra;
            }
        }
        let frag_start = self.lines.frags.len() as u32;
        let bx = self.x0;
        // Inline box fragments: from where they open (or the line start)
        // to where they close (or the line end).
        let base_y = line_y + baseline;
        for &(c, sh, _, _) in &shift {
            let m = known_or(&known, c);
            let o = v.get(c).clone();
            let open_at = items.iter().position(|it| it.seg == Seg::Open(c));
            let close_at = items.iter().position(|it| it.seg == Seg::Close(c));
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            let mut inside = open_at.is_none();
            for (j, it) in items.iter().enumerate() {
                if Some(j) == open_at {
                    inside = true;
                    lo = lo.min(xs[j] + o.margin[3]);
                    hi = hi.max(xs[j] + o.margin[3]);
                    continue;
                }
                if Some(j) == close_at {
                    lo = lo.min(xs[j] + it.w - o.margin[1]);
                    hi = hi.max(xs[j] + it.w - o.margin[1]);
                    break;
                }
                if inside {
                    lo = lo.min(xs[j]);
                    hi = hi.max(xs[j] + it.w - if j + 1 == n { it.hang } else { 0.0 });
                }
            }
            if lo > hi {
                lo = x;
                hi = x;
            }
            // `text-box-trim` on the box itself cuts its content area.
            let cs = self.cx.style(c);
            let (over, under) = match cs.text_trim {
                0 => (m.a, m.d),
                t => {
                    let (over, under) = text_edges(self.cx, cs);
                    let pick = |bit, cut, whole| if t & bit != 0 { cut } else { whole };
                    (pick(1, over, m.a), pick(2, under, m.d))
                }
            };
            let fy = base_y + sh - over - o.padding[0] - o.border[0];
            let fh = over + under + o.padding[0] + o.padding[2] + o.border[0] + o.border[2];
            self.lines.frags.push(Frag {
                kind: FragKind::Inline {
                    b: c,
                    first: open_at.is_some(),
                    last: close_at.is_some(),
                },
                x: bx + lo,
                y: fy,
                w: hi - lo,
                h: fh,
                baseline: base_y + sh,
            });
            // A piece with nothing in it, and no padding or border to
            // show, adds nothing to the box's rectangle when the box has
            // other pieces: browsers leave it out (Chrome's culled inline
            // boxes), as before a block inside the box.
            let bare = hi <= lo && o.padding[1] + o.padding[3] + o.border[1] + o.border[3] == 0.0;
            let started = v.get(c).lp == self.b && open_at.is_none();
            if !(bare && started) {
                // An earlier bare piece gives way to this one.
                let afresh = open_at.is_some() || (started && v.get(c).w == 0.0 && hi > lo);
                grow(v, c, self.b, bx + lo, fy, hi - lo, fh, afresh);
            }
        }
        for (j, it) in items.iter().enumerate() {
            match it.seg {
                Seg::Piece(k) => {
                    let piece = &self.p.shaped.pieces[k as usize];
                    let tb = self.p.run_box[piece.run as usize];
                    let sh = find(&shift, parent_of[j]);
                    let m = known_or(&known, parent_of[j]);
                    let fy = base_y + sh - m.a;
                    self.lines.frags.push(Frag {
                        kind: FragKind::Text {
                            b: tb,
                            glyphs: it.glyphs.clone(),
                        },
                        x: bx + xs[j],
                        y: fy,
                        w: it.w,
                        h: m.a + m.d,
                        baseline: base_y + sh,
                    });
                    // A text box seen first in this paragraph starts its
                    // rectangle afresh (grow marks the boxes it has seen).
                    let first = v.get(tb).lp != self.b;
                    grow(
                        v,
                        tb,
                        self.b,
                        bx + xs[j],
                        fy,
                        it.w - if j + 1 == n { it.hang } else { 0.0 },
                        m.a + m.d,
                        first && !self.text_seen(tb),
                    );
                }
                // A line break is as tall as its font, where text would
                // sit, as browsers report it.
                Seg::Break(c) => {
                    let m = known_or(&known, parent_of[j]);
                    let y = base_y + find(&shift, parent_of[j]) - m.a;
                    grow(v, c, self.b, bx + xs[j], y, 0.0, m.a + m.d, true);
                }
                Seg::Abs(c) => {
                    // A box that would be a block in the flow sits where a
                    // block would: below the line, when the line holds
                    // something before it.
                    let cs = cx.style(c);
                    let block = !cs.inline && cs.display != Display::Inline && !cs.css.was_inline();
                    let after = items[..j].iter().any(|it| match it.seg {
                        Seg::Piece(_) => it.w > 0.0,
                        Seg::Atomic(_) | Seg::Break(_) => true,
                        _ => false,
                    });
                    let o = v.set(c);
                    o.static_pos = match block && after {
                        true => [out.content_x(), line_y + height],
                        false => [bx + xs[j], line_y],
                    };
                    o.lp = self.b;
                }
                _ => {}
            }
        }
        for &(j, c, sh, above, _) in &atomics {
            let co = v.get(c).clone();
            let o = v.set(c);
            o.x = bx + xs[j] + co.margin[3];
            o.y = base_y + sh - above + co.margin[0];
            o.lp = self.b;
        }
        self.lines.lines.push(Line {
            y: line_y,
            h: height,
            baseline,
            frags: frag_start..self.lines.frags.len() as u32,
        });
        self.y += height;
        self.scratch = Scratch {
            parent_of,
            on_line,
            shift,
            known,
            xs,
        };
        self.open = stack;
    }

    /// Whether a text box already has a fragment on an earlier line.
    fn text_seen(&self, tb: u32) -> bool {
        let last = self.lines.lines.last().map_or(0, |l| l.frags.end) as usize;
        self.lines.frags[..last]
            .iter()
            .any(|f| matches!(f.kind, FragKind::Text { b, .. } if b == tb))
    }
}

/// Grows the rectangle of a text or inline box to take in one more
/// fragment; `first` starts it afresh.
#[allow(clippy::too_many_arguments)]
fn grow(v: &mut View, c: u32, owner: u32, x: f32, y: f32, w: f32, h: f32, first: bool) {
    let o: &mut Out = v.set(c);
    if first || o.lp != owner {
        o.x = x;
        o.y = y;
        o.w = w;
        o.h = h;
        o.lp = owner;
        return;
    }
    let (x1, y1) = ((o.x + o.w).max(x + w), (o.y + o.h).max(y + h));
    o.x = o.x.min(x);
    o.y = o.y.min(y);
    o.w = x1 - o.x;
    o.h = y1 - o.y;
}

/// How far `vertical-align` moves a box's baseline down from its
/// parent's; `None` for `top` and `bottom`, which depend on the line.
fn valign(va: VAlign, m: &BoxMetrics, parent: &BoxMetrics, above: f32, below: f32) -> Option<f32> {
    Some(match va {
        VAlign::Baseline => 0.0,
        VAlign::Sub => parent.font_size / 5.0 + 1.0,
        VAlign::Super => -(parent.font_size / 3.0 + 1.0),
        VAlign::TextTop => -parent.a + above,
        VAlign::TextBottom => parent.d - below,
        VAlign::Middle => -parent.x_height / 2.0 - (below - above) / 2.0,
        VAlign::Shift(lp) => -lp.of(m.line_height),
        VAlign::Top | VAlign::Bottom => return None,
    })
}

/// The order items are drawn in, left to right: runs of right-to-left
/// text reversed (rule L2 of the bidi algorithm).
fn visual_order(items: &[Item]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    let max = items.iter().map(|it| it.level).max().unwrap_or(0);
    if max == 0 {
        return order;
    }
    let min_odd = items
        .iter()
        .map(|it| it.level)
        .filter(|l| l % 2 == 1)
        .min()
        .unwrap_or(1);
    for level in (min_odd..=max).rev() {
        let mut i = 0;
        while i < order.len() {
            if items[order[i]].level >= level {
                let start = i;
                while i < order.len() && items[order[i]].level >= level {
                    i += 1;
                }
                order[start..i].reverse();
            } else {
                i += 1;
            }
        }
    }
    order
}

/// Places a list item's marker beside its first line.
pub fn marker(cx: &Cx, v: &mut View, b: u32) {
    let d = cx.boxes.get(b);
    let first = d.first;
    if first == NONE || cx.kind(first) != Kind::Marker {
        return;
    }
    let text = cx.boxes.text_of(first).to_owned();
    let s = cx.style(first);
    let run = Run {
        range: 0..text.len(),
        font: s.font.clone(),
        letter_spacing: 0.0,
        word_spacing: 0.0,
        break_all: false,
        keep_all: false,
    };
    let shaped = cx.shaper.shape(&text, std::slice::from_ref(&run), s.rtl);
    let w: f32 = shaped.pieces.iter().map(|p| p.width).sum();
    let m = metrics_of(cx, s);
    let out = v.get(b);
    let baseline = if out.baseline.is_nan() {
        out.content_y() + m.lead_above + m.a
    } else {
        out.baseline
    };
    let x = if s.rtl {
        out.w - out.content_x() + 8.0
    } else {
        out.content_x() - w
    };
    let glyphs = 0..shaped.glyphs.len() as u32;
    let lines = Lines {
        lines: vec![Line {
            y: baseline - m.a,
            h: m.a + m.d,
            baseline: m.a,
            frags: 0..1,
        }],
        frags: vec![Frag {
            kind: FragKind::Text { b: first, glyphs },
            x: 0.0,
            y: 0.0,
            w,
            h: m.a + m.d,
            baseline: m.a,
        }],
    };
    let para = Para {
        text,
        shaped,
        segs: Vec::new(),
        run_box: vec![first],
    };
    let o = v.set(first);
    o.x = x;
    o.y = baseline - m.a;
    o.w = w;
    o.h = m.a + m.d;
    o.lp = b;
    o.extra = Some(Arc::new(Extra::Lines(para, Some(lines))));
}
