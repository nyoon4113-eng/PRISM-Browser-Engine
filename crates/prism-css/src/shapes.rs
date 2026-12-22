// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `clip-path` and the basic shapes it takes (CSS Shapes 1 and 2).
//!
//! A shape is kept as a list of pieces: its text, with each length in it a
//! value of its own, so the lengths can be computed and the text written
//! back. The three rectangles start with their sides instead, as a list:
//! `inset()` with how far in the four sides are, and `rect()` and `xywh()`
//! with [`RECT`] or [`XYWH`] and what they were given, until they are
//! computed into an `inset()`.

use crate::tokens::Tok;
use crate::values::{Cx, Input, Type, Value, calc_degrees, degrees, length, num};

const LENGTH: Type = Type::Length {
    min0: false,
    percent: true,
    words: &["auto"],
};
const RECT: Value = Value::Keyword(1);
const XYWH: Value = Value::Keyword(2);

const BOXES: [&str; 8] = [
    "border-box",
    "padding-box",
    "content-box",
    "margin-box",
    "fill-box",
    "stroke-box",
    "view-box",
    "half-border-box",
];

/// A shape being read: its pieces so far.
#[derive(Default)]
struct Pieces {
    list: Vec<Value>,
    text: String,
}

impl Pieces {
    fn text(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn value(&mut self, v: Value) {
        self.end_text();
        self.list.push(v);
    }

    fn end_text(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.list.push(Value::Str(text.into()));
        }
    }

    /// `n` lengths with spaces between them.
    fn lengths(&mut self, input: &mut Input, n: usize) -> Option<()> {
        for i in 0..n {
            if i > 0 {
                self.text(" ");
            }
            self.value(length(input, false, true)?);
        }
        Some(())
    }
}

/// Reads a `clip-path`: `none`, a url, or a shape and a box in either order.
pub(crate) fn parse(input: &mut Input) -> Option<Value> {
    if input.try_keyword(&["none"]).is_some() {
        return Some(Value::Keyword(0));
    }
    let mut p = Pieces::default();
    if let Some(url) = input.attempt(url) {
        p.text(&format!("url({url:?})"));
        p.end_text();
        return Some(Value::List(p.list.into()));
    }
    let before = input.try_keyword(&BOXES);
    let shaped = matches!(input.peek(), Some(Tok::Function(_)));
    if shaped {
        shape(input, &mut p)?;
    }
    let around = match before {
        None if shaped => input.try_keyword(&BOXES),
        b => b,
    };
    match around {
        None if !shaped => return None,
        // The border box is what shapes are drawn in anyway.
        Some(b) if !shaped || b != 0 => {
            p.text(if shaped { " " } else { "" });
            p.text(BOXES[b as usize]);
        }
        _ => {}
    }
    p.end_text();
    Some(Value::List(p.list.into()))
}

fn url(input: &mut Input) -> Option<String> {
    match input.next()? {
        Tok::Url(url) => Some(url.to_string()),
        Tok::Function(name) if name.eq_ignore_ascii_case("url") => {
            let mut args = input.block();
            match args.next()? {
                Tok::Str(url) if args.at_end() => Some(url.to_string()),
                _ => None,
            }
        }
        _ => None,
    }
}

fn shape(input: &mut Input, p: &mut Pieces) -> Option<()> {
    let Tok::Function(name) = input.next()? else {
        return None;
    };
    let name = name.to_ascii_lowercase();
    let mut args = input.block();
    let args = &mut args;
    match name.as_str() {
        "inset" => {
            p.value(Value::List(four(args, false)?.into()));
            round(args, p)?;
        }
        "rect" | "xywh" => {
            let rect = name == "rect";
            let side = |args: &mut Input| match rect && args.try_keyword(&["auto"]).is_some() {
                true => Some(Value::Keyword(0)),
                false => length(args, false, true),
            };
            let sides: Option<Vec<Value>> = (0..4).map(|_| side(args)).collect();
            p.value(if rect { RECT } else { XYWH });
            p.value(Value::List(sides?.into()));
            round(args, p)?;
        }
        "circle" | "ellipse" => ellipse(args, &name, p)?,
        "polygon" => polygon(args, p)?,
        "path" => path(args, p)?,
        "shape" => commands(args, p)?,
        _ => return None,
    }
    p.text(")");
    args.at_end().then_some(())
}

/// One to four lengths for four sides or corners, like `margin`'s.
fn four(input: &mut Input, min0: bool) -> Option<Vec<Value>> {
    let mut got = Vec::new();
    while got.len() < 4
        && let Some(v) = length(input, min0, true)
    {
        got.push(v);
    }
    let pick = match got.len() {
        0 => return None,
        1 => [0, 0, 0, 0],
        2 => [0, 1, 0, 1],
        3 => [0, 1, 2, 1],
        _ => [0, 1, 2, 3],
    };
    Some(pick.iter().map(|&i| got[i].clone()).collect())
}

/// How many of four sides must be written out.
fn told(sides: &[Value]) -> usize {
    let same = |a: usize, b: usize| sides[a] == sides[b];
    match (same(3, 1), same(2, 0), same(1, 0)) {
        (true, true, true) => 1,
        (true, true, false) => 2,
        (true, false, _) => 3,
        _ => 4,
    }
}

/// `round` and the corners' radii, if they come next.
fn round(input: &mut Input, p: &mut Pieces) -> Option<()> {
    if input.try_keyword(&["round"]).is_none() {
        return Some(());
    }
    let across = four(input, true)?;
    let down = match input.peek() {
        Some(Tok::Delim('/')) => {
            input.next();
            four(input, true)?
        }
        _ => across.clone(),
    };
    let none = |v: &Value| matches!(v, Value::Length(n, _) if *n == 0.0);
    if across.iter().chain(&down).all(none) {
        return Some(());
    }
    let mut corners = |lead: &str, radii: &[Value]| {
        p.text(lead);
        for (i, v) in radii[..told(radii)].iter().enumerate() {
            p.text(if i > 0 { " " } else { "" });
            p.value(v.clone());
        }
    };
    corners(" round ", &across);
    if down != across {
        corners(" / ", &down);
    }
    Some(())
}

/// The inside of `circle()` or `ellipse()`: radii, then `at` and a place.
fn ellipse(input: &mut Input, name: &str, p: &mut Pieces) -> Option<()> {
    const SIDES: [&str; 4] = [
        "closest-side",
        "farthest-side",
        "closest-corner",
        "farthest-corner",
    ];
    p.text(name);
    p.text("(");
    let mut radii = Vec::new();
    while radii.len() < if name == "circle" { 1 } else { 2 } {
        match input.try_keyword(&SIDES) {
            Some(k) => radii.push(Value::Keyword(k)),
            None => match length(input, true, true) {
                Some(v) => radii.push(v),
                None => break,
            },
        }
    }
    let mut empty = true;
    if radii.iter().any(|r| *r != Value::Keyword(0)) {
        for r in radii {
            p.text(if empty { "" } else { " " });
            match r {
                Value::Keyword(k) => p.text(SIDES[k as usize]),
                v => p.value(v),
            }
            empty = false;
        }
    }
    if input.try_keyword(&["at"]).is_some() {
        p.text(if empty { "at " } else { " at " });
        position(input, p)?;
    }
    Some(())
}

/// One or two of left, center, right, top, bottom, lengths and percentages:
/// across, then down.
fn position(input: &mut Input, p: &mut Pieces) -> Option<()> {
    const WORDS: [&str; 5] = ["left", "right", "center", "top", "bottom"];
    let part = |input: &mut Input| match input.try_keyword(&WORDS) {
        Some(k) => Some(Value::Keyword(k)),
        None => length(input, false, true),
    };
    let center = Value::Keyword(2);
    let first = part(input)?;
    let second = part(input);
    let down = |v: &Value| matches!(v, Value::Keyword(3 | 4));
    let across = |v: &Value| matches!(v, Value::Keyword(0 | 1));
    let (x, y) = match second {
        None if down(&first) => (center, first),
        None => (first, center),
        // Words may come in either order, but not with a length.
        Some(x) if down(&first) => (matches!(x, Value::Keyword(_)).then_some(x)?, first),
        Some(y) if across(&y) => (y, matches!(first, Value::Keyword(_)).then_some(first)?),
        Some(y) => (first, y),
    };
    if down(&x) || across(&y) {
        return None;
    }
    for (i, v) in [x, y].into_iter().enumerate() {
        p.text(if i > 0 { " " } else { "" });
        match v {
            Value::Keyword(k) => p.text(WORDS[k as usize]),
            v => p.value(v),
        }
    }
    Some(())
}

const FILLS: [&str; 2] = ["nonzero", "evenodd"];

/// The inside of `polygon()`: a fill rule, how round its corners are, and
/// its points.
fn polygon(input: &mut Input, p: &mut Pieces) -> Option<()> {
    p.text("polygon(");
    let fill = input.try_keyword(&FILLS);
    let round = match input.try_keyword(&["round"]) {
        Some(_) => Some(length(input, true, false)?),
        None => None,
    };
    if fill.is_some() || round.is_some() {
        comma(input)?;
    }
    let round = round.filter(|v| !matches!(v, Value::Length(n, _) if *n == 0.0));
    if fill == Some(1) {
        p.text("evenodd");
    }
    let rounded = round.is_some();
    if let Some(v) = round {
        p.text(if fill == Some(1) { " round " } else { "round " });
        p.value(v);
    }
    if fill == Some(1) || rounded {
        p.text(", ");
    }
    p.lengths(input, 2)?;
    while !input.at_end() {
        comma(input)?;
        p.text(", ");
        p.lengths(input, 2)?;
    }
    Some(())
}

fn comma(input: &mut Input) -> Option<()> {
    matches!(input.next()?, Tok::Comma).then_some(())
}

/// The inside of `path()`: a fill rule and an SVG path.
fn path(input: &mut Input, p: &mut Pieces) -> Option<()> {
    p.text("path(");
    if let Some(fill) = input.try_keyword(&FILLS) {
        comma(input)?;
        p.text(if fill == 1 { "evenodd, " } else { "" });
    }
    match input.next()? {
        Tok::Str(data) => p.text(&format!("\"{}\"", path_data(data)?)),
        _ => return None,
    }
    Some(())
}

/// An SVG path's data with one space between its parts, or `None` if it is
/// empty or broken.
fn path_data(data: &str) -> Option<String> {
    let mut rest = data.trim();
    let mut out: Vec<String> = Vec::new();
    let spaces = |rest: &mut &str, comma: bool| {
        *rest = rest.trim_start();
        if comma && let Some(more) = rest.strip_prefix(',') {
            *rest = more.trim_start();
        }
    };
    while let Some(command) = rest.chars().next() {
        let count = match command.to_ascii_lowercase() {
            'm' | 'l' | 't' => 2,
            'h' | 'v' => 1,
            's' | 'q' => 4,
            'c' => 6,
            'a' => 7,
            'z' => 0,
            _ => return None,
        };
        if out.is_empty() && !matches!(command, 'm' | 'M') {
            return None;
        }
        // Closing means the same in either case, and is written `Z`.
        out.push(if count == 0 { 'Z' } else { command }.into());
        rest = &rest[1..];
        spaces(&mut rest, false);
        let mut n = 0;
        if count == 0 {
            continue;
        }
        // Numbers in rounds of `count`; a command may have more than one.
        loop {
            let flag = count == 7 && matches!(n % 7, 3 | 4);
            let len = if flag { 1 } else { number_len(rest) };
            let text = rest.get(..len)?;
            match text.parse::<f32>() {
                Ok(v) if !flag || v == 0.0 || v == 1.0 => out.push(num(v)),
                _ => return None,
            }
            rest = &rest[len..];
            n += 1;
            let had = rest.len();
            spaces(&mut rest, true);
            let more = rest.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c));
            if n % count == 0 && !more {
                // A comma must have a number after it.
                if data[data.len() - had..].trim_start().starts_with(',') {
                    return None;
                }
                break;
            }
        }
    }
    (!out.is_empty()).then(|| out.join(" "))
}

/// How long the number `text` starts with is.
fn number_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let digits = |mut i: usize| {
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let mut i = digits(usize::from(text.starts_with(['+', '-'])));
    if bytes.get(i) == Some(&b'.') {
        i = digits(i + 1);
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(i + 1), Some(b'+' | b'-')));
        let end = digits(i + 1 + sign);
        if end > i + 1 + sign {
            i = end;
        }
    }
    i
}

/// The inside of `shape()`: where it starts, then its commands.
fn commands(input: &mut Input, p: &mut Pieces) -> Option<()> {
    p.text("shape(");
    if input.try_keyword(&FILLS) == Some(1) {
        p.text("evenodd ");
    }
    input.try_keyword(&["from"])?;
    p.text("from ");
    p.lengths(input, 2)?;
    comma(input)?;
    loop {
        p.text(", ");
        command(input, p)?;
        if input.at_end() {
            return Some(());
        }
        comma(input)?;
    }
}

fn command(input: &mut Input, p: &mut Pieces) -> Option<()> {
    const COMMANDS: [&str; 8] = [
        "close", "move", "line", "hline", "vline", "curve", "smooth", "arc",
    ];
    let command = COMMANDS[input.try_keyword(&COMMANDS)? as usize];
    p.text(command);
    if command == "close" {
        return Some(());
    }
    p.text([" to ", " by "][input.try_keyword(&["to", "by"])? as usize]);
    let along = matches!(command, "hline" | "vline");
    p.lengths(input, if along { 1 } else { 2 })?;
    match command {
        "curve" | "smooth" => {
            if input.try_keyword(&["with"]).is_none() {
                return (command == "smooth").then_some(());
            }
            p.text(" with ");
            p.lengths(input, 2)?;
            if command == "curve" && input.peek() == Some(&Tok::Delim('/')) {
                input.next();
                p.text(" / ");
                p.lengths(input, 2)?;
            }
        }
        "arc" => arc(input, p)?,
        _ => {}
    }
    Some(())
}

/// The end of an `arc` command: its radii, which way round and how far it
/// goes, and how it is turned.
fn arc(input: &mut Input, p: &mut Pieces) -> Option<()> {
    input.try_keyword(&["of"])?;
    p.text(" of ");
    p.lengths(input, 1)?;
    if let Some(down) = length(input, false, true) {
        p.text(" ");
        p.value(down);
    }
    let (mut way, mut far, mut turn) = (None, None, None);
    while !matches!(input.peek(), None | Some(Tok::Comma)) {
        if way.is_none()
            && let Some(k) = input.try_keyword(&["ccw", "cw"])
        {
            way = Some(k);
        } else if far.is_none()
            && let Some(k) = input.try_keyword(&["small", "large"])
        {
            far = Some(k);
        } else if turn.is_none() && input.try_keyword(&["rotate"]).is_some() {
            turn = Some(match input.next()? {
                Tok::Function(f) if f.eq_ignore_ascii_case("calc") => {
                    calc_degrees(&mut input.block())?
                }
                tok => degrees(tok)?,
            });
        } else {
            return None;
        }
    }
    p.text(if way == Some(1) { " cw" } else { "" });
    p.text(if far == Some(1) { " large" } else { "" });
    if let Some(turn) = turn.filter(|&t| t != 0.0) {
        p.text(&format!(" rotate {}deg", num(turn)));
    }
    Some(())
}

/// A shape with its lengths computed, and `rect()` and `xywh()` as the
/// `inset()` they are the same as.
pub(crate) fn compute(pieces: &[Value], cx: &Cx) -> Value {
    let one = |v: &Value| match v {
        Value::Str(_) | Value::Keyword(_) => v.clone(),
        v => LENGTH.compute(v, cx),
    };
    let sides = |v: &Value| match v {
        Value::List(sides) => sides.iter().map(one).collect(),
        _ => Vec::new(),
    };
    // Pixels and a percentage.
    let parts = |v: &Value| match v {
        Value::Px(px) => (*px, 0.0),
        Value::Percent(pct) => (0.0, *pct),
        Value::PxPercent(px, pct) => (*px, *pct),
        _ => (0.0, 0.0),
    };
    let whole = |(px, pct): (f32, f32)| match (px == 0.0, pct == 0.0) {
        (_, true) => Value::Px(px),
        (true, _) => Value::Percent(pct),
        _ => Value::PxPercent(px, pct),
    };
    let from_far = |parts: (f32, f32)| match (-parts.0, 100.0 - parts.1) {
        (0.0, pct) => Value::Percent(pct),
        parts => whole(parts),
    };
    let (inset, rest) = match pieces {
        [Value::List(_), rest @ ..] => (sides(&pieces[0]), rest),
        [kind @ Value::Keyword(_), given, rest @ ..] => {
            let s = sides(given);
            let inset = if *kind == RECT {
                // Top and left are from the start, right and bottom too.
                let near = |v: &Value| match v {
                    Value::Keyword(_) => Value::Percent(0.0),
                    v => v.clone(),
                };
                let far = |v: &Value| match v {
                    Value::Keyword(_) => Value::Percent(0.0),
                    v => from_far(parts(v)),
                };
                vec![near(&s[0]), far(&s[1]), far(&s[2]), near(&s[3])]
            } else {
                let end = |at: &Value, size: &Value| {
                    let (a, b) = (parts(at), parts(size));
                    from_far((a.0 + b.0, a.1 + b.1))
                };
                vec![
                    s[1].clone(),
                    end(&s[0], &s[2]),
                    end(&s[1], &s[3]),
                    s[0].clone(),
                ]
            };
            (inset, rest)
        }
        _ => return Value::List(pieces.iter().map(one).collect()),
    };
    let head = Value::List(inset.into());
    Value::List(std::iter::once(head).chain(rest.iter().map(one)).collect())
}

/// A shape as CSS writes it.
pub(crate) fn to_css(pieces: &[Value]) -> String {
    let (mut out, rest) = match pieces {
        [Value::List(sides), rest @ ..] => (written("inset(", &sides[..told(sides)]), rest),
        [kind @ Value::Keyword(_), Value::List(sides), rest @ ..] => {
            let name = if *kind == RECT { "rect(" } else { "xywh(" };
            (written(name, sides), rest)
        }
        _ => (String::new(), pieces),
    };
    for piece in rest {
        match piece {
            Value::Str(text) => out.push_str(text),
            v => out.push_str(&LENGTH.to_css(v)),
        }
    }
    out
}

fn written(name: &str, sides: &[Value]) -> String {
    let sides: Vec<String> = sides.iter().map(|v| LENGTH.to_css(v)).collect();
    format!("{name}{}", sides.join(" "))
}

/// How far in from the border box a computed `clip-path` cuts, from the top,
/// right, bottom and left, if it is a rectangle in that box. Corners may be
/// round.
pub fn clip_inset(value: &Value) -> Option<&[Value]> {
    match value {
        Value::List(pieces) => match &pieces[..] {
            [Value::List(sides), rest @ ..] => match rest.last() {
                Some(Value::Str(end)) if end.ends_with("-box") => None,
                _ => Some(sides),
            },
            _ => None,
        },
        _ => None,
    }
}
