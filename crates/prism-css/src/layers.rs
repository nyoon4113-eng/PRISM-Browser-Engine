// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where a background or mask picture sits in its box, how big it is
//! drawn, and whether it repeats: `background-position`, `-size` and
//! `-repeat`, and the same three for `mask-`.
//!
//! - A position is an x part and a y part. Each part is a word (`left`),
//!   a length or percentage (`10px`), or a word and an offset from that
//!   side (`right 10px`), kept as written so it reads back the same.
//! - A size is `cover`, `contain`, or a width and a height, each a length,
//!   a percentage or `auto`.
//! - A repeat is two of `repeat`, `space`, `round` and `no-repeat`, for
//!   across and down, kept in one keyword number: across times 4 plus
//!   down.

use crate::tokens::Tok;
use crate::values::{Cx, Input, Type, Value, length};

/// The words of a position, and the percentage and axis of each: x is
/// `Some(true)`, y `Some(false)`, and `center` either.
pub(crate) const PLACES: [&str; 5] = ["left", "center", "right", "top", "bottom"];
const PLACE: [(f32, Option<bool>); 5] = [
    (0.0, Some(true)),
    (50.0, None),
    (100.0, Some(true)),
    (0.0, Some(false)),
    (100.0, Some(false)),
];
const CENTER: u8 = 1;

/// The words of a size: `auto` for one side, or one of the others for
/// both.
pub(crate) const SIZES: [&str; 3] = ["auto", "cover", "contain"];

/// The words of a repeat, for one direction.
pub(crate) const REPEATS: [&str; 4] = ["repeat", "space", "round", "no-repeat"];
const REPEAT: u8 = 0;
const NO_REPEAT: u8 = 3;

/// One piece of a position: a word, maybe with a length after it, or a
/// length alone.
type Piece = (Option<u8>, Option<Value>);

/// Reads a position: one to four pieces, as `background-position` takes
/// them (`three` lets it take the three-piece forms, like `right 10px
/// top`, which `mask-position` refuses). Gives the x part, then the y.
pub(crate) fn position(input: &mut Input, three: bool) -> Option<Value> {
    input.attempt(|input| {
        let mut toks: Vec<Piece> = Vec::new();
        while toks.len() < 4 {
            if let Some(w) = input.try_keyword(&PLACES) {
                toks.push((Some(w), None));
            } else if let Some(v) = input.attempt(|i| length(i, false, true)) {
                toks.push((None, Some(v)));
            } else {
                break;
            }
        }
        let axis = |p: &Piece| p.0.and_then(|w| PLACE[w as usize].1);
        let [x, y] = match toks.len() {
            0 => return None,
            1 if axis(&toks[0]) == Some(false) => [(Some(CENTER), None), toks[0].clone()],
            1 => [toks[0].clone(), (Some(CENTER), None)],
            2 => {
                let (a, b) = (toks[0].clone(), toks[1].clone());
                let words = a.0.is_some() && b.0.is_some();
                match (axis(&a), axis(&b)) {
                    (Some(false), _) | (_, Some(true)) if words => [b, a],
                    (Some(false), _) | (_, Some(true)) => return None,
                    _ => [a, b],
                }
            }
            n if n == 4 || three => pairs(&toks)?,
            _ => return None,
        };
        // Two words on one axis, like `left right`, say nothing about the
        // other one.
        if axis(&x) == Some(false) || axis(&y) == Some(true) {
            return None;
        }
        Some(Value::List([part(x), part(y)].into()))
    })
}

/// Three or four pieces: two words, each with or without a length after
/// it (never after `center`), in either order.
fn pairs(toks: &[Piece]) -> Option<[Piece; 2]> {
    let mut out: Vec<Piece> = Vec::new();
    let mut rest = toks.iter();
    while let Some((word, _)) = rest.next() {
        let w = (*word)?;
        let after = rest.as_slice().first().filter(|p| p.0.is_none());
        let offset = match after {
            Some(p) if w != CENTER => {
                rest.next();
                p.1.clone()
            }
            _ => None,
        };
        out.push((Some(w), offset));
    }
    let [a, b]: [Piece; 2] = out.try_into().ok()?;
    let x_first = PLACE[a.0? as usize].1 != Some(false) && PLACE[b.0? as usize].1 != Some(true);
    Some(if x_first { [a, b] } else { [b, a] })
}

fn part((word, offset): Piece) -> Value {
    match (word, offset) {
        (Some(w), None) => Value::Keyword(w),
        (Some(w), Some(off)) => Value::List([Value::Keyword(w), off].into()),
        (None, off) => off.unwrap_or(Value::Keyword(CENTER)),
    }
}

/// The computed position: a length or percentage for x and for y.
pub(crate) fn compute_position(value: &Value, cx: &Cx) -> Value {
    let Value::List(xy) = value else {
        return value.clone();
    };
    let along = Type::Length {
        min0: false,
        percent: true,
        words: &[],
    };
    let at = |v: &Value| match v {
        Value::Keyword(w) => Value::Percent(PLACE[*w as usize].0),
        Value::List(wo) => match (&wo[0], along.compute(&wo[1], cx)) {
            // Measured from the far side: 100% less the offset.
            (Value::Keyword(w), off) if PLACE[*w as usize].0 == 100.0 => match off {
                Value::Percent(p) => Value::Percent(100.0 - p),
                Value::PxPercent(px, p) => Value::PxPercent(-px, 100.0 - p),
                Value::Px(px) => Value::PxPercent(-px, 100.0),
                other => other,
            },
            (_, off) => off,
        },
        _ => along.compute(v, cx),
    };
    Value::List(xy.iter().map(at).collect())
}

/// Writes a position back: the x part, then the y part.
pub(crate) fn position_css(value: &Value, len: impl Fn(&Value) -> String) -> String {
    let Value::List(xy) = value else {
        return len(value);
    };
    let one = |v: &Value| match v {
        Value::Keyword(w) => PLACES[*w as usize].to_owned(),
        Value::List(wo) => format!("{} {}", one_word(&wo[0]), len(&wo[1])),
        _ => len(v),
    };
    xy.iter().map(one).collect::<Vec<_>>().join(" ")
}

fn one_word(v: &Value) -> &'static str {
    match v {
        Value::Keyword(w) => PLACES[*w as usize],
        _ => "",
    }
}

/// Reads a size: `cover`, `contain`, or one or two of a length, a
/// percentage and `auto`. A missing height is `auto`.
pub(crate) fn size(input: &mut Input) -> Option<Value> {
    let side = |input: &mut Input| match input.try_keyword(&SIZES[..1]) {
        Some(_) => Some(Value::Keyword(0)),
        None => input.attempt(|i| length(i, true, true)),
    };
    if let Some(w) = input.try_keyword(&SIZES[1..]) {
        return Some(Value::Keyword(w + 1));
    }
    let w = side(input)?;
    let h = side(input).unwrap_or(Value::Keyword(0));
    Some(match (&w, &h) {
        (Value::Keyword(0), Value::Keyword(0)) => Value::Keyword(0),
        _ => Value::List([w, h].into()),
    })
}

/// Reads a repeat: `repeat-x`, `repeat-y`, or one or two of the words.
pub(crate) fn repeat(input: &mut Input) -> Option<Value> {
    if let Some(w) = input.try_keyword(&["repeat-x", "repeat-y"]) {
        return Some(Value::Keyword(match w {
            0 => REPEAT * 4 + NO_REPEAT,
            _ => NO_REPEAT * 4 + REPEAT,
        }));
    }
    let x = input.try_keyword(&REPEATS)?;
    let y = input.try_keyword(&REPEATS).unwrap_or(x);
    Some(Value::Keyword(x * 4 + y))
}

/// Writes a repeat back the shortest way.
pub(crate) fn repeat_css(k: u8) -> String {
    let (x, y) = ((k / 4) as usize, (k % 4) as usize);
    match (x as u8, y as u8) {
        (REPEAT, NO_REPEAT) => "repeat-x".into(),
        (NO_REPEAT, REPEAT) => "repeat-y".into(),
        _ if x == y => REPEATS[x].into(),
        _ => format!("{} {}", REPEATS[x], REPEATS[y]),
    }
}

/// Whether the next token starts a size after a position, as in
/// `center / cover`.
pub(crate) fn slash(input: &mut Input) -> bool {
    input
        .attempt(|i| matches!(i.next()?, Tok::Delim('/')).then_some(()))
        .is_some()
}
