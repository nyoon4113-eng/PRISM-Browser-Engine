// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Grid values: track lists like `[side] 200px repeat(2, 1fr)`, grid
//! lines like `span 2`, and areas drawn as strings, like `"head head"
//! "side main"`. Also the `grid-template` and `grid` shorthands, which
//! set several of these at once.

use crate::tokens::Tok;
use crate::values::{Cx, Input, Type, Value, is_wide, length, num};

/// A value of a grid property.
#[derive(Debug, Clone, PartialEq)]
pub enum Grid {
    /// Tracks, and the names of the lines between them.
    Tracks(Vec<Track>),
    /// Where an item starts or ends.
    Line(Line),
    /// `grid-template-areas`.
    Areas(Areas),
    /// `subgrid`: the tracks of the parent grid the box spans. Line names
    /// after it are read and let go.
    Subgrid,
}

/// Named areas, drawn as rows of strings.
#[derive(Debug, Clone, PartialEq)]
pub struct Areas {
    /// Each row as written, tidied: names and dots one space apart.
    pub rows: Vec<Box<str>>,
    pub cols: u32,
    /// Each name and the lines around its area: first row line, last row
    /// line, first column line, last column line (the grid starts at 0).
    pub named: Vec<(Box<str>, [u32; 4])>,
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
    if full && input.try_keyword(&["subgrid"]).is_some() {
        while names(input).is_some() {}
        return Some(Value::Grid(Grid::Subgrid.into()));
    }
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
                    names.push(name.boxed())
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
                Some(Tok::Function(_)) if number.is_none() => {
                    number = Some(crate::values::calc_integer(input)?);
                    continue;
                }
                Some(Tok::Ident(word))
                    if name.is_none() && !is_wide(word) && !is_grid_word(word) =>
                {
                    name = Some(word.boxed());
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
            g => g.clone(),
        }
    }

    pub(crate) fn to_css(&self) -> String {
        match self {
            Grid::Tracks(list) => list_css(list),
            Grid::Subgrid => "subgrid".to_owned(),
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
            Grid::Areas(a) => {
                let rows: Vec<String> = a.rows.iter().map(|r| format!("\"{r}\"")).collect();
                rows.join(" ")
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

/// Reads `grid-template-areas` (`none` is read before this): one or more
/// strings, each a row of cells.
pub(crate) fn areas(input: &mut Input) -> Option<Value> {
    input.attempt(|input| {
        let mut rows = Vec::new();
        while let Some(Tok::Str(text)) = input.peek() {
            rows.push(text.boxed());
            input.next();
        }
        build_areas(&rows).map(|a| Value::Grid(Grid::Areas(a).into()))
    })
}

/// Works out the named areas of `rows`. Every row must have the same
/// number of cells, and each name must fill a rectangle.
fn build_areas(rows: &[Box<str>]) -> Option<Areas> {
    let cells: Vec<Vec<Option<String>>> =
        rows.iter().map(|r| row_cells(r)).collect::<Option<_>>()?;
    let cols = cells.first()?.len();
    if cols == 0 || cells.iter().any(|r| r.len() != cols) {
        return None;
    }
    let mut named: Vec<(Box<str>, [u32; 4])> = Vec::new();
    for (r, row) in cells.iter().enumerate() {
        for (c, name) in row.iter().enumerate() {
            let Some(name) = name else { continue };
            let (r, c) = (r as u32, c as u32);
            match named.iter_mut().find(|(n, _)| **n == **name) {
                Some((_, a)) => *a = [a[0], r + 1, a[2].min(c), a[3].max(c + 1)],
                None => named.push((name.as_str().into(), [r, r + 1, c, c + 1])),
            }
        }
    }
    for (name, [r0, r1, c0, c1]) in &named {
        let count = cells
            .iter()
            .flatten()
            .filter(|c| c.as_deref() == Some(&**name))
            .count();
        if count != ((r1 - r0) * (c1 - c0)) as usize {
            return None;
        }
        let fills = (*r0..*r1)
            .all(|r| (*c0..*c1).all(|c| cells[r as usize][c as usize].as_deref() == Some(&**name)));
        if !fills {
            return None;
        }
    }
    let tidy = |row: &Vec<Option<String>>| {
        let parts: Vec<&str> = row.iter().map(|c| c.as_deref().unwrap_or(".")).collect();
        parts.join(" ").into()
    };
    Some(Areas {
        rows: cells.iter().map(tidy).collect(),
        cols: cols as u32,
        named,
    })
}

/// The cells of one row: a name, or `None` for a run of dots. Anything
/// else in the string makes the whole value invalid.
fn row_cells(row: &str) -> Option<Vec<Option<String>>> {
    let name_char = |c: char| c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii();
    let mut cells = Vec::new();
    let mut chars = row.chars().peekable();
    while let Some(&c) = chars.peek() {
        if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
            chars.next();
        } else if c == '.' {
            while chars.next_if_eq(&'.').is_some() {}
            cells.push(None);
        } else if name_char(c) {
            let mut name = String::new();
            while let Some(c) = chars.next_if(|&c| name_char(c)) {
                name.push(c);
            }
            cells.push(Some(name));
        } else {
            return None;
        }
    }
    Some(cells)
}

/// `none` (as the keyword value), or a track list.
fn tracks_or_none(input: &mut Input) -> Option<Value> {
    match input.try_keyword(&["none"]) {
        Some(_) => Some(Value::Keyword(0)),
        None => tracks(input, true),
    }
}

/// Reads `grid-template`: `none`, `rows / columns`, or rows drawn as area
/// strings, each maybe with a size and line names, then maybe `/` and
/// the columns. Gives the rows, the columns and the areas.
pub(crate) fn template(input: &mut Input) -> Option<[Value; 3]> {
    if input.try_keyword(&["none"]).is_some() {
        return input
            .at_end()
            .then(|| std::array::from_fn(|_| Value::Keyword(0)));
    }
    let plain = input.attempt(|input| {
        let rows = tracks_or_none(input)?;
        (input.next()? == &Tok::Delim('/')).then_some(())?;
        let cols = tracks_or_none(input)?;
        input.at_end().then_some([rows, cols, Value::Keyword(0)])
    });
    if plain.is_some() {
        return plain;
    }
    input.attempt(|input| {
        let (mut list, mut strings) = (Vec::new(), Vec::new());
        loop {
            let before = names(input);
            let Some(Tok::Str(text)) = input.peek() else {
                if before.is_some() {
                    return None;
                }
                break;
            };
            strings.push(text.boxed());
            input.next();
            add_names(&mut list, before);
            list.push(Track::Size(size(input).unwrap_or(Size::One(Breadth::Auto))));
            add_names(&mut list, names(input));
        }
        let cols = match input.peek() {
            Some(Tok::Delim('/')) => {
                input.next();
                let cols = track_list(input, true, true)?;
                let auto =
                    |t: &Track| matches!(t, Track::Repeat(Repeat::AutoFill | Repeat::AutoFit, _));
                if cols.iter().any(auto) {
                    return None;
                }
                Value::Grid(Grid::Tracks(cols).into())
            }
            _ => Value::Keyword(0),
        };
        let areas = build_areas(&strings)?;
        let rows = Value::Grid(Grid::Tracks(list).into());
        input
            .at_end()
            .then(|| [rows, cols, Value::Grid(Grid::Areas(areas).into())])
    })
}

/// Adds line names after the last track, joining them to names already
/// there.
fn add_names(list: &mut Vec<Track>, names: Option<Vec<Box<str>>>) {
    let Some(names) = names.filter(|n| !n.is_empty()) else {
        return;
    };
    match list.last_mut() {
        Some(Track::Names(have)) => have.extend(names),
        _ => list.push(Track::Names(names)),
    }
}

/// What the `grid` shorthand sets besides a `grid-template`.
pub(crate) enum AutoFlow {
    /// `rows / auto-flow dense? columns?`: the rows, maybe the auto
    /// columns, and whether it is dense.
    Columns(Value, Option<Value>, bool),
    /// `auto-flow dense? rows? / columns`.
    Rows(Option<Value>, Value, bool),
}

/// Reads the `grid` shorthand's forms with `auto-flow`.
pub(crate) fn auto_flow(input: &mut Input) -> Option<AutoFlow> {
    let flow = |input: &mut Input| {
        let (mut auto, mut dense) = (false, false);
        while let Some(word) = input.try_keyword(&["auto-flow", "dense"]) {
            let seen = if word == 0 { &mut auto } else { &mut dense };
            if *seen {
                return None;
            }
            *seen = true;
        }
        auto.then_some(dense)
    };
    let slash = |input: &mut Input| (input.next()? == &Tok::Delim('/')).then_some(());
    input
        .attempt(|input| {
            let rows = tracks_or_none(input)?;
            slash(input)?;
            let dense = flow(input)?;
            let cols = tracks(input, false);
            input
                .at_end()
                .then_some(AutoFlow::Columns(rows, cols, dense))
        })
        .or_else(|| {
            input.attempt(|input| {
                let dense = flow(input)?;
                let rows = tracks(input, false);
                slash(input)?;
                let cols = tracks_or_none(input)?;
                input.at_end().then_some(AutoFlow::Rows(rows, cols, dense))
            })
        })
}
