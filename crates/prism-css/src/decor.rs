// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Box decorations that are more than one color: `box-shadow` and the
//! gradients of `background-image`.
//!
//! A shadow is lengths and a color, like `0 2px 4px rgba(0,0,0,.2)`. A
//! gradient is a direction or shape, then color stops: colors with
//! optional places along the gradient, like `linear-gradient(to right,
//! red, blue 80%)`. Paint turns both into pixels; this module only reads,
//! computes and writes them back.

use crate::color::Color;
use crate::tokens::Tok;
use crate::values::{Cx, Input, Unit, Value, degrees, length, num};
use std::hash::{Hash, Hasher};

/// One shadow of `box-shadow`.
#[derive(Debug, Clone, PartialEq)]
pub struct Shadow {
    /// Across and down, then blur and spread. Computed shadows hold
    /// [`Value::Px`] here.
    pub lengths: [Value; 4],
    pub color: Color,
    /// Drawn inside the box (`inset`) instead of under it.
    pub inset: bool,
}

/// One layer of `background-image`.
#[derive(Debug, Clone, PartialEq)]
pub enum Image {
    /// `url(...)`. PRISM does not load images yet, so these draw nothing.
    Url(Box<str>),
    Gradient(Gradient),
}

/// A gradient: its colors blend along a line, out from a middle, or
/// around a middle.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    pub shape: Shape,
    /// `repeating-...`: the stops repeat past the last one.
    pub repeating: bool,
    /// The colors in order, with any hints between them.
    pub stops: Vec<Stop>,
    /// The middle of a radial or conic gradient, across then down, as
    /// lengths or percentages of the box; the box's middle if not given.
    pub at: Option<[Value; 2]>,
}

/// Which way a gradient's colors run.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// Along a line at an angle, in degrees: 0 is up, 90 is right.
    Linear(f32),
    /// Toward a side or corner, like `to top right`: `-1`, `0` or `1`
    /// across and down. A corner's angle depends on the box's shape.
    Corner(i8, i8),
    /// Out from the middle, as a circle or an ellipse of `size`.
    Radial { circle: bool, size: Extent },
    /// Around the middle, starting this many degrees clockwise from up.
    Conic(f32),
}

/// How big a radial gradient's ending shape is.
#[derive(Debug, Clone, PartialEq)]
pub enum Extent {
    /// Grows until it meets the nearest side, the farthest side, or
    /// passes through the nearest or farthest corner. Each is one of
    /// these, in order.
    Reach(u8),
    /// A circle of this radius.
    Radius(Value),
    /// An ellipse this wide and tall, from its middle.
    Radii(Value, Value),
}

/// The four ways a radial gradient can size itself to the box.
pub const REACH: [&str; 4] = [
    "closest-side",
    "farthest-side",
    "closest-corner",
    "farthest-corner",
];
const FARTHEST_CORNER: u8 = 3;

/// A color and maybe where it sits along the gradient. A stop with no
/// color is a hint: where the blend between its neighbors is halfway.
#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    pub color: Option<Color>,
    /// Where it sits: a length or percentage along the line (or out from
    /// the middle), or an angle around a conic gradient. Computed stops
    /// hold [`Value::Px`], [`Value::Percent`] or a [`Value::Angle`] in
    /// degrees.
    pub at: Option<Value>,
}

impl Hash for Shadow {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (&self.lengths, self.color, self.inset).hash(h);
    }
}

impl Hash for Image {
    fn hash<H: Hasher>(&self, h: &mut H) {
        // Values never hold NaN, so equal images write the same text.
        format!("{self:?}").hash(h);
    }
}

/// Reads one shadow: lengths (two to four), a color and `inset`, with the
/// color and `inset` before or after the lengths.
pub(crate) fn shadow(input: &mut Input) -> Option<Value> {
    input.attempt(|input| {
        let (mut lengths, mut color, mut inset) = (Vec::new(), None, false);
        while !matches!(input.peek(), None | Some(Tok::Comma)) {
            if !inset && input.try_keyword(&["inset"]).is_some() {
                inset = true;
            } else if color.is_none()
                && let Some(c) = Color::parse(input)
            {
                color = Some(c);
            } else if lengths.is_empty() {
                // The lengths come together.
                while lengths.len() < 4
                    && let Some(l) = length(input, lengths.len() == 2, false)
                {
                    lengths.push(l);
                }
                if lengths.len() < 2 {
                    return None;
                }
            } else {
                return None;
            }
        }
        lengths.resize(4, Value::Length(0.0, Unit::Px));
        let lengths: [Value; 4] = lengths.try_into().ok()?;
        let color = color.unwrap_or(Color::Current);
        Some(Value::Shadow(Box::new(Shadow {
            lengths,
            color,
            inset,
        })))
    })
}

/// Reads one image: `url(...)` or a gradient function.
pub(crate) fn image(input: &mut Input) -> Option<Value> {
    input.attempt(|input| match input.next()? {
        Tok::Url(url) => Some(Value::Image(Box::new(Image::Url(url.clone())))),
        Tok::Function(name) if name.eq_ignore_ascii_case("url") => {
            let mut inner = input.block();
            match (inner.next()?, inner.at_end()) {
                (Tok::Str(url), true) => Some(Value::Image(Box::new(Image::Url(url.clone())))),
                _ => None,
            }
        }
        Tok::Function(name) => {
            let name = name.to_ascii_lowercase();
            let repeating = name.starts_with("repeating-");
            let kind = ["linear-gradient", "radial-gradient", "conic-gradient"]
                .iter()
                .position(|k| *k == name.trim_start_matches("repeating-"))?;
            let g = gradient(&mut input.block(), kind, repeating)?;
            Some(Value::Image(Box::new(Image::Gradient(g))))
        }
        _ => None,
    })
}

/// The inside of a gradient function: linear (0), radial (1) or conic (2).
fn gradient(input: &mut Input, kind: usize, repeating: bool) -> Option<Gradient> {
    let (shape, at) = match kind {
        0 => (direction(input)?, None),
        1 => radial_shape(input)?,
        _ => conic_start(input)?,
    };
    let angles = kind == 2;
    let place = |input: &mut Input| match angles {
        true => input.attempt(|i| {
            let tok = i.next()?;
            match tok {
                Tok::Percent(n) => Some(Value::Length(*n, Unit::Percent)),
                Tok::Number { value, .. } if *value == 0.0 => Some(Value::Angle(0.0, 0)),
                tok => degrees(tok).map(|d| Value::Angle(d, 0)),
            }
        }),
        false => length(input, false, true),
    };
    let mut stops = Vec::new();
    loop {
        if let Some(at) = place(input) {
            // A bare place between two colors is a hint.
            let after_color = stops.last().is_some_and(|s: &Stop| s.color.is_some());
            if !after_color || !matches!(input.peek(), Some(Tok::Comma)) {
                return None;
            }
            stops.push(Stop {
                color: None,
                at: Some(at),
            });
        } else {
            let color = Some(Color::parse(input)?);
            let mut at = place(input);
            if let (Some(first), Some(second)) = (at.clone(), place(input)) {
                // `red 10% 20%` is two stops of the same color.
                stops.push(Stop {
                    color,
                    at: Some(first),
                });
                at = Some(second);
            }
            stops.push(Stop { color, at });
        }
        match input.next() {
            None => break,
            Some(Tok::Comma) => {}
            Some(_) => return None,
        }
    }
    // A hint needs a color on each side.
    if stops.last()?.color.is_none() {
        return None;
    }
    Some(Gradient {
        shape,
        repeating,
        stops,
        at,
    })
}

/// A linear gradient's direction and the comma after it, or the default
/// (down) when it starts with a color.
fn direction(input: &mut Input) -> Option<Shape> {
    let shape = if let Some(deg) = input.attempt(|i| i.next().and_then(degrees)) {
        Shape::Linear(deg)
    } else if input.try_keyword(&["to"]).is_some() {
        let (mut x, mut y) = (0, 0);
        while let Some(side) = input.try_keyword(&["top", "bottom", "left", "right"]) {
            let (axis, way) = match side {
                0 => (&mut y, -1),
                1 => (&mut y, 1),
                2 => (&mut x, -1),
                _ => (&mut x, 1),
            };
            if *axis != 0 {
                return None;
            }
            *axis = way;
        }
        if (x, y) == (0, 0) {
            return None;
        }
        Shape::Corner(x, y)
    } else {
        return Some(Shape::Corner(0, 1));
    };
    matches!(input.next(), Some(Tok::Comma)).then_some(shape)
}

/// A radial gradient's shape, size and middle, and the comma after them.
fn radial_shape(input: &mut Input) -> Option<(Shape, Option<[Value; 2]>)> {
    let (mut circle, mut ellipse, mut size) = (false, false, None);
    loop {
        if !circle
            && !ellipse
            && let Some(w) = input.try_keyword(&["circle", "ellipse"])
        {
            (circle, ellipse) = (w == 0, w == 1);
        } else if size.is_none()
            && let Some(r) = input.try_keyword(&REACH)
        {
            size = Some(Extent::Reach(r));
        } else if size.is_none()
            && let Some(a) = length(input, true, true)
        {
            size = Some(match length(input, true, true) {
                Some(b) => Extent::Radii(a, b),
                None => Extent::Radius(a),
            });
        } else {
            break;
        }
    }
    // A circle has one radius, and it is not a percentage.
    match &size {
        Some(Extent::Radius(Value::Length(_, Unit::Percent))) => return None,
        Some(Extent::Radius(_)) if ellipse => return None,
        Some(Extent::Radii(..)) if circle => return None,
        _ => {}
    }
    let named = circle || ellipse || size.is_some();
    let circle = circle || matches!(size, Some(Extent::Radius(_)));
    let at = middle(input)?;
    let shape = Shape::Radial {
        circle,
        size: size.unwrap_or(Extent::Reach(FARTHEST_CORNER)),
    };
    // With no shape, size or middle, the first stop comes straight away.
    if !named && at.is_none() {
        return Some((shape, None));
    }
    matches!(input.next(), Some(Tok::Comma)).then_some((shape, at))
}

/// A conic gradient's `from <angle>` and middle, and the comma after them.
fn conic_start(input: &mut Input) -> Option<(Shape, Option<[Value; 2]>)> {
    let from = match input.try_keyword(&["from"]) {
        Some(_) => Some(input.next().and_then(degrees)?),
        None => None,
    };
    let at = middle(input)?;
    let shape = Shape::Conic(from.unwrap_or(0.0));
    if from.is_none() && at.is_none() {
        return Some((shape, None));
    }
    matches!(input.next(), Some(Tok::Comma)).then_some((shape, at))
}

/// `at <position>`: one or two of `left`, `center`, `right`, `top`,
/// `bottom`, lengths and percentages. Words become percentages. Gives
/// `Some(None)` when there is no `at`.
fn middle(input: &mut Input) -> Option<Option<[Value; 2]>> {
    if input.try_keyword(&["at"]).is_none() {
        return Some(None);
    }
    let center = || Value::Length(50.0, Unit::Percent);
    let (a, a_axis) = place_part(input)?;
    Some(Some(match input.attempt(place_part) {
        None if a_axis == Some(false) => [center(), a],
        None => [a, center()],
        Some((b, b_axis)) => match (a_axis, b_axis) {
            (Some(x), Some(y)) if x == y => return None,
            (Some(false), _) | (_, Some(true)) => [b, a],
            _ => [a, b],
        },
    }))
}

/// One part of a position: its value, and whether it says across
/// (`Some(true)`), down (`Some(false)`) or either (`None`).
fn place_part(input: &mut Input) -> Option<(Value, Option<bool>)> {
    const WORDS: [&str; 5] = ["left", "right", "top", "bottom", "center"];
    if let Some(w) = input.try_keyword(&WORDS) {
        let (pct, axis) = [
            (0.0, Some(true)),
            (100.0, Some(true)),
            (0.0, Some(false)),
            (100.0, Some(false)),
            (50.0, None),
        ][w as usize];
        return Some((Value::Length(pct, Unit::Percent), axis));
    }
    Some((length(input, false, true)?, None))
}

/// Works out a shadow's or an image's computed value: lengths in pixels,
/// colors with `currentcolor` swapped for the element's color.
pub(crate) fn compute(value: &Value, cx: &Cx) -> Value {
    let px = |v: &Value| match v {
        Value::Length(n, Unit::Percent) => Value::Percent(*n),
        // A sum with a percentage in it waits for the box's size.
        Value::Calc(sum) if sum.used & 1 != 0 => v.clone(),
        Value::Angle(..) => v.clone(),
        v => Value::Px(cx.px(v, false)),
    };
    // A radius that works out below zero is zero.
    let radius = |v: &Value| match px(v) {
        Value::Px(n) => Value::Px(n.max(0.0)),
        v => v,
    };
    match value {
        Value::Shadow(s) => Value::Shadow(Box::new(Shadow {
            lengths: s.lengths.each_ref().map(px),
            color: s.color.resolve(cx.color),
            inset: s.inset,
        })),
        Value::Image(image) => match &**image {
            Image::Gradient(g) => Value::Image(Box::new(Image::Gradient(Gradient {
                shape: match &g.shape {
                    Shape::Radial { circle, size } => Shape::Radial {
                        circle: *circle,
                        size: match size {
                            Extent::Radius(r) => Extent::Radius(radius(r)),
                            Extent::Radii(a, b) => Extent::Radii(radius(a), radius(b)),
                            reach => reach.clone(),
                        },
                    },
                    shape => shape.clone(),
                },
                stops: g
                    .stops
                    .iter()
                    .map(|s| Stop {
                        color: s.color.map(|c| c.resolve(cx.color)),
                        at: s.at.as_ref().map(px),
                    })
                    .collect(),
                at: g.at.as_ref().map(|at| at.each_ref().map(px)),
                repeating: g.repeating,
            }))),
            Image::Url(_) => value.clone(),
        },
        v => v.clone(),
    }
}

/// Writes a shadow back as CSS text.
pub(crate) fn shadow_css(s: &Shadow, len: impl Fn(&Value) -> String) -> String {
    let mut parts: Vec<String> = s.lengths.iter().map(len).collect();
    parts.push(s.color.to_css());
    if s.inset {
        parts.insert(0, "inset".to_owned());
    }
    parts.join(" ")
}

/// Writes an image back as CSS text, the shortest way browsers do:
/// leaving out the default direction, shape, size and middle. `len`
/// writes a length.
pub(crate) fn image_css(image: &Image, len: impl Fn(&Value) -> String) -> String {
    let g = match image {
        Image::Url(url) => return format!("url({url:?})"),
        Image::Gradient(g) => g,
    };
    let place = |v: &Value| match v {
        Value::Angle(n, _) => format!("{}deg", num(*n)),
        v => len(v),
    };
    let mut head = Vec::new();
    let kind = match &g.shape {
        Shape::Linear(deg) => {
            head.push(format!("{}deg", num(*deg)));
            "linear"
        }
        Shape::Corner(0, 1) => "linear",
        Shape::Corner(x, y) => {
            let x = ["left", "", "right"][(x + 1) as usize];
            let y = ["top", "", "bottom"][(y + 1) as usize];
            head.push(format!("to {x} {y}").trim_end().replace("  ", " "));
            "linear"
        }
        Shape::Radial { circle, size } => {
            match size {
                Extent::Reach(FARTHEST_CORNER) if *circle => head.push("circle".into()),
                Extent::Reach(FARTHEST_CORNER) => {}
                Extent::Reach(r) if *circle => head.push(format!("circle {}", REACH[*r as usize])),
                Extent::Reach(r) => head.push(REACH[*r as usize].into()),
                Extent::Radius(r) => head.push(len(r)),
                Extent::Radii(a, b) => head.push(format!("{} {}", len(a), len(b))),
            }
            "radial"
        }
        Shape::Conic(from) => {
            if *from != 0.0 {
                head.push(format!("from {}deg", num(*from)));
            }
            "conic"
        }
    };
    let half = Value::Length(50.0, Unit::Percent);
    if let Some([x, y]) = &g.at {
        let center = |v: &Value| *v == half || *v == Value::Percent(50.0);
        if !(center(x) && center(y)) {
            head.push(format!("at {} {}", len(x), len(y)));
        }
    }
    let mut parts = vec![head.join(" ")];
    parts.retain(|p| !p.is_empty());
    for stop in &g.stops {
        let color = stop.color.map(|c| c.to_css());
        let at = stop.at.as_ref().map(place);
        parts.push(
            [color, at]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    let repeat = if g.repeating { "repeating-" } else { "" };
    format!("{repeat}{kind}-gradient({})", parts.join(", "))
}
