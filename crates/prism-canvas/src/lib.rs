// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The picture behind a page's `<canvas>`.
//!
//! Scripts draw by calling a method for each line and box. The library that
//! has those methods (`prism-js/src/lib/page/canvas.js`) only notes the
//! calls, as numbers, and hands them over many at a time; [`Canvas::run`]
//! draws them. What a call needs from outside, like a picture or the shape
//! of a line of text, it asks a [`Sources`] for.

mod path;

use path::Shape;
use std::sync::Arc;
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient,
    Mask, Paint, Path, PathBuilder, Pattern, PixmapPaint, Point, RadialGradient, Shader,
    SpreadMode, Stroke, StrokeDash, SweepGradient,
};
pub use tiny_skia::{PathBuilder as Outliner, Pixmap, Rect, Transform};

/// The most pixels a canvas may have, and its longest side.
pub const MOST: u64 = 1 << 26;
const LONGEST: u32 = 16_384;

/// A line of text, as outlines.
pub struct Line {
    /// Its letters from (0, 0) on, which is where its baseline starts.
    pub path: Option<Path>,
    pub width: f32,
    /// How far the font goes above and below the baseline.
    pub ascent: f32,
    pub descent: f32,
}

/// What drawing needs from outside the canvas.
pub trait Sources {
    /// A picture: of `kind` 0 the one at the address `name`, else the
    /// canvas with the number `id`.
    fn picture(&mut self, kind: u32, id: u32, name: &str) -> Option<Arc<Pixmap>>;
    /// A line of `text` in `font`, written as CSS writes it.
    fn line(&mut self, font: &str, text: &str, rtl: bool) -> Option<Line>;
}

/// The calls, as the library numbers them.
mod op {
    pub const SAVE: u32 = 0;
    pub const RESTORE: u32 = 1;
    pub const RESET: u32 = 2;
    pub const TRANSFORM: u32 = 3;
    pub const BEGIN: u32 = 4;
    pub const MOVE: u32 = 5;
    pub const LINE: u32 = 6;
    pub const QUAD: u32 = 7;
    pub const CUBIC: u32 = 8;
    pub const CLOSE: u32 = 9;
    pub const ELLIPSE: u32 = 10;
    pub const ARC_TO: u32 = 11;
    pub const RECT: u32 = 12;
    pub const ROUND_RECT: u32 = 13;
    pub const SVG: u32 = 14;
    /// Between these two a `Path2D` stands in for the path.
    pub const PUT_AWAY: u32 = 15;
    pub const TAKE_BACK: u32 = 16;
    pub const FILL: u32 = 20;
    pub const STROKE: u32 = 21;
    pub const CLIP: u32 = 22;
    pub const FILL_RECT: u32 = 23;
    pub const STROKE_RECT: u32 = 24;
    pub const CLEAR_RECT: u32 = 25;
    pub const COLOR: u32 = 30;
    pub const GRADIENT: u32 = 31;
    pub const PATTERN: u32 = 32;
    pub const PEN: u32 = 35;
    pub const DASH: u32 = 36;
    pub const ALPHA: u32 = 40;
    pub const BLEND: u32 = 41;
    pub const SHADOW: u32 = 42;
    pub const SMOOTH: u32 = 43;
    pub const BLUR: u32 = 44;
    pub const PICTURE: u32 = 50;
    pub const TEXT: u32 = 51;
}

/// The ways of `globalCompositeOperation`, in the library's order.
const BLENDS: [BlendMode; 26] = [
    BlendMode::SourceOver,
    BlendMode::SourceIn,
    BlendMode::SourceOut,
    BlendMode::SourceAtop,
    BlendMode::DestinationOver,
    BlendMode::DestinationIn,
    BlendMode::DestinationOut,
    BlendMode::DestinationAtop,
    BlendMode::Plus,
    BlendMode::Source,
    BlendMode::Xor,
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::HardLight,
    BlendMode::SoftLight,
    BlendMode::Difference,
    BlendMode::Exclusion,
    BlendMode::Hue,
    BlendMode::Saturation,
    BlendMode::Color,
    BlendMode::Luminosity,
];

/// What lines and areas are filled with.
#[derive(Clone)]
enum Ink {
    Plain(Color),
    /// A gradient, in the canvas's own measure.
    Shader(Shader<'static>),
    Picture {
        picture: Arc<Pixmap>,
        /// Whether it repeats to the side, and down.
        repeat: [bool; 2],
        at: Transform,
    },
    /// A gradient with no colors, or a pattern with no picture.
    Nothing,
}

#[derive(Clone, Copy)]
struct Shadow {
    color: Color,
    blur: f32,
    by: [f32; 2],
}

#[derive(Clone)]
struct State {
    to: Transform,
    clip: Option<Arc<Mask>>,
    fill: Ink,
    stroke: Ink,
    pen: Stroke,
    alpha: f32,
    blend: BlendMode,
    shadow: Option<Shadow>,
    smooth: bool,
    blur: f32,
}

impl Default for State {
    fn default() -> State {
        State {
            to: Transform::identity(),
            clip: None,
            fill: Ink::Plain(Color::BLACK),
            stroke: Ink::Plain(Color::BLACK),
            pen: Stroke {
                miter_limit: 10.0,
                ..Stroke::default()
            },
            alpha: 1.0,
            blend: BlendMode::SourceOver,
            shadow: None,
            smooth: true,
            blur: 0.0,
        }
    }
}

/// One canvas: its pixels, and how the next call draws.
pub struct Canvas {
    pixels: Pixmap,
    state: State,
    stack: Vec<State>,
    shape: Shape,
    away: Vec<Shape>,
    /// Counts the changes, so a picture of it is made anew only then.
    pub version: u64,
}

/// Reads the numbers of the calls one after the other.
struct Numbers<'a>(std::slice::Iter<'a, f64>);

impl Numbers<'_> {
    fn next(&mut self) -> Option<f32> {
        self.0.next().map(|&n| n as f32)
    }
    fn whole(&mut self) -> Option<u32> {
        self.0.next().map(|&n| n as u32)
    }
    fn some<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut out = [0.0; N];
        for n in &mut out {
            *n = self.next()?;
        }
        Some(out)
    }
    fn color(&mut self) -> Option<Color> {
        let [r, g, b, a] = self.whole()?.to_be_bytes();
        Some(Color::from_rgba8(r, g, b, a))
    }
    fn transform(&mut self) -> Option<Transform> {
        let [a, b, c, d, e, f] = self.some()?;
        Some(Transform::from_row(a, b, c, d, e, f))
    }
}

fn finite(all: &[f32]) -> bool {
    all.iter().all(|n| n.is_finite())
}

impl Canvas {
    /// A clear canvas of this size. One that cannot be made is a pixel wide
    /// and high.
    pub fn new(width: u32, height: u32) -> Canvas {
        Canvas {
            pixels: pixmap(width, height),
            state: State::default(),
            stack: Vec::new(),
            shape: Shape::default(),
            away: Vec::new(),
            version: 1,
        }
    }

    pub fn size(&self) -> [u32; 2] {
        [self.pixels.width(), self.pixels.height()]
    }

    pub fn pixels(&self) -> &Pixmap {
        &self.pixels
    }

    /// Its pixels as pictures keep them: red, green, blue and alpha, the
    /// colors not multiplied by it.
    pub fn plain(&self) -> Vec<u8> {
        plain(self.pixels.data())
    }

    /// The pixels of a part of it, clear where that is outside.
    pub fn read(&self, x: i32, y: i32, w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0; w as usize * h as usize * 4];
        self.shared(x, y, w, h, |mine, theirs, n| {
            let from = &self.pixels.data()[mine..mine + n];
            out[theirs..theirs + n].copy_from_slice(from);
        });
        plain(&out)
    }

    /// Puts pixels in place, whatever was there. `part` is what of them to
    /// put: x, y, width and height.
    pub fn write(&mut self, bytes: &[u8], w: u32, h: u32, x: i32, y: i32, part: [i32; 4]) {
        if bytes.len() < w as usize * h as usize * 4 {
            return;
        }
        let [px, py, pw, ph] = part;
        let (left, top) = (px.max(0), py.max(0));
        let right = px.saturating_add(pw).min(w as i32);
        let bottom = py.saturating_add(ph).min(h as i32);
        let [cw, ch] = self.size().map(|n| n as i32);
        for row in top..bottom {
            let to = y.saturating_add(row);
            if !(0..ch).contains(&to) {
                continue;
            }
            for col in left..right {
                let at = x.saturating_add(col);
                if !(0..cw).contains(&at) {
                    continue;
                }
                let from = (row as usize * w as usize + col as usize) * 4;
                let to = (to as usize * cw as usize + at as usize) * 4;
                let [r, g, b, a] = [0, 1, 2, 3].map(|i| bytes[from + i]);
                let mul = |c: u8| match a {
                    255 => c,
                    a => ((u32::from(c) * u32::from(a) + 127) / 255) as u8,
                };
                let px = [mul(r), mul(g), mul(b), a];
                self.pixels.data_mut()[to..to + 4].copy_from_slice(&px);
            }
        }
        self.version += 1;
    }

    /// Puts whole pixels in its place, their colors multiplied by the alpha.
    pub fn set(&mut self, w: u32, h: u32, bytes: &[u8]) {
        let mut pixels = pixmap(w, h);
        if pixels.data().len() == bytes.len() {
            pixels.data_mut().copy_from_slice(bytes);
        }
        self.pixels = pixels;
        self.version += 1;
    }

    /// Calls `f` for each row the canvas shares with a box: where it is in
    /// the canvas's bytes and in the box's, and how many bytes.
    fn shared(&self, x: i32, y: i32, w: u32, h: u32, mut f: impl FnMut(usize, usize, usize)) {
        let [cw, ch] = self.size().map(i64::from);
        let (x, y) = (i64::from(x), i64::from(y));
        let (from, to) = (x.max(0), (x + i64::from(w)).min(cw));
        if from >= to {
            return;
        }
        for row in y.max(0)..(y + i64::from(h)).min(ch) {
            let mine = (row * cw + from) * 4;
            let theirs = ((row - y) * i64::from(w) + (from - x)) * 4;
            f(mine as usize, theirs as usize, ((to - from) * 4) as usize);
        }
    }

    /// Whether a point is in the path, or on its line if `stroke`.
    pub fn hit(&self, x: f32, y: f32, even_odd: bool, stroke: bool) -> bool {
        let Some(path) = self.shape.path() else {
            return false;
        };
        let path = match stroke {
            false => Some(path),
            true => self.state.to.invert().and_then(|back| {
                let path = path.transform(back)?;
                path.stroke(&self.state.pen, 1.0)?.transform(self.state.to)
            }),
        };
        path.is_some_and(|p| path::holds(&p, x, y, even_odd && !stroke))
    }

    /// Makes the calls in `ops`, whose texts are in `texts`.
    /// `own` is its number, for when it is drawn on itself.
    pub fn run(&mut self, own: u32, ops: &[f64], texts: &[String], from: &mut dyn Sources) {
        let mut ops = Numbers(ops.iter());
        self.version += 1;
        // Numbers that run out end it.
        while let Some(op) = ops.whole() {
            if self.call(own, op, &mut ops, texts, from).is_none() {
                return;
            }
        }
    }

    fn call(
        &mut self,
        own: u32,
        op: u32,
        n: &mut Numbers,
        texts: &[String],
        from: &mut dyn Sources,
    ) -> Option<()> {
        let text = |i: u32| texts.get(i as usize).map_or("", String::as_str);
        let to = self.state.to;
        match op {
            op::SAVE => {
                if self.stack.len() < 10_000 {
                    self.stack.push(self.state.clone());
                }
            }
            op::RESTORE => {
                if let Some(state) = self.stack.pop() {
                    self.state = state;
                }
            }
            op::RESET => {
                let [w, h] = [n.whole()?, n.whole()?];
                let version = self.version;
                if self.size() == [w, h] {
                    let mut pixels = std::mem::replace(&mut self.pixels, pixmap(1, 1));
                    pixels.data_mut().fill(0);
                    *self = Canvas {
                        pixels,
                        ..Canvas::new(1, 1)
                    };
                } else {
                    *self = Canvas::new(w, h);
                }
                self.version = version;
            }
            op::TRANSFORM => self.state.to = n.transform()?,
            op::BEGIN => self.shape = Shape::default(),
            op::MOVE => {
                let [x, y] = n.some()?;
                self.shape.move_to(to, x, y);
            }
            op::LINE => {
                let [x, y] = n.some()?;
                self.shape.line_to(to, x, y);
            }
            op::QUAD => self.shape.quad_to(to, n.some()?),
            op::CUBIC => self.shape.cubic_to(to, n.some()?),
            op::CLOSE => self.shape.close(),
            op::ELLIPSE => {
                let (at, turn, back) = (n.some()?, n.some()?, n.next()? != 0.0);
                self.shape.ellipse(to, at, turn, back);
            }
            op::ARC_TO => self.shape.arc_to(to, n.some()?),
            op::RECT => self.shape.rect(to, n.some()?),
            op::ROUND_RECT => self.shape.round_rect(to, n.some()?, n.some()?),
            op::SVG => {
                let i = n.whole()?;
                let more = n.transform()?;
                self.shape.svg(to.pre_concat(more), text(i));
            }
            op::PUT_AWAY => self.away.push(std::mem::take(&mut self.shape)),
            op::TAKE_BACK => self.shape = self.away.pop().unwrap_or_default(),
            op::FILL => {
                let rule = rule(n.next()?);
                if let Some(path) = self.shape.path() {
                    self.fill(&path, rule, false);
                }
            }
            op::STROKE => {
                if let Some(path) = self.shape.path() {
                    self.stroke(path);
                }
            }
            op::CLIP => {
                let rule = rule(n.next()?);
                self.clip(rule);
            }
            op::FILL_RECT => {
                let all: [f32; 4] = n.some()?;
                self.fill_rect(all);
            }
            op::STROKE_RECT => {
                let mut shape = Shape::default();
                shape.rect(to, n.some()?);
                if let Some(path) = shape.path() {
                    self.stroke(path);
                }
            }
            op::CLEAR_RECT => {
                let all: [f32; 4] = n.some()?;
                self.clear_rect(all);
            }
            op::COLOR => {
                let line = n.next()? != 0.0;
                *self.ink(line) = Ink::Plain(n.color()?);
            }
            op::GRADIENT => {
                let line = n.next()? != 0.0;
                *self.ink(line) = gradient(n)?;
            }
            op::PATTERN => {
                let line = n.next()? != 0.0;
                let [kind, id, name, repeat] = [n.whole()?, n.whole()?, n.whole()?, n.whole()?];
                let at = n.transform()?;
                let picture = match (kind, id) == (1, own) {
                    true => Some(Arc::new(self.pixels.clone())),
                    false => from.picture(kind, id, text(name)),
                };
                *self.ink(line) = picture.map_or(Ink::Nothing, |picture| Ink::Picture {
                    picture,
                    repeat: [repeat & 1 != 0, repeat & 2 != 0],
                    at,
                });
            }
            op::PEN => {
                let [width, cap, join, miter] = n.some()?;
                let pen = &mut self.state.pen;
                (pen.width, pen.miter_limit) = (width, miter);
                pen.line_cap = [LineCap::Butt, LineCap::Round, LineCap::Square][cap as usize % 3];
                pen.line_join =
                    [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel][join as usize % 3];
            }
            op::DASH => {
                let (offset, count) = (n.next()?, n.whole()?);
                let mut list = Vec::new();
                for _ in 0..count {
                    list.push(n.next()?);
                }
                self.state.pen.dash = StrokeDash::new(list, offset);
            }
            op::ALPHA => self.state.alpha = n.next()?.clamp(0.0, 1.0),
            op::BLEND => {
                let i = n.whole()? as usize;
                self.state.blend = BLENDS.get(i).copied().unwrap_or(BlendMode::SourceOver);
            }
            op::SHADOW => {
                let color = n.color()?;
                let [blur, x, y] = n.some()?;
                let seen = color.alpha() > 0.0 && (blur > 0.0 || x != 0.0 || y != 0.0);
                self.state.shadow = seen.then_some(Shadow {
                    color,
                    blur,
                    by: [x, y],
                });
            }
            op::SMOOTH => self.state.smooth = n.next()? != 0.0,
            op::BLUR => self.state.blur = n.next()?,
            op::PICTURE => {
                let [kind, id, name] = [n.whole()?, n.whole()?, n.whole()?];
                let (part, place): ([f32; 4], [f32; 4]) = (n.some()?, n.some()?);
                let picture = match (kind, id) == (1, own) {
                    true => Some(Arc::new(self.pixels.clone())),
                    false => from.picture(kind, id, text(name)),
                };
                if let Some(picture) = picture {
                    self.picture(&picture, part, place);
                }
            }
            op::TEXT => {
                let [words, font] = [n.whole()?, n.whole()?];
                let [x, y, most, stroke, align, base, rtl] = n.some()?;
                if let Some(line) = from.line(text(font), text(words), rtl != 0.0) {
                    self.text(&line, [x, y], most, stroke != 0.0, [align, base]);
                }
            }
            // Of another version: what follows cannot be read.
            _ => return None,
        }
        Some(())
    }

    fn ink(&mut self, line: bool) -> &mut Ink {
        match line {
            true => &mut self.state.stroke,
            false => &mut self.state.fill,
        }
    }

    /// Fills a path that is in the canvas's own measure.
    fn fill(&mut self, path: &Path, rule: FillRule, line: bool) {
        let state = self.state.clone();
        let ink = if line { &state.stroke } else { &state.fill };
        let edge = self.edge(ink);
        self.layered(path.bounds(), |pixels, clip, blend| {
            let clip = edge.as_ref().or(clip);
            let Some(paint) = paint(ink, &state, blend) else {
                return;
            };
            pixels.fill_path(path, &paint, rule, Transform::identity(), clip);
        });
    }

    fn stroke(&mut self, path: Path) {
        let state = self.state.clone();
        let bounds = path.bounds();
        // The pen has the size and shape the transform gives it; the path
        // was already moved when it was made.
        let Some(own) = state.to.invert().and_then(|back| path.transform(back)) else {
            return;
        };
        let wide = state.pen.width * state.pen.miter_limit.max(1.5) * scale(state.to);
        let around = Rect::from_ltrb(
            bounds.left() - wide,
            bounds.top() - wide,
            bounds.right() + wide,
            bounds.bottom() + wide,
        );
        // The ink is moved with the path when it is drawn.
        let still = State {
            to: Transform::identity(),
            ..state.clone()
        };
        let edge = self.edge(&state.stroke);
        self.layered(around.unwrap_or(bounds), |pixels, clip, blend| {
            let clip = edge.as_ref().or(clip);
            if let Some(paint) = paint(&state.stroke, &still, blend) {
                pixels.stroke_path(&own, &paint, &state.pen, state.to, clip);
            }
        });
    }

    /// Where a pattern that does not repeat both ways ends, together with
    /// the clip.
    fn edge(&self, ink: &Ink) -> Option<Mask> {
        let Ink::Picture {
            picture,
            repeat,
            at,
        } = ink
        else {
            return None;
        };
        if *repeat == [true; 2] {
            return None;
        }
        const FAR: f32 = 1e5;
        let [w, h] = [picture.width() as f32, picture.height() as f32];
        let mut shape = Shape::default();
        let (x, w) = if repeat[0] {
            (-FAR, 2.0 * FAR)
        } else {
            (0.0, w)
        };
        let (y, h) = if repeat[1] {
            (-FAR, 2.0 * FAR)
        } else {
            (0.0, h)
        };
        shape.rect(self.state.to.pre_concat(*at), [x, y, w, h]);
        let [cw, ch] = self.size();
        let mut mask = match &self.state.clip {
            Some(clip) => (**clip).clone(),
            None => {
                let mut mask = Mask::new(cw, ch)?;
                mask.data_mut().fill(255);
                mask
            }
        };
        match shape.path() {
            Some(p) => mask.intersect_path(&p, FillRule::Winding, true, Transform::identity()),
            None => mask.clear(),
        }
        Some(mask)
    }

    fn fill_rect(&mut self, all: [f32; 4]) {
        let to = self.state.to;
        let [x, y, w, h] = all;
        if !finite(&all) {
            return;
        }
        // A box on whole pixels needs no smooth edges.
        let straight = to.kx == 0.0 && to.ky == 0.0;
        let state = &self.state;
        let whole = !matches!(&state.fill, Ink::Picture { repeat, .. } if *repeat != [true; 2]);
        let simple =
            whole && state.shadow.is_none() && state.blur == 0.0 && !needs_layer(state.blend);
        let corners = [x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h)];
        let [l, t, r, b] = corners;
        if let Some(rect) = Rect::from_ltrb(l, t, r, b).filter(|_| straight && simple)
            && let Some(rect) = rect.transform(to)
            && let Some(paint) = paint(&state.fill, state, state.blend)
        {
            self.pixels
                .fill_rect(rect, &paint, Transform::identity(), state.clip.as_deref());
            return;
        }
        let mut shape = Shape::default();
        shape.rect(to, all);
        if let Some(path) = shape.path() {
            self.fill(&path, FillRule::Winding, false);
        }
    }

    fn clear_rect(&mut self, all: [f32; 4]) {
        let mut shape = Shape::default();
        shape.rect(self.state.to, all);
        let Some(path) = shape.path() else { return };
        let b = path.bounds();
        let [w, h] = self.size().map(|n| n as f32);
        let straight = self.state.to.kx == 0.0 && self.state.to.ky == 0.0;
        let whole = b.left() <= 0.0 && b.top() <= 0.0 && b.right() >= w && b.bottom() >= h;
        if straight && whole && self.state.clip.is_none() {
            self.pixels.data_mut().fill(0);
            return;
        }
        let paint = Paint {
            blend_mode: BlendMode::Clear,
            ..Paint::default()
        };
        let clip = self.state.clip.as_deref();
        let rule = FillRule::Winding;
        self.pixels
            .fill_path(&path, &paint, rule, Transform::identity(), clip);
    }

    fn clip(&mut self, rule: FillRule) {
        let [w, h] = self.size();
        let path = self.shape.path();
        let mut mask = match &self.state.clip {
            Some(old) => (**old).clone(),
            None => {
                let mut mask = Mask::new(w, h).expect("the canvas has this size");
                mask.data_mut().fill(255);
                mask
            }
        };
        match path {
            Some(path) => mask.intersect_path(&path, rule, true, Transform::identity()),
            // Nothing is in an empty path.
            None => mask.clear(),
        }
        self.state.clip = Some(Arc::new(mask));
    }

    fn picture(&mut self, picture: &Pixmap, part: [f32; 4], place: [f32; 4]) {
        if !finite(&part) || !finite(&place) {
            return;
        }
        let [mut sx, mut sy, mut sw, mut sh] = part;
        let [mut dx, mut dy, mut dw, mut dh] = place;
        for (at, size) in [(&mut sx, &mut sw), (&mut sy, &mut sh)] {
            if *size < 0.0 {
                *at += *size;
                *size = -*size;
            }
        }
        for (at, size) in [(&mut dx, &mut dw), (&mut dy, &mut dh)] {
            if *size < 0.0 {
                *at += *size;
                *size = -*size;
            }
        }
        if sw == 0.0 || sh == 0.0 || dw == 0.0 || dh == 0.0 {
            return;
        }
        let state = self.state.clone();
        // From the picture's pixels to the canvas's.
        let zoom = Transform::from_row(dw / sw, 0.0, 0.0, dh / sh, dx, dy);
        let to = state.to.pre_concat(zoom).pre_translate(-sx, -sy);
        let quality = match state.smooth {
            true if is_plain_move(to) => FilterQuality::Nearest,
            true => FilterQuality::Bilinear,
            false => FilterQuality::Nearest,
        };
        let all = sx <= 0.0
            && sy <= 0.0
            && sx + sw >= picture.width() as f32
            && sy + sh >= picture.height() as f32;
        // Many pixels in one: bring it near its size in halves first.
        let small = scale(to);
        let (halved, to) = match state.smooth && small < 0.5 && small > 0.0 {
            true => {
                let (p, by) = halves(picture, small);
                (Some(p), to.pre_scale(by, by))
            }
            false => (None, to),
        };
        let by = halved
            .as_ref()
            .map_or(1.0, |p| p.width() as f32 / picture.width() as f32);
        let picture = halved.as_ref().unwrap_or(picture);
        if all && state.shadow.is_none() && state.blur == 0.0 && !needs_layer(state.blend) {
            let paint = PixmapPaint {
                opacity: state.alpha,
                blend_mode: state.blend,
                quality,
            };
            let clip = state.clip.as_deref();
            self.pixels
                .draw_pixmap(0, 0, picture.as_ref(), &paint, to, clip);
            return;
        }
        let edges = Rect::from_xywh(sx * by, sy * by, sw * by, sh * by);
        let Some(edges) = edges else { return };
        let mut shape = PathBuilder::new();
        shape.push_rect(edges);
        let path = shape.finish().and_then(|p| p.transform(to));
        let Some(path) = path else { return };
        self.layered(path.bounds(), |pixels, clip, blend| {
            let paint = Paint {
                shader: Pattern::new(picture.as_ref(), SpreadMode::Pad, quality, state.alpha, to),
                blend_mode: blend,
                anti_alias: true,
                ..Paint::default()
            };
            pixels.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                clip,
            );
        });
    }

    fn text(&mut self, line: &Line, at: [f32; 2], most: f32, stroke: bool, how: [f32; 2]) {
        let Some(path) = &line.path else { return };
        if !finite(&at) {
            return;
        }
        let narrow = match line.width > most && most > 0.0 {
            true => most / line.width,
            false => 1.0,
        };
        let width = line.width * narrow;
        let [align, base] = how;
        let x = at[0] - width * align;
        let tall = line.ascent + line.descent;
        let y = at[1]
            + match base as u32 {
                0 => 0.0,
                1 => line.ascent,
                2 => line.ascent * 0.8,
                3 => line.ascent - tall / 2.0,
                4 => -line.descent * 0.3,
                _ => -line.descent,
            };
        let to = self.state.to.pre_translate(x, y).pre_scale(narrow, 1.0);
        let Some(path) = path.clone().transform(to) else {
            return;
        };
        match stroke {
            true => self.stroke(path),
            false => self.fill(&path, FillRule::Winding, false),
        }
    }

    /// Draws with `draw`, which draws one thing inside `bounds`: straight
    /// onto the canvas, or on a layer of its own where a shadow, a blur or
    /// the way it blends needs that.
    fn layered(&mut self, bounds: Rect, draw: impl Fn(&mut Pixmap, Option<&Mask>, BlendMode)) {
        let (blend, clip) = (self.state.blend, self.state.clip.clone());
        let clip = clip.as_deref();
        let (shadow, blur) = (self.state.shadow, self.state.blur);
        let [w, h] = self.size();
        let apart = needs_layer(blend);
        if shadow.is_none() && blur == 0.0 && !apart {
            // Nothing of it shows: a common case for games.
            let seen = bounds.right() >= 0.0
                && bounds.bottom() >= 0.0
                && bounds.left() <= w as f32
                && bounds.top() <= h as f32;
            if seen {
                draw(&mut self.pixels, clip, blend);
            }
            return;
        }
        let mut layer = pixmap(w, h);
        draw(&mut layer, None, BlendMode::SourceOver);
        if blur > 0.0 {
            blurred(&mut layer, blur);
        }
        let plain = PixmapPaint {
            blend_mode: blend,
            ..PixmapPaint::default()
        };
        if let Some(shadow) = shadow {
            let mut under = pixmap(w, h);
            let [x, y] = shadow.by;
            let to = Transform::from_translate(x, y);
            under.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint::default(), to, None);
            tint(&mut under, shadow.color);
            if shadow.blur > 0.0 {
                blurred(&mut under, shadow.blur / 2.0);
            }
            self.pixels
                .draw_pixmap(0, 0, under.as_ref(), &plain, Transform::identity(), clip);
        }
        self.pixels
            .draw_pixmap(0, 0, layer.as_ref(), &plain, Transform::identity(), clip);
    }
}

fn pixmap(w: u32, h: u32) -> Pixmap {
    let fits = w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MOST && w.max(h) <= LONGEST;
    let made = fits.then(|| Pixmap::new(w, h)).flatten();
    made.unwrap_or_else(|| Pixmap::new(1, 1).expect("one pixel fits"))
}

/// Pixels whose colors are multiplied by the alpha, without that.
pub fn plain(bytes: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    for px in out.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a != 255 && a != 0 {
            for c in &mut px[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    out
}

/// A picture as [`Sources`] gives it, from plain pixels.
pub fn picture(w: u32, h: u32, bytes: &[u8]) -> Option<Pixmap> {
    let mut out = Pixmap::new(w, h).filter(|p| p.data().len() == bytes.len())?;
    for (to, px) in (out.data_mut().as_chunks_mut::<4>().0.iter_mut()).zip(bytes.as_chunks().0) {
        let [r, g, b, a] = *px;
        let mul = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
        *to = match a {
            255 => *px,
            _ => [mul(r), mul(g), mul(b), a],
        };
    }
    Some(out)
}

/// A shape of a picture made of shapes, like an SVG.
pub struct Drawing {
    pub path: Option<Path>,
    pub even_odd: bool,
    /// A line this wide instead of an area, if above 0.
    pub stroke: f32,
    pub round: bool,
    pub color: [u8; 4],
}

/// Draws such a picture.
pub fn shapes([w, h]: [f32; 2], all: &[Drawing]) -> Option<Pixmap> {
    let mut out = Pixmap::new(
        w.ceil().clamp(1.0, 4096.0) as u32,
        h.ceil().clamp(1.0, 4096.0) as u32,
    )?;
    let still = Transform::identity();
    for d in all {
        let Some(path) = &d.path else { continue };
        let [r, g, b, a] = d.color;
        let mut paint = Paint::default();
        paint.set_color_rgba8(r, g, b, a);
        if d.stroke > 0.0 {
            let pen = Stroke {
                width: d.stroke,
                line_cap: if d.round {
                    LineCap::Round
                } else {
                    LineCap::Butt
                },
                line_join: if d.round {
                    LineJoin::Round
                } else {
                    LineJoin::Miter
                },
                ..Stroke::default()
            };
            out.stroke_path(path, &paint, &pen, still, None);
        } else {
            let rule = rule(f32::from(u8::from(d.even_odd)));
            out.fill_path(path, &paint, rule, still, None);
        }
    }
    Some(out)
}

fn rule(n: f32) -> FillRule {
    if n == 0.0 {
        FillRule::Winding
    } else {
        FillRule::EvenOdd
    }
}

/// How much bigger a transform makes things, more or less.
fn scale(t: Transform) -> f32 {
    (t.sx * t.sy - t.kx * t.ky).abs().sqrt()
}

/// Whether it only moves things by whole pixels.
fn is_plain_move(t: Transform) -> bool {
    t.is_translate() && t.tx.fract() == 0.0 && t.ty.fract() == 0.0
}

/// Whether this way of blending changes the canvas beside what is drawn.
fn needs_layer(blend: BlendMode) -> bool {
    matches!(
        blend,
        BlendMode::SourceIn
            | BlendMode::SourceOut
            | BlendMode::DestinationIn
            | BlendMode::DestinationAtop
            | BlendMode::Source
    )
}

fn paint<'a>(ink: &'a Ink, state: &State, blend: BlendMode) -> Option<Paint<'a>> {
    let shader = match ink {
        Ink::Plain(color) => {
            let mut color = *color;
            color.apply_opacity(state.alpha);
            Shader::SolidColor(color)
        }
        Ink::Shader(shader) => {
            let mut shader = shader.clone();
            shader.transform(state.to);
            shader.apply_opacity(state.alpha);
            shader
        }
        Ink::Picture { picture, at, .. } => {
            let quality = match state.smooth {
                true => FilterQuality::Bilinear,
                false => FilterQuality::Nearest,
            };
            let to = state.to.pre_concat(*at);
            Pattern::new(
                picture.as_ref().as_ref(),
                SpreadMode::Repeat,
                quality,
                state.alpha,
                to,
            )
        }
        Ink::Nothing => return None,
    };
    Some(Paint {
        shader,
        blend_mode: blend,
        anti_alias: true,
        ..Paint::default()
    })
}

fn gradient(n: &mut Numbers) -> Option<Ink> {
    let kind = n.whole()?;
    let [x0, y0, r0, x1, y1, r1]: [f32; 6] = n.some()?;
    let mut stops = Vec::new();
    for _ in 0..n.whole()? {
        let at = n.next()?;
        stops.push(GradientStop::new(at, n.color()?));
    }
    if stops.is_empty() || !finite(&[x0, y0, r0, x1, y1, r1]) {
        return Some(Ink::Nothing);
    }
    let (from, to) = (Point::from_xy(x0, y0), Point::from_xy(x1, y1));
    let (pad, still) = (SpreadMode::Pad, Transform::identity());
    let shader = match kind {
        // Two points that are one draw nothing.
        0 if from == to => None,
        0 => LinearGradient::new(from, to, stops, pad, still),
        1 if from == to && r0 == r1 => None,
        1 => RadialGradient::new(from, r0, to, r1, stops, pad, still),
        _ => {
            let turn = Transform::from_rotate_at(r0.to_degrees(), x0, y0);
            SweepGradient::new(from, 0.0, 360.0, stops, pad, turn)
        }
    };
    Some(shader.map_or(Ink::Nothing, Ink::Shader))
}

/// Gives a layer one color, where it is not clear.
fn tint(layer: &mut Pixmap, color: Color) {
    let c = color.premultiply().to_color_u8();
    let c = [c.red(), c.green(), c.blue(), c.alpha()].map(u32::from);
    for px in layer.data_mut().as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        *px = c.map(|c| ((c * a + 127) / 255) as u8);
    }
}

/// Half the size, and again, until the picture is less than twice as big as
/// `scale` of it. Gives how much bigger it must now be drawn.
fn halves(picture: &Pixmap, scale: f32) -> (Pixmap, f32) {
    let (mut now, mut by) = (half(picture), 2.0);
    while scale * by < 0.5 && now.width() > 1 && now.height() > 1 {
        now = half(&now);
        by *= 2.0;
    }
    (now, by)
}

fn half(p: &Pixmap) -> Pixmap {
    let (w, h) = (p.width() as usize, p.height() as usize);
    let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
    let mut out = pixmap(nw as u32, nh as u32);
    let from = p.data();
    for (y, row) in out.data_mut().chunks_exact_mut(nw * 4).enumerate() {
        let rows = [2 * y, (2 * y + 1).min(h - 1)].map(|y| &from[y * w * 4..(y + 1) * w * 4]);
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let cols = [2 * x * 4, (2 * x + 1).min(w - 1) * 4];
            for (i, c) in px.iter_mut().enumerate() {
                let sum: u32 = (rows.iter())
                    .map(|r| u32::from(r[cols[0] + i]) + u32::from(r[cols[1] + i]))
                    .sum();
                *c = ((sum + 2) / 4) as u8;
            }
        }
    }
    out
}

/// Blurs a layer: three box blurs, which come close to a real one.
fn blurred(layer: &mut Pixmap, sigma: f32) {
    let size = (sigma.clamp(0.0, 200.0) * 1.88 + 0.5).floor() as usize;
    let around = (size / 2).max(1);
    let (w, h) = (layer.width() as usize, layer.height() as usize);
    let mut line = vec![[0u8; 4]; w.max(h)];
    let px = layer.data_mut().as_chunks_mut::<4>().0;
    for _ in 0..3 {
        for row in px.chunks_exact_mut(w) {
            line[..w].copy_from_slice(row);
            smear(&line[..w], around, |i, c| row[i] = c);
        }
        for x in 0..w {
            for (y, c) in line[..h].iter_mut().enumerate() {
                *c = px[y * w + x];
            }
            smear(&line[..h], around, |i, c| px[i * w + x] = c);
        }
    }
}

fn smear(from: &[[u8; 4]], around: usize, mut put: impl FnMut(usize, [u8; 4])) {
    let count = (2 * around + 1) as u32;
    let at = |i: usize| from.get(i).copied().unwrap_or_default().map(u32::from);
    let mut sum = [0u32; 4];
    for i in 0..=around {
        let c = at(i);
        (0..4).for_each(|k| sum[k] += c[k]);
    }
    for i in 0..from.len() {
        put(i, sum.map(|s| (s / count) as u8));
        let come = at(i + around + 1);
        let go = i.checked_sub(around).map(at).unwrap_or_default();
        (0..4).for_each(|k| sum[k] = sum[k] + come[k] - go[k]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct None_;
    impl Sources for None_ {
        fn picture(&mut self, _: u32, _: u32, _: &str) -> Option<Arc<Pixmap>> {
            let mut p = Pixmap::new(2, 1)?;
            p.data_mut()
                .copy_from_slice(&[255, 0, 0, 255, 0, 0, 255, 255]);
            Some(Arc::new(p))
        }
        fn line(&mut self, _: &str, _: &str, _: bool) -> Option<Line> {
            None
        }
    }

    fn drawn(ops: &[f64]) -> Canvas {
        let mut c = Canvas::new(10, 10);
        c.run(0, ops, &[], &mut None_);
        c
    }

    fn at(c: &Canvas, x: i32, y: i32) -> [u8; 4] {
        c.read(x, y, 1, 1).try_into().expect("one pixel")
    }

    const RED: f64 = 0xff00_00ff_u32 as f64;
    const GREEN: f64 = 0x00ff_00ff_u32 as f64;
    const CLEAR: [u8; 4] = [0; 4];

    #[test]
    fn boxes_lines_and_clips() {
        // A red box moved by a transform.
        let c = drawn(&[
            30., 0., RED, 3., 1., 0., 0., 1., 2., 2., 23., 0., 0., 3., 3.,
        ]);
        assert_eq!((at(&c, 2, 2), at(&c, 5, 5)), ([255, 0, 0, 255], CLEAR));
        // A clip keeps drawing inside, until it is taken back.
        let clip = [0., 12., 0., 0., 5., 10., 22., 0., 23., 0., 0., 10., 10., 1.];
        let c = drawn(&clip);
        assert_eq!((at(&c, 4, 5), at(&c, 6, 5)), ([0, 0, 0, 255], CLEAR));
        let mut more = clip.to_vec();
        more.extend([30., 0., GREEN, 23., 6., 0., 1., 1.]);
        assert_eq!(at(&drawn(&more), 6, 0), [0, 255, 0, 255]);
        // A line two pixels wide.
        let line = [35., 2., 0., 0., 10., 5., 0., 5., 6., 10., 5., 21.];
        let c = drawn(&line);
        assert_eq!(at(&c, 5, 4), [0, 0, 0, 255]);
        assert_eq!(at(&c, 5, 7), CLEAR);
        // A circle, and whether points are in it.
        let c = drawn(&[10., 5., 5., 4., 4., 0., 0., 6.3, 0., 20., 0.]);
        assert_eq!((at(&c, 5, 5), at(&c, 0, 0)), ([0, 0, 0, 255], CLEAR));
        assert!(c.hit(5.0, 5.0, false, false) && !c.hit(1.0, 1.0, false, false));
        // Clearing leaves nothing.
        let c = drawn(&[23., 0., 0., 10., 10., 25., 0., 0., 5., 5.]);
        assert_eq!((at(&c, 1, 1), at(&c, 7, 7)), (CLEAR, [0, 0, 0, 255]));
    }

    #[test]
    fn pictures_gradients_blends_and_shadows() {
        // Two pixels drawn four times as big, without smoothing.
        let ops = [43., 0., 50., 0., 0., 0., 0., 0., 2., 1., 0., 0., 8., 4.];
        let c = drawn(&ops);
        assert_eq!(
            (at(&c, 1, 1), at(&c, 6, 1)),
            ([255, 0, 0, 255], [0, 0, 255, 255])
        );
        // Only the second of them.
        let ops = [43., 0., 50., 0., 0., 0., 1., 0., 1., 1., 0., 0., 4., 4.];
        assert_eq!(at(&drawn(&ops), 1, 1), [0, 0, 255, 255]);
        // Red to green across.
        let mut ops = vec![31., 0., 0., 0., 0., 0., 10., 0., 0., 2., 0., RED, 1., GREEN];
        ops.extend([23., 0., 0., 10., 10.]);
        let c = drawn(&ops);
        assert!(at(&c, 0, 0)[0] > 220 && at(&c, 9, 0)[1] > 220);
        // `destination-in` keeps only what both have.
        let c = drawn(&[23., 0., 0., 10., 10., 41., 5., 23., 0., 0., 3., 3.]);
        assert_eq!((at(&c, 1, 1), at(&c, 5, 5)), ([0, 0, 0, 255], CLEAR));
        // A red shadow, three to the right.
        let c = drawn(&[42., RED, 0., 3., 0., 23., 0., 0., 3., 3.]);
        assert_eq!(
            (at(&c, 1, 1), at(&c, 4, 1)),
            ([0, 0, 0, 255], [255, 0, 0, 255])
        );
    }

    #[test]
    fn pixels_come_back_as_they_were_put() {
        let mut c = Canvas::new(4, 4);
        let px = [10, 20, 30, 255, 200, 100, 50, 128];
        c.write(&px, 2, 1, 3, 3, [0, 0, 2, 1]);
        assert_eq!(at(&c, 3, 3), [10, 20, 30, 255]);
        c.write(&px, 2, 1, 0, 0, [1, 0, 1, 1]);
        assert_eq!(at(&c, 0, 0), CLEAR);
        let [r, _, _, a] = at(&c, 1, 0);
        assert!(r.abs_diff(200) < 3 && a == 128);
        assert_eq!(c.read(-1, -1, 2, 2)[..12], [0; 12]);
    }

    #[test]
    fn nonsense_does_no_harm() {
        let big = f64::MAX;
        for ops in [
            &[f64::NAN, -1., big][..],
            &[23., big, big, big, big],
            &[23., f64::NAN, 0., 1., 1.],
            &[10., 1., 1., -5., 1., 0., 0., 9., 1., 20., 0.],
            &[2., 4e9, 4e9, 23., 0., 0., 1., 1.],
            &[2., 0., 0., 23., 0., 0., 1., 1.],
            &[36., 0., 4e9, 1.],
            &[3., 0., 0., 0., 0., 0., 0., 12., 0., 0., 5., 5., 21.],
            &[1., 1., 16., 16., 50., 1., 2.],
        ] {
            drawn(ops);
        }
    }
}
