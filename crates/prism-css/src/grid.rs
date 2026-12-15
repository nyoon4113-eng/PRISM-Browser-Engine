// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Grid values: track lists like `[side] 200px repeat(2, 1fr)`, and grid
//! lines like `span 2`.

use crate::tokens::Tok;
use crate::values::{Cx, Input, Type, Value, is_wide, length, num};

/// A value of a grid property.
#[derive(Debug, Clone, PartialEq)]
pub enum Grid {
    /// Tracks, and the names of the lines between them.
    Tracks(Vec<Track>),
    /// Where an item starts or ends.
    Line(Line),
}

/// One part of a track list.
#[derive(Debug, Clone, PartialEq)]
pub enum Track {
    /// The names of one line, like `[main-start main]`.
    Names(Vec<Box<str>>),
    Size(Size),
    /// `repeat(count, tracks)`.
    Repeat(Repeat, Vec<Track>),
}

/// How many times a `repeat()` repeats.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Repeat {
    Times(u32),
    /// As many times as fit.
    AutoFill,
    /// As many times as fit, then empty tracks fold away.
    AutoFit,
}

/// How big a track is.
#[derive(Debug, Clone, PartialEq)]
pub enum Size {
    One(Breadth),
    MinMax(Breadth, Breadth),
    /// `fit-content(limit)`: a length or percentage.
    FitContent(Value),
}

/// One end of a track's size.
#[derive(Debug, Clone, PartialEq)]
pub enum Breadth {
    /// A length or percentage.
    Length(Value),
    /// A share of the space left over, like `1fr`.
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
}

/// A grid line: a number, a name, or a span across lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub span: bool,
    /// The line's number, or how many lines a span crosses. 0 if not given.
    pub number: i32,
    pub name: Option<Box<str>>,
}

/// Lengths in tracks: never negative, percentages allowed.
const LENGTH: Type = Type::Length {
    min0: true,
    percent: true,
    words: &[],
};

const BREADTH_WORDS: [&str; 3] = ["auto", "min-content", "max-content"];

/// Reads a track list. `full` allows line names and `repeat()`, as
/// `grid-template-columns` does; `grid-auto-columns` takes sizes only.
pub(crate) fn tracks(input: &mut Input, full: bool) -> Option<Value> {
    let list = track_list(input, full, true)?;
    Some(Value::Grid(Grid::Tracks(list).into()))
}

/// Reads tracks and names until something else comes. Needs one track.
fn track_list(input: &mut Input, full: bool, top: bool) -> Option<Vec<Track>> {
    let mut list = Vec::new();
    let (mut sizes, mut names_last, mut auto_repeats) = (0, false, 0);
    loop {
        if full && let Some(names) = names(input) {
            if names_last {
                return None; // Two name lists in a row.
            }
            names_last = true;
            if !names.is_empty() {
                list.push(Track::Names(names));
            }
            continue;
        }
        names_last = false;
        if full
            && top
            && let Some((count, inner)) = repeat(input)
        {
            auto_repeats += usize::from(!matches!(count, Repeat::Times(_)));
            list.push(Track::Repeat(count, inner));
        } else if let Some(size) = size(input) {
            list.push(Track::Size(size));
        } else {
            break;
        }
        sizes += 1;
    }
    (sizes > 0 && auto_repeats < 2).then_some(list)
}

/// Reads `[name name]`: the names of one line.
fn names(input: &mut Input) -> Option<Vec<Box<str>>> {
    if input.peek() != Some(&Tok::Open('[')) {
        return None;
    }
    input.attempt(|input| {
        input.next();
        let mut inner = input.block();
        let mut names = Vec::new();
        while let Some(tok) = inner.next() {
            match tok {
                Tok::Ident(name) if !is_wide(name) && !is_grid_word(name) => {
                    names.push(name.clone())
                }
                _ => return None,
            }
        }
        Some(names)
    })
}

/// Words a line name cannot be.
fn is_grid_word(word: &str) -> bool {
    ["span", "auto"]
        .iter()
        .any(|w| w.eq_ignore_ascii_case(word))
}

/// Reads `repeat(count, tracks)`.
fn repeat(input: &mut Input) -> Option<(Repeat, Vec<Track>)> {
    let Some(Tok::Function(name)) = input.peek() else {
        return None;
    };
    if !name.eq_ignore_ascii_case("repeat") {
        return None;
    }
    input.attempt(|input| {
        input.next();
        let mut args = input.block();
        let count = match args.try_keyword(&["auto-fill", "auto-fit"]) {
            Some(0) => Repeat::AutoFill,
            Some(_) => Repeat::AutoFit,
            None => match args.next()? {
                Tok::Number { value, int: true } if *value >= 1.0 => Repeat::Times(*value as u32),
                _ => return None,
            },
        };
        if args.next() != Some(&Tok::Comma) {
            return None;
        }
        let inner = track_list(&mut args, true, false)?;
        args.at_end().then_some((count, inner))
    })
}

/// Reads a track size: a breadth, `minmax()` or `fit-content()`.
fn size(input: &mut Input) -> Option<Size> {
    if let Some(Tok::Function(name)) = input.peek() {
        let name = name.to_ascii_lowercase();
        if name == "minmax" || name == "fit-content" {
            return input.attempt(|input| {
                input.next();
                let mut args = input.block();
                let size = if name == "minmax" {
                    let min = breadth(&mut args).filter(|b| !matches!(b, Breadth::Fr(_)))?;
                    if args.next() != Some(&Tok::Comma) {
                        return None;
                    }
                    Size::MinMax(min, breadth(&mut args)?)
                } else {
                    Size::FitContent(length(&mut args, true, true)?)
                };
                args.at_end().then_some(size)
            });
        }
    }
    breadth(input).map(Size::One)
}

fn breadth(input: &mut Input) -> Option<Breadth> {
    if let Some(word) = input.try_keyword(&BREADTH_WORDS) {
        return Some(
            [Breadth::Auto, Breadth::MinContent, Breadth::MaxContent][word as usize].clone(),
        );
    }
    if let Some(Tok::Dimension { value, unit }) = input.peek()
        && unit.eq_ignore_ascii_case("fr")
    {
        let fr = *value;
        input.next();
        return (fr >= 0.0 && fr.is_finite()).then_some(Breadth::Fr(fr));
    }
    length(input, true, true).map(Breadth::Length)
}

/// Reads a grid line (`auto` is read before this, as a keyword): a
/// number, a name, or both, or `span` with a number, a name or both.
pub(crate) fn line(input: &mut Input) -> Option<Value> {
    input.attempt(|input| {
        let (mut span, mut number, mut name) = (false, None, None);
        loop {
            if !span && input.try_keyword(&["span"]).is_some() {
                span = true;
                continue;
            }
            match input.peek() {
                Some(Tok::Number { value, int: true }) if number.is_none() => {
                    number = Some(*value as i32);
                }
                Some(Tok::Ident(word))
                    if name.is_none() && !is_wide(word) && !is_grid_word(word) =>
                {
                    name = Some(word.clone());
                }
                _ => break,
            }
            input.next();
        }
        let ok = match number {
            Some(0) => false,
            Some(n) => !span || n > 0,
            None => name.is_some(),
        };
        let number = number.unwrap_or(0);
        ok.then(|| Value::Grid(Grid::Line(Line { span, number, name }).into()))
    })
}

impl Grid {
    /// The computed value: lengths in pixels.
    pub(crate) fn compute(&self, cx: &Cx) -> Grid {
        match self {
            Grid::Tracks(list) => Grid::Tracks(list.iter().map(|t| t.compute(cx)).collect()),
            Grid::Line(line) => Grid::Line(line.clone()),
        }
    }

    pub(crate) fn to_css(&self) -> String {
        match self {
            Grid::Tracks(list) => list_css(list),
            Grid::Line(line) => {
                let mut parts = Vec::new();
                if line.span {
                    parts.push("span".to_owned());
                }
                if line.number != 0 {
                    parts.push(line.number.to_string());
                }
                parts.extend(line.name.iter().map(|n| n.to_string()));
                parts.join(" ")
            }
        }
    }
}

fn list_css(list: &[Track]) -> String {
    let parts: Vec<String> = list.iter().map(Track::to_css).collect();
    parts.join(" ")
}

impl Track {
    fn compute(&self, cx: &Cx) -> Track {
        match self {
            Track::Names(names) => Track::Names(names.clone()),
            Track::Size(size) => Track::Size(size.compute(cx)),
            Track::Repeat(count, list) => {
                Track::Repeat(*count, list.iter().map(|t| t.compute(cx)).collect())
            }
        }
    }

    fn to_css(&self) -> String {
        match self {
            Track::Names(names) => format!("[{}]", names.join(" ")),
            Track::Size(size) => size.to_css(),
            Track::Repeat(count, list) => {
                let count = match count {
                    Repeat::Times(n) => n.to_string(),
                    Repeat::AutoFill => "auto-fill".to_owned(),
                    Repeat::AutoFit => "auto-fit".to_owned(),
                };
                format!("repeat({count}, {})", list_css(list))
            }
        }
    }
}

impl Size {
    fn compute(&self, cx: &Cx) -> Size {
        match self {
            Size::One(b) => Size::One(b.compute(cx)),
            Size::MinMax(a, b) => Size::MinMax(a.compute(cx), b.compute(cx)),
            Size::FitContent(v) => Size::FitContent(LENGTH.compute(v, cx)),
        }
    }

    fn to_css(&self) -> String {
        match self {
            Size::One(b) => b.to_css(),
            Size::MinMax(a, b) => format!("minmax({}, {})", a.to_css(), b.to_css()),
            Size::FitContent(v) => format!("fit-content({})", LENGTH.to_css(v)),
        }
    }
}

impl Breadth {
    fn compute(&self, cx: &Cx) -> Breadth {
        match self {
            Breadth::Length(v) => Breadth::Length(LENGTH.compute(v, cx)),
            b => b.clone(),
        }
    }

    fn to_css(&self) -> String {
        match self {
            Breadth::Length(v) => LENGTH.to_css(v),
            Breadth::Fr(n) => format!("{}fr", num(*n)),
            Breadth::Auto => BREADTH_WORDS[0].to_owned(),
            Breadth::MinContent => BREADTH_WORDS[1].to_owned(),
            Breadth::MaxContent => BREADTH_WORDS[2].to_owned(),
        }
    }
}
