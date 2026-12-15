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

/// A gradient: its colors blend along a line, or out from a middle.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    pub shape: Shape,
    /// `repeating-...`: the stops repeat past the last one.
    pub repeating: bool,
    pub stops: Vec<Stop>,
}

/// Which way a gradient's colors run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// Along a line at an angle, in degrees: 0 is up, 90 is right.
    Linear(f32),
    /// Toward a corner, like `to top right`: `-1` or `1` across and down.
    /// The angle depends on the box's shape.
    Corner(i8, i8),
    /// Out from the middle of the box to its farthest corner, as a circle
    /// or as an ellipse the box's shape.
    Radial { circle: bool },
}

/// A color and maybe where it sits along the gradient.
#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    pub color: Color,
    /// A length or percentage along the gradient; computed stops hold
    /// [`Value::Px`] or [`Value::Percent`].
    pub at: Option<Value>,
}

impl Hash for Shadow {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (&self.lengths, self.color, self.inset).hash(h);
    }
}

impl Hash for Image {
    fn hash<H: Hasher>(&self, h: &mut H) {
        image_css(self).hash(h);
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
            match inner.next()? {
                Tok::Str(url) => Some(Value::Image(Box::new(Image::Url(url.clone())))),
                _ => None,
            }
        }
        Tok::Function(name) => {
            let name = name.to_ascii_lowercase();
            let repeating = name.starts_with("repeating-");
            let radial = match name.trim_start_matches("repeating-") {
                "linear-gradient" => false,
                "radial-gradient" => true,
                _ => return None,
            };
            let g = gradient(&mut input.block(), radial, repeating)?;
            Some(Value::Image(Box::new(Image::Gradient(g))))
        }
        _ => None,
    })
}

/// The inside of a gradient function.
fn gradient(input: &mut Input, radial: bool, repeating: bool) -> Option<Gradient> {
    let shape = match radial {
        true => radial_shape(input)?,
        false => direction(input)?,
    };
    let mut stops = Vec::new();
    loop {
        // A bare position between stops is a hint; PRISM blends evenly.
        if length(input, false, true).is_none() {
            let color = Color::parse(input)?;
            let mut at = length(input, false, true);
            if let (Some(first), Some(second)) = (at.clone(), length(input, false, true)) {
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
    (stops.len() >= 2).then_some(Gradient {
        shape,
        repeating,
        stops,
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
            match side {
                0 => y = -1,
                1 => y = 1,
                2 => x = -1,
                _ => x = 1,
            }
        }
        match (x, y) {
            (0, 0) => return None,
            (0, -1) => Shape::Linear(0.0),
            (1, 0) => Shape::Linear(90.0),
            (0, 1) => Shape::Linear(180.0),
            (-1, 0) => Shape::Linear(270.0),
            (x, y) => Shape::Corner(x, y),
        }
    } else {
        return Some(Shape::Linear(180.0));
    };
    matches!(input.next(), Some(Tok::Comma)).then_some(shape)
}

/// A radial gradient's shape, size and middle, up to the first comma.
/// PRISM keeps only circle or ellipse; it grows to the farthest corner
/// from the middle of the box.
fn radial_shape(input: &mut Input) -> Option<Shape> {
    let start = input.rest();
    if Color::parse(&mut Input::new(start)).is_some() {
        return Some(Shape::Radial { circle: false });
    }
    let mut circle = false;
    loop {
        match input.next()? {
            Tok::Comma => return Some(Shape::Radial { circle }),
            Tok::Ident(w) if w.eq_ignore_ascii_case("circle") => circle = true,
            Tok::Function(_) | Tok::Open(_) => {
                input.block();
            }
            _ => {}
        }
    }
}

/// Works out a shadow's or an image's computed value: lengths in pixels,
/// colors with `currentcolor` swapped for the element's color.
pub(crate) fn compute(value: &Value, cx: &Cx) -> Value {
    let px = |v: &Value| match v {
        Value::Length(n, Unit::Percent) => Value::Percent(*n),
        v => Value::Px(cx.px(v, false)),
    };
    match value {
        Value::Shadow(s) => Value::Shadow(Box::new(Shadow {
            lengths: s.lengths.each_ref().map(px),
            color: s.color.resolve(cx.color),
            inset: s.inset,
        })),
        Value::Image(image) => match &**image {
            Image::Gradient(g) => Value::Image(Box::new(Image::Gradient(Gradient {
                stops: g
                    .stops
                    .iter()
                    .map(|s| Stop {
                        color: s.color.resolve(cx.color),
                        at: s.at.as_ref().map(px),
                    })
                    .collect(),
                ..g.clone()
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

/// Writes an image back as CSS text.
pub(crate) fn image_css(image: &Image) -> String {
    let g = match image {
        Image::Url(url) => return format!("url({url:?})"),
        Image::Gradient(g) => g,
    };
    let len = |v: &Value| match v {
        Value::Length(n, unit) => format!("{}{}", num(*n), unit.name()),
        Value::Px(n) => format!("{}px", num(*n)),
        Value::Percent(n) => format!("{}%", num(*n)),
        _ => String::new(),
    };
    let mut parts = Vec::new();
    match g.shape {
        Shape::Linear(deg) if deg == 180.0 => {}
        Shape::Linear(deg) => parts.push(format!("{}deg", num(deg))),
        Shape::Corner(x, y) => parts.push(format!(
            "to {} {}",
            if y < 0 { "top" } else { "bottom" },
            if x < 0 { "left" } else { "right" }
        )),
        Shape::Radial { circle: true } => parts.push("circle".to_owned()),
        Shape::Radial { circle: false } => {}
    }
    for stop in &g.stops {
        parts.push(match &stop.at {
            Some(at) => format!("{} {}", stop.color.to_css(), len(at)),
            None => stop.color.to_css(),
        });
    }
    let kind = match g.shape {
        Shape::Radial { .. } => "radial",
        _ => "linear",
    };
    let repeat = if g.repeating { "repeating-" } else { "" };
    format!("{repeat}{kind}-gradient({})", parts.join(", "))
}
