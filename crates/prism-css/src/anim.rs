// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Animations and transforms: `@keyframes` rules, easing functions, the
//! functions of `transform`, and each element's animations with their
//! keyframes worked out for it.
//!
//! The compositor (prism-gpu) runs animations of `opacity` and
//! `transform` without styling or laying out the page again, so those two
//! are the only properties keyframes keep.

use crate::props::Prop;
use crate::sheet::{Decl, declarations};
use crate::style::ComputedStyle;
use crate::tokens::Tok;
use crate::values::{Cx, Input, Type, Value, calc_degrees, calc_number, degrees, length, num};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// How progress speeds up and slows down between two keyframes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Easing {
    /// A cubic Bézier curve from (0, 0) to (1, 1), pulled toward
    /// (x1, y1) and (x2, y2). `linear` is `[0, 0, 1, 1]`.
    Bezier([f32; 4]),
    /// Even jumps: how many, and where they happen.
    Steps(u32, Jump),
}

/// Where the jumps of `steps()` happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Jump {
    /// At the start of each step: `jump-start`, `start`.
    Start,
    /// At the end of each step: `jump-end`, `end`.
    End,
    /// Neither at the very start nor the very end.
    None,
    /// At both: one more jump than steps.
    Both,
}

/// Easing words and the curves they stand for.
const EASINGS: [(&str, Easing); 7] = [
    ("linear", Easing::Bezier([0.0, 0.0, 1.0, 1.0])),
    ("ease", Easing::Bezier([0.25, 0.1, 0.25, 1.0])),
    ("ease-in", Easing::Bezier([0.42, 0.0, 1.0, 1.0])),
    ("ease-out", Easing::Bezier([0.0, 0.0, 0.58, 1.0])),
    ("ease-in-out", Easing::Bezier([0.42, 0.0, 0.58, 1.0])),
    ("step-start", Easing::Steps(1, Jump::Start)),
    ("step-end", Easing::Steps(1, Jump::End)),
];

/// The words of `steps()`, in the order of [`Jump`]; `start` and `end`
/// are other ways to write the first two.
const JUMPS: [(&str, Jump); 6] = [
    ("jump-start", Jump::Start),
    ("jump-end", Jump::End),
    ("jump-none", Jump::None),
    ("jump-both", Jump::Both),
    ("start", Jump::Start),
    ("end", Jump::End),
];

impl Easing {
    pub const LINEAR: Easing = EASINGS[0].1;

    /// The eased progress for progress `p`, from 0 to 1.
    pub fn at(self, p: f32) -> f32 {
        match self {
            Easing::Bezier([x1, y1, x2, y2]) => {
                if x1 == y1 && x2 == y2 {
                    return p;
                }
                let t = bezier_t(p, x1, x2);
                curve(t, y1, y2)
            }
            Easing::Steps(n, jump) => {
                let mut step = (p * n as f32).floor();
                if matches!(jump, Jump::Start | Jump::Both) {
                    step += 1.0;
                }
                let jumps = match jump {
                    Jump::Start | Jump::End => n,
                    Jump::None => n - 1,
                    Jump::Both => n + 1,
                } as f32;
                if p >= 0.0 && step < 0.0 {
                    step = 0.0;
                }
                if p <= 1.0 && step > jumps {
                    step = jumps;
                }
                step / jumps
            }
        }
    }

    pub(crate) fn to_css(self) -> String {
        if let Some((word, _)) = EASINGS.iter().find(|(_, e)| *e == self) {
            return (*word).to_owned();
        }
        match self {
            Easing::Bezier(p) => {
                let parts: Vec<String> = p.iter().map(|&n| num(n)).collect();
                format!("cubic-bezier({})", parts.join(", "))
            }
            Easing::Steps(n, Jump::End) => format!("steps({n})"),
            Easing::Steps(n, jump) => {
                let word = JUMPS.iter().find(|j| j.1 == jump).map_or("", |j| j.0);
                format!("steps({n}, {word})")
            }
        }
    }
}

/// One coordinate of a cubic Bézier from 0 to 1 with inner points `a`
/// and `b`, at `t`.
fn curve(t: f32, a: f32, b: f32) -> f32 {
    let u = 1.0 - t;
    3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
}

/// The `t` at which the curve's x is `x`: Newton's method, then halving
/// if that does not settle.
fn bezier_t(x: f32, x1: f32, x2: f32) -> f32 {
    let mut t = x;
    for _ in 0..8 {
        let err = curve(t, x1, x2) - x;
        if err.abs() < 1e-6 {
            return t;
        }
        let u = 1.0 - t;
        let slope = 3.0 * u * u * x1 + 6.0 * u * t * (x2 - x1) + 3.0 * t * t * (1.0 - x2);
        if slope.abs() < 1e-6 {
            break;
        }
        t -= err / slope;
    }
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    t = x.clamp(0.0, 1.0);
    for _ in 0..30 {
        let at = curve(t, x1, x2);
        if (at - x).abs() < 1e-6 {
            break;
        }
        if at < x {
            lo = t;
        } else {
            hi = t;
        }
        t = (lo + hi) / 2.0;
    }
    t
}

/// Reads an easing function: a word, `cubic-bezier()` or `steps()`.
pub(crate) fn easing(input: &mut Input) -> Option<Easing> {
    input.attempt(|input| match input.next()? {
        Tok::Ident(word) => EASINGS
            .iter()
            .find(|(w, _)| w.eq_ignore_ascii_case(word))
            .map(|e| e.1),
        Tok::Function(name) if name.eq_ignore_ascii_case("cubic-bezier") => {
            let args = numbers(&mut input.block())?;
            let [x1, y1, x2, y2] = args[..] else {
                return None;
            };
            let ok = (0.0..=1.0).contains(&x1) && (0.0..=1.0).contains(&x2);
            ok.then_some(Easing::Bezier([x1, y1, x2, y2]))
        }
        Tok::Function(name) if name.eq_ignore_ascii_case("steps") => {
            let mut args = input.block();
            let n = match args.next()? {
                Tok::Number { value, .. } if value.fract() == 0.0 && *value >= 1.0 => *value as u32,
                _ => return None,
            };
            let jump = match args.next() {
                None => Jump::End,
                Some(Tok::Comma) => {
                    let i = args.try_keyword(&JUMPS.map(|j| j.0))?;
                    JUMPS[i as usize].1
                }
                Some(_) => return None,
            };
            (args.at_end() && (jump != Jump::None || n > 1)).then_some(Easing::Steps(n, jump))
        }
        _ => None,
    })
}

/// Numbers separated by commas, to the end of `input`.
fn numbers(input: &mut Input) -> Option<Vec<f32>> {
    let mut out = Vec::new();
    loop {
        match input.next()? {
            Tok::Number { value, .. } if value.is_finite() => out.push(*value),
            _ => return None,
        }
        match input.next() {
            None => return Some(out),
            Some(Tok::Comma) => {}
            Some(_) => return None,
        }
    }
}

impl Hash for Easing {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self {
            Easing::Bezier(p) => p.map(f32::to_bits).hash(h),
            Easing::Steps(n, jump) => (n, jump).hash(h),
        }
    }
}

/// One function of a `transform`.
#[derive(Debug, Clone, PartialEq)]
pub enum Func {
    /// Moves right and down: lengths, maybe percentages of the box's
    /// width and height. Computed, each is `Px`, `Percent` or `PxPercent`.
    Translate(Value, Value),
    /// Stretches across and down.
    Scale(f32, f32),
    /// Turns clockwise, by this many degrees.
    Rotate(f32),
    /// Slants along x and along y, by these many degrees.
    Skew(f32, f32),
    /// `matrix(a, b, c, d, e, f)`: x' = a x + c y + e, y' = b x + d y + f.
    Matrix([f32; 6]),
}

impl Hash for Func {
    fn hash<H: Hasher>(&self, h: &mut H) {
        std::mem::discriminant(self).hash(h);
        let floats: &[f32] = match self {
            Func::Translate(x, y) => {
                (x, y).hash(h);
                &[]
            }
            Func::Scale(x, y) | Func::Skew(x, y) => &[*x, *y],
            Func::Rotate(a) => &[*a],
            Func::Matrix(m) => m,
        };
        for f in floats {
            f.to_bits().hash(h);
        }
    }
}

/// The 2D functions of `transform`, with how many arguments each takes at
/// least and at most, and what kind.
const FUNCS: [(&str, u8, u8, Arg); 22] = [
    ("translate", 1, 2, Arg::Length),
    ("translatex", 1, 1, Arg::Length),
    ("translatey", 1, 1, Arg::Length),
    ("scale", 1, 2, Arg::Number),
    ("scalex", 1, 1, Arg::Number),
    ("scaley", 1, 1, Arg::Number),
    ("rotate", 1, 1, Arg::Angle),
    ("skew", 1, 2, Arg::Angle),
    ("skewx", 1, 1, Arg::Angle),
    ("skewy", 1, 1, Arg::Angle),
    ("matrix", 6, 6, Arg::Number),
    // 3D functions, flattened onto the page as Chrome draws them with no
    // `perspective`: depth is dropped and a turn about x or y squeezes.
    // With one, depth makes what is level with the page larger or smaller.
    ("translate3d", 3, 3, Arg::Length),
    ("translatez", 1, 1, Arg::Length),
    ("scale3d", 3, 3, Arg::Number),
    ("scalez", 1, 1, Arg::Number),
    ("rotatez", 1, 1, Arg::Angle),
    ("rotatex", 1, 1, Arg::Angle),
    ("rotatey", 1, 1, Arg::Angle),
    // Three numbers, then an angle.
    ("rotate3d", 4, 4, Arg::Number),
    ("matrix3d", 16, 16, Arg::Number),
    ("perspective", 1, 1, Arg::Length),
    // `none` is handled before functions are read.
    ("", 0, 0, Arg::Number),
];

#[derive(Clone, Copy)]
enum Arg {
    Length,
    Number,
    Angle,
}

/// Reads a `transform`: `none`, or a list of functions.
pub(crate) fn transform(input: &mut Input) -> Option<Value> {
    if input.try_keyword(&["none"]).is_some() {
        return Some(Value::Keyword(0));
    }
    let mut funcs = Vec::new();
    // Where a `perspective()` is and how far off it sees the page from.
    let mut eye = None;
    let mut depth = 0.0;
    while let Some(Tok::Function(_)) = input.peek() {
        let (f, z) = func(input)?;
        match z {
            Depth::Eye(d) => (eye, depth) = (Some((funcs.len(), d)), 0.0),
            Depth::Moved(z) => depth += z,
        }
        funcs.push(f);
    }
    // What stays level with the page only looks smaller or larger: a box
    // 10px back, seen from 50px, is 50/60 as big.
    if let Some((at, d)) = eye
        && depth < d
    {
        let size = d / (d - depth);
        funcs[at] = Func::Scale(size, size);
    }
    (!funcs.is_empty()).then(|| Value::Transform(funcs.into()))
}

/// What a transform function does out of the page.
enum Depth {
    /// `perspective()`: the page is seen from this many pixels away.
    Eye(f32),
    /// It moves toward the viewer by this many pixels.
    Moved(f32),
}

fn func(input: &mut Input) -> Option<(Func, Depth)> {
    input.attempt(|input| {
        let Some(Tok::Function(name)) = input.next() else {
            return None;
        };
        let name = name.to_ascii_lowercase();
        let place = FUNCS[..FUNCS.len() - 1].iter().position(|f| f.0 == name)?;
        let (_, least, most, kind) = FUNCS[place];
        let mut args = input.block();
        let mut got: Vec<Value> = Vec::new();
        loop {
            let kind = match name.as_str() {
                "rotate3d" if got.len() == 3 => Arg::Angle,
                _ => kind,
            };
            let arg = match kind {
                Arg::Length => length(&mut args, false, true)?,
                Arg::Number => match args.next()? {
                    Tok::Number { value, .. } if value.is_finite() => Value::Number(*value),
                    Tok::Percent(p) if place < 6 => Value::Number(p / 100.0),
                    _ => return None,
                },
                Arg::Angle => match args.next()? {
                    Tok::Number { value, .. } if *value == 0.0 => Value::Number(0.0),
                    Tok::Function(f) if f.eq_ignore_ascii_case("calc") => {
                        Value::Number(calc_degrees(&mut args.block())?)
                    }
                    tok => Value::Number(degrees(tok)?),
                },
            };
            got.push(arg);
            match args.next() {
                None => break,
                Some(Tok::Comma) if got.len() < most as usize => {}
                Some(_) => return None,
            }
        }
        if got.len() < least as usize {
            return None;
        }
        let n = |i: usize| match got.get(i) {
            Some(Value::Number(n)) => *n,
            _ => 0.0,
        };
        let zero = || Value::Length(0.0, crate::Unit::Px);
        // Depths in pixels; other units count for nothing.
        let deep = |i: usize| match got.get(i) {
            Some(Value::Length(n, crate::Unit::Px)) => *n,
            _ => 0.0,
        };
        let depth = match name.as_str() {
            "perspective" if deep(0) > 0.0 => Depth::Eye(deep(0).max(1.0)),
            "translatez" => Depth::Moved(deep(0)),
            "translate3d" => Depth::Moved(deep(2)),
            _ => Depth::Moved(0.0),
        };
        let flat = match name.as_str() {
            "translate" => {
                Func::Translate(got[0].clone(), got.get(1).cloned().unwrap_or_else(zero))
            }
            "translatex" => Func::Translate(got[0].clone(), zero()),
            "translatey" => Func::Translate(zero(), got[0].clone()),
            "scale" => Func::Scale(n(0), if got.len() > 1 { n(1) } else { n(0) }),
            "scalex" => Func::Scale(n(0), 1.0),
            "scaley" => Func::Scale(1.0, n(0)),
            "rotate" => Func::Rotate(n(0)),
            "skew" => Func::Skew(n(0), n(1)),
            "skewx" => Func::Skew(n(0), 0.0),
            "skewy" => Func::Skew(0.0, n(0)),
            "translate3d" => Func::Translate(got[0].clone(), got[1].clone()),
            "translatez" => Func::Translate(zero(), zero()),
            "perspective" => Func::Scale(1.0, 1.0),
            "scale3d" => Func::Scale(n(0), n(1)),
            "scalez" => Func::Scale(1.0, 1.0),
            "rotatez" => Func::Rotate(n(0)),
            "rotatex" => Func::Scale(1.0, n(0).to_radians().cos()),
            "rotatey" => Func::Scale(n(0).to_radians().cos(), 1.0),
            "rotate3d" => flat_turn([n(0), n(1), n(2)], n(3)),
            "matrix3d" => Func::Matrix([n(0), n(1), n(4), n(5), n(12), n(13)]),
            _ => Func::Matrix(std::array::from_fn(n)),
        };
        Some((flat, depth))
    })
}

/// Reads the `translate` property: `none`, or x, then maybe y and a depth
/// (dropped, as with no perspective).
pub(crate) fn translate(input: &mut Input) -> Option<Value> {
    if input.try_keyword(&["none"]).is_some() {
        return Some(Value::Keyword(0));
    }
    let x = length(input, false, true)?;
    let y = length(input, false, true).unwrap_or(Value::Length(0.0, crate::Unit::Px));
    if input.peek().is_some() {
        length(input, false, false)?;
    }
    Some(Value::Transform([Func::Translate(x, y)].into()))
}

/// Reads the `rotate` property: `none`, an angle, or an axis (`x`, `y`,
/// `z` or three numbers) and an angle in either order.
pub(crate) fn rotate(input: &mut Input) -> Option<Value> {
    if input.try_keyword(&["none"]).is_some() {
        return Some(Value::Keyword(0));
    }
    let mut axis = [0.0, 0.0, 1.0];
    let mut angle = None;
    while input.peek().is_some() {
        if let Some(w) = input.try_keyword(&["x", "y", "z"]) {
            axis = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]][w as usize];
            continue;
        }
        match input.next()? {
            Tok::Number { value, .. } if angle.is_none() && *value != 0.0 => {
                let y = match input.next()? {
                    Tok::Number { value, .. } => *value,
                    _ => return None,
                };
                let z = match input.next()? {
                    Tok::Number { value, .. } => *value,
                    _ => return None,
                };
                axis = [*value, y, z];
            }
            Tok::Number { value, .. } if *value == 0.0 => angle = Some(0.0),
            Tok::Function(name) if name.eq_ignore_ascii_case("calc") => {
                angle = Some(calc_degrees(&mut input.block())?);
            }
            tok => angle = Some(degrees(tok)?),
        }
    }
    Some(Value::Transform([flat_turn(axis, angle?)].into()))
}

/// Reads the `scale` property: `none`, or one to three numbers or
/// percentages (across, down, depth).
pub(crate) fn scale(input: &mut Input) -> Option<Value> {
    if input.try_keyword(&["none"]).is_some() {
        return Some(Value::Keyword(0));
    }
    let mut got = Vec::new();
    while let Some(tok) = input.next() {
        got.push(match tok {
            Tok::Number { value, .. } => *value,
            Tok::Percent(p) => p / 100.0,
            Tok::Function(name) if name.eq_ignore_ascii_case("calc") => {
                calc_number(&mut input.block())?
            }
            _ => return None,
        });
    }
    match got[..] {
        [x] => Some(Value::Transform([Func::Scale(x, x)].into())),
        [x, y] | [x, y, _] => Some(Value::Transform([Func::Scale(x, y)].into())),
        _ => None,
    }
}

/// A turn of `degrees` about the axis `[x, y, z]`, seen flat on the page.
fn flat_turn([x, y, z]: [f32; 3], degrees: f32) -> Func {
    let len = (x * x + y * y + z * z).sqrt();
    if len == 0.0 {
        return Func::Rotate(0.0);
    }
    let [x, y, z] = [x / len, y / len, z / len];
    if x == 0.0 && y == 0.0 {
        return Func::Rotate(degrees * z.signum());
    }
    let (s, c) = degrees.to_radians().sin_cos();
    let t = 1.0 - c;
    // The top left of the 3D rotation matrix, by columns.
    Func::Matrix([
        t * x * x + c,
        t * x * y + s * z,
        t * x * y - s * z,
        t * y * y + c,
        0.0,
        0.0,
    ])
}

/// The computed `transform`: translations in pixels or percentages.
pub(crate) fn compute_transform(funcs: &[Func], cx: &Cx) -> Value {
    let along = Type::Length {
        min0: false,
        percent: true,
        words: &[],
    };
    Value::Transform(
        funcs
            .iter()
            .map(|f| match f {
                Func::Translate(x, y) => {
                    Func::Translate(along.compute(x, cx), along.compute(y, cx))
                }
                f => f.clone(),
            })
            .collect(),
    )
}

/// A `transform` as CSS text.
pub(crate) fn transform_css(funcs: &[Func], length: impl Fn(&Value) -> String) -> String {
    let parts: Vec<String> = funcs
        .iter()
        .map(|f| match f {
            Func::Translate(x, y) => format!("translate({}, {})", length(x), length(y)),
            Func::Scale(x, y) => format!("scale({}, {})", num(*x), num(*y)),
            Func::Rotate(a) => format!("rotate({}deg)", num(*a)),
            Func::Skew(x, y) => format!("skew({}deg, {}deg)", num(*x), num(*y)),
            Func::Matrix(m) => {
                let parts: Vec<String> = m.iter().map(|&n| num(n)).collect();
                format!("matrix({})", parts.join(", "))
            }
        })
        .collect();
    parts.join(" ")
}

/// A `@keyframes` rule as the sheet read it.
#[derive(Debug)]
pub(crate) struct Rule {
    pub name: Box<str>,
    /// Where each keyframe is (0 to 1) and its declarations, in the order
    /// written.
    pub frames: Vec<(f32, Arc<[Decl]>)>,
    /// What the first and the last keyframe set that does not move.
    pub ends: [Arc<[Decl]>; 2],
}

/// Whether an animation leaves `prop` alone, or moves it.
fn moves(prop: Prop) -> bool {
    use Prop::*;
    matches!(
        prop,
        Opacity
            | Transform
            | AnimationName
            | AnimationDuration
            | AnimationDelay
            | AnimationIterationCount
            | AnimationDirection
            | AnimationFillMode
            | AnimationPlayState
            | AnimationTimingFunction
    )
}

/// Reads the inside of `@keyframes name { ... }`.
pub(crate) fn rule(prelude: &[Tok], body: &[Tok]) -> Option<Rule> {
    let mut input = Input::new(prelude);
    let name: Box<str> = match input.next()? {
        Tok::Ident(n) if !n.eq_ignore_ascii_case("none") => n.boxed(),
        Tok::Str(n) => n.boxed(),
        _ => return None,
    };
    if !input.at_end() {
        return None;
    }
    let mut frames = Vec::new();
    let mut ends = [Vec::new(), Vec::new()];
    let mut rest = body;
    while let Some(open) = rest.iter().position(|t| *t == Tok::Open('{')) {
        let len = crate::values::block_len(&rest[open + 1..]);
        let all = declarations(&rest[open + 1..open + 1 + len]);
        for at in offsets(&rest[..open]).into_iter().flatten() {
            if at == 0.0 || at == 1.0 {
                let still = |d: &&Decl| {
                    !d.important && !moves(d.prop) && !matches!(d.value, Value::Custom(_))
                };
                ends[at as usize].extend(all.iter().filter(still).cloned());
            }
        }
        // Those that move don't take custom properties or var() yet.
        let decls: Arc<[Decl]> = (all.into_iter())
            .filter(|d| !matches!(d.value, Value::Custom(_) | Value::Pending(_)))
            .collect();
        if let Some(offsets) = offsets(&rest[..open]) {
            frames.extend(offsets.into_iter().map(|at| (at, decls.clone())));
        }
        rest = rest.get(open + len + 2..).unwrap_or(&[]);
    }
    Some(Rule {
        name,
        frames,
        ends: ends.map(Into::into),
    })
}

/// `from, 50%, to` as fractions; `None` if any part is not one.
fn offsets(toks: &[Tok]) -> Option<Vec<f32>> {
    let mut input = Input::new(toks);
    let mut out = Vec::new();
    loop {
        out.push(match input.next()? {
            Tok::Ident(w) if w.eq_ignore_ascii_case("from") => 0.0,
            Tok::Ident(w) if w.eq_ignore_ascii_case("to") => 1.0,
            Tok::Percent(p) if (0.0..=100.0).contains(p) => p / 100.0,
            _ => return None,
        });
        match input.next() {
            None => return Some(out),
            Some(Tok::Comma) => {}
            Some(_) => return None,
        }
    }
}

/// A `@keyframes` rule named by an element's `animation-name`, with its
/// keyframes worked out for that element.
#[derive(Debug, Clone)]
pub struct Frames {
    pub(crate) rule: Arc<Rule>,
    pub(crate) frames: Arc<[Keyframe]>,
}

impl Frames {
    pub fn name(&self) -> &str {
        &self.rule.name
    }

    /// Works out `rule`'s keyframes for an element.
    pub(crate) fn compute(rule: &Arc<Rule>, cx: &Cx) -> Frames {
        let frames = rule
            .frames
            .iter()
            .map(|(at, decls)| {
                let last = |prop: Prop| decls.iter().rev().find(|d| d.prop == prop && !d.important);
                let value = |prop: Prop| {
                    last(prop)
                        .filter(|d| !matches!(d.value, Value::Wide(_)))
                        .map(|d| prop.info().ty.compute(&d.value, cx))
                };
                Keyframe {
                    at: *at,
                    opacity: value(Prop::Opacity).map(|v| match v {
                        Value::Number(n) => n,
                        _ => 1.0,
                    }),
                    transform: value(Prop::Transform),
                    easing: value(Prop::AnimationTimingFunction).and_then(|v| match v {
                        Value::List(l) => match l.first() {
                            Some(Value::Easing(e)) => Some(*e),
                            _ => None,
                        },
                        _ => None,
                    }),
                }
            })
            .collect();
        Frames {
            rule: rule.clone(),
            frames,
        }
    }
}

impl PartialEq for Frames {
    fn eq(&self, other: &Frames) -> bool {
        Arc::ptr_eq(&self.rule, &other.rule) && self.frames == other.frames
    }
}

impl Hash for Frames {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.rule.name.hash(h);
    }
}

/// One keyframe, worked out for an element.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe {
    /// Where it is in the animation, from 0 to 1.
    pub at: f32,
    pub opacity: Option<f32>,
    /// A computed `transform`: [`Value::Transform`], or `none` as
    /// [`Value::Keyword`].
    pub transform: Option<Value>,
    /// How progress eases from here to the next keyframe, if it says.
    pub easing: Option<Easing>,
}

/// One running animation of an element.
#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub name: Box<str>,
    /// Seconds.
    pub duration: f32,
    /// Seconds before it starts; below zero starts part way through.
    pub delay: f32,
    /// How many times it plays; can be infinite or a fraction.
    pub iterations: f32,
    /// A keyword of `animation-direction`.
    pub direction: u8,
    /// A keyword of `animation-fill-mode`.
    pub fill: u8,
    pub paused: bool,
    /// The easing between keyframes that do not name their own.
    pub easing: Easing,
    pub keyframes: Arc<[Keyframe]>,
}

impl ComputedStyle {
    /// The element's animations: one for each name in `animation-name`
    /// that a `@keyframes` rule has, with the other `animation-*` lists
    /// repeated as needed to match.
    pub fn animations(&self) -> Vec<Animation> {
        let list = |v: &Value| match v {
            Value::List(l) => l.clone(),
            v => Arc::from([v.clone()]),
        };
        let names = list(self.animation_name());
        let pick = |v: &Value, i: usize| {
            let l = list(v);
            l[i % l.len()].clone()
        };
        let number = |v: Value| match v {
            Value::Number(n) => n,
            _ => f32::INFINITY,
        };
        let keyword = |v: Value| match v {
            Value::Keyword(k) => k,
            _ => 0,
        };
        names
            .iter()
            .enumerate()
            .filter_map(|(i, name)| {
                let Value::Frames(f) = name else {
                    return None;
                };
                Some(Animation {
                    name: f.rule.name.clone(),
                    duration: number(pick(self.animation_duration(), i)).max(0.0),
                    delay: number(pick(self.animation_delay(), i)),
                    iterations: number(pick(self.animation_iteration_count(), i)),
                    direction: keyword(pick(self.animation_direction(), i)),
                    fill: keyword(pick(self.animation_fill_mode(), i)),
                    paused: keyword(pick(self.animation_play_state(), i))
                        == crate::kw::animation_play_state::PAUSED,
                    easing: match pick(self.animation_timing_function(), i) {
                        Value::Easing(e) => e,
                        _ => Easing::LINEAR,
                    },
                    keyframes: f.frames.clone(),
                })
            })
            .collect()
    }

    /// What its animations set for good once they are over, but for what
    /// moves; a later animation wins.
    pub(crate) fn animation_ends(&self) -> Vec<Arc<[Decl]>> {
        use crate::kw::animation_direction::{ALTERNATE, ALTERNATE_REVERSE, REVERSE};
        use crate::kw::animation_fill_mode::{BOTH, FORWARDS};
        let Value::List(names) = self.animation_name() else {
            return Vec::new();
        };
        let mut rules = names.iter().filter_map(|name| match name {
            Value::Frames(f) => Some(f.rule.clone()),
            _ => None,
        });
        let over = self.animations().into_iter().filter_map(|a| {
            let rule = rules.next()?;
            let stays = [BOTH, FORWARDS].contains(&a.fill) && a.iterations.is_finite();
            let turned = a.iterations.ceil() as u64 % 2 == 0;
            let back = match a.direction {
                REVERSE => true,
                ALTERNATE => turned,
                ALTERNATE_REVERSE => !turned,
                _ => false,
            };
            (stays && !a.paused).then(|| rule.ends[usize::from(!back)].clone())
        });
        over.collect()
    }

    /// The computed `transform`'s functions; empty for `none`.
    pub fn transform_funcs(&self) -> &[Func] {
        match self.transform() {
            Value::Transform(f) => f,
            _ => &[],
        }
    }

    /// Every move the box makes, in the order CSS does them: `translate`,
    /// `rotate`, `scale`, then `transform`.
    /// Whether the box is moved at all: [`Self::all_transform_funcs`] is
    /// not empty. Cheaper than gathering the functions.
    pub fn has_transform(&self) -> bool {
        !self.transform_funcs().is_empty()
            || [self.translate(), self.rotate(), self.scale()]
                .iter()
                .any(|v| matches!(v, Value::Transform(_)))
    }

    pub fn all_transform_funcs(&self) -> std::borrow::Cow<'_, [Func]> {
        let parts = [self.translate(), self.rotate(), self.scale()];
        if parts.iter().all(|v| !matches!(v, Value::Transform(_))) {
            return std::borrow::Cow::Borrowed(self.transform_funcs());
        }
        let mut all = Vec::new();
        for v in parts {
            if let Value::Transform(f) = v {
                all.extend(f.iter().cloned());
            }
        }
        all.extend(self.transform_funcs().iter().cloned());
        std::borrow::Cow::Owned(all)
    }
}

/// Reads one `animation` of the shorthand: a name, two times (duration,
/// then delay), an easing, a count, a direction, a fill mode and a play
/// state, in any order, each at most once. Gives them in the order of
/// the longhands, with the initial value for parts left out.
pub(crate) fn one_animation(longhands: &[Prop], input: &mut Input) -> Option<Vec<Value>> {
    let mut got: Vec<Option<Value>> = vec![None; longhands.len()];
    let inner = |p: Prop| match &p.info().ty {
        Type::List(t) => *t,
        t => t,
    };
    // The name goes last, so a word like `linear` is read as an easing.
    let mut order: Vec<usize> = (0..longhands.len()).collect();
    order.sort_by_key(|&i| longhands[i] == Prop::AnimationName);
    let delay = longhands.iter().position(|&p| p == Prop::AnimationDelay)?;
    'read: while !matches!(input.peek(), None | Some(Tok::Comma)) {
        for &i in &order {
            let slot = match longhands[i] {
                Prop::AnimationDelay => continue,
                // A second time, after the duration, is the delay.
                Prop::AnimationDuration if got[i].is_some() => delay,
                _ => i,
            };
            if got[slot].is_none()
                && let Some(v) = inner(longhands[slot]).parse(input)
            {
                got[slot] = Some(v);
                continue 'read;
            }
        }
        return None;
    }
    Some(
        got.into_iter()
            .zip(longhands)
            .map(|(v, p)| {
                v.unwrap_or_else(|| match p.initial() {
                    Value::List(l) => l[0].clone(),
                    v => v.clone(),
                })
            })
            .collect(),
    )
}
