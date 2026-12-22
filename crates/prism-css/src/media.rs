// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The tests in `@media` and `@supports`: whether their rules apply.
//!
//! Both are conditions: tests in brackets joined by `and`, `or` and
//! `not`, like `(width >= 600px) and (hover)`. A `@media` test asks about
//! the window PRISM draws into; a `@supports` test asks whether PRISM can
//! read a declaration (`(display: grid)`) or a selector
//! (`selector(:is(a))`). A test PRISM cannot read is false, as the
//! standards say (Media Queries 4, section 3; CSS Conditional 3).

use crate::selector::{parse_list, top_level};
use crate::tokens::{Tok, tokenize};
use crate::values::Input;

/// The window that `@media` asks about, in CSS pixels.
#[derive(Clone, Copy)]
pub(crate) struct Window {
    pub width: f32,
    pub height: f32,
}

/// Whether a media query list holds: any one query in it may.
pub(crate) fn media_matches(toks: &[Tok], window: Window) -> bool {
    if toks.iter().all(|t| *t == Tok::Space) {
        return true;
    }
    let mut rest = toks;
    loop {
        let end = top_level(rest, |t| matches!(t, Tok::Comma));
        if query(&rest[..end], window) {
            return true;
        }
        match rest.get(end + 1..) {
            Some(more) => rest = more,
            None => return false,
        }
    }
}

/// Whether a `media=""` attribute's query list holds.
pub(crate) fn media_holds(text: &str, window: Window) -> bool {
    media_matches(&tokenize(text), window)
}

/// Whether an `@container` condition holds for a container whose content
/// box is `size` (NaN for a side it does not measure, which no test of
/// that side passes).
pub(crate) fn container_holds(toks: &[Tok], size: [f32; 2]) -> bool {
    let w = Window {
        width: size[0],
        height: size[1],
    };
    let mut input = Input::new(toks);
    let leaf = |i: Input| feature(i, w).unwrap_or(false);
    condition(&mut input, &leaf) == Some(true) && input.at_end()
}

/// One query: `[not | only] type [and condition]`, or a condition alone.
fn query(toks: &[Tok], window: Window) -> bool {
    let mut input = Input::new(toks);
    let leaf = |i: Input| feature(i, window).unwrap_or(false);
    // A media type comes first if the query opens with a word that is not
    // `not`, or with `not` or `only` and then a word.
    let mut look = input.clone();
    let typed = match look.next() {
        Some(Tok::Ident(w)) if w.eq_ignore_ascii_case("not") => {
            matches!(look.next(), Some(Tok::Ident(_)))
        }
        Some(Tok::Ident(_)) => true,
        _ => false,
    };
    if !typed {
        return condition(&mut input, &leaf) == Some(true) && input.at_end();
    }
    let not = input.try_keyword(&["not"]).is_some();
    input.try_keyword(&["only"]);
    let screen = input.try_keyword(&["screen", "all"]).is_some();
    if !screen && !matches!(input.next(), Some(Tok::Ident(_))) {
        return false;
    }
    let holds = if input.at_end() {
        true
    } else if input.try_keyword(&["and"]).is_some() {
        match condition(&mut input, &leaf) {
            Some(h) => h,
            None => return false,
        }
    } else {
        return false;
    };
    input.at_end() && (screen && holds) != not
}

/// Reads `not (a)`, or `(a) [and (b)]...`, or `(a) [or (b)]...`; `leaf`
/// judges a bracket that holds a test rather than a condition. `None` if
/// the condition is not well formed.
pub(crate) fn condition(input: &mut Input, leaf: &dyn Fn(Input) -> bool) -> Option<bool> {
    if input.try_keyword(&["not"]).is_some() {
        return Some(!in_parens(input, leaf)?);
    }
    let mut holds = in_parens(input, leaf)?;
    let joiner = input.attempt(|i| i.try_keyword(&["and", "or"]));
    if let Some(j) = joiner {
        loop {
            let next = in_parens(input, leaf)?;
            holds = if j == 0 { holds && next } else { holds || next };
            let word: &[&str] = if j == 0 { &["and"] } else { &["or"] };
            if input.try_keyword(word).is_none() {
                break;
            }
        }
    }
    Some(holds)
}

/// One bracket: a nested condition, or a test for `leaf`. A function like
/// `selector(...)` goes to `leaf` whole.
fn in_parens(input: &mut Input, leaf: &dyn Fn(Input) -> bool) -> Option<bool> {
    let start = input.rest();
    match input.next()? {
        Tok::Open('(') => {
            let inner = input.block();
            let mut look = inner.clone();
            let nested = match look.next() {
                Some(Tok::Open('(') | Tok::Function(_)) => true,
                Some(Tok::Ident(w)) => {
                    w.eq_ignore_ascii_case("not")
                        && look
                            .next()
                            .is_some_and(|t| matches!(t, Tok::Open('(') | Tok::Function(_)))
                }
                _ => false,
            };
            if nested {
                let mut cond = inner;
                return condition(&mut cond, leaf).filter(|_| cond.at_end());
            }
            Some(leaf(inner))
        }
        Tok::Function(_) => {
            input.block();
            let len = start.len() - input.rest().len();
            Some(leaf(Input::new(&start[..len])))
        }
        _ => None,
    }
}

/// One media test, like `(min-width: 40em)`, `(width >= 600px)`,
/// `(400px < width <= 700px)` or `(hover)`. `None` if PRISM cannot read it.
fn feature(mut input: Input, w: Window) -> Option<bool> {
    let toks: Vec<&Tok> = std::iter::from_fn(|| input.next()).collect();
    match toks.as_slice() {
        [Tok::Ident(name)] => boolean(name, w),
        [Tok::Ident(name), Tok::Colon, rest @ ..] => {
            let name = name.to_ascii_lowercase();
            let name = name.trim_start_matches("-webkit-");
            let (bound, name) = match name.split_once('-') {
                Some(("min", n)) => (Some(true), n),
                Some(("max", n)) => (Some(false), n),
                _ => (None, name),
            };
            match (number(name, w), bound) {
                (Some(have), b) => {
                    let want = value_of(rest)?;
                    Some(match b {
                        Some(true) => have >= want,
                        Some(false) => have <= want,
                        None => (have - want).abs() < 0.001,
                    })
                }
                (None, None) => discrete(name, rest),
                (None, Some(_)) => None,
            }
        }
        _ => range(&toks, w),
    }
}

/// `(width >= 600px)`, `(600px <= width)` or `(400px < width < 700px)`.
fn range(toks: &[&Tok], w: Window) -> Option<bool> {
    let at = toks.iter().position(|t| matches!(t, Tok::Ident(_)))?;
    let Tok::Ident(name) = toks[at] else {
        return None;
    };
    let have = number(&name.to_ascii_lowercase(), w)?;
    // The comparison right after the name, and the one before it (turned
    // around, so both read "have op value").
    let after = compare(&toks[at + 1..]).map(|(op, len)| (op, value_of(&toks[at + 1 + len..])));
    let before = (at > 0).then(|| {
        let ops = toks[..at]
            .iter()
            .rposition(|t| !matches!(t, Tok::Delim(_)))?
            + 1;
        let (op, _) = compare(&toks[ops..at])?;
        Some((flip(op), value_of(&toks[..ops])))
    });
    let mut tests = Vec::new();
    if let Some((op, v)) = after {
        tests.push((op, v?));
    }
    if let Some(b) = before {
        let (op, v) = b?;
        tests.push((op, v?));
    }
    (!tests.is_empty()).then(|| tests.iter().all(|&(op, v)| test(have, op, v)))
}

/// A comparison at the start of `toks` (`<`, `<=`, `>`, `>=`, `=`) and how
/// many tokens it takes.
fn compare(toks: &[&Tok]) -> Option<(&'static str, usize)> {
    match toks {
        [Tok::Delim('<'), Tok::Delim('='), ..] => Some(("<=", 2)),
        [Tok::Delim('>'), Tok::Delim('='), ..] => Some((">=", 2)),
        [Tok::Delim('<'), ..] => Some(("<", 1)),
        [Tok::Delim('>'), ..] => Some((">", 1)),
        [Tok::Delim('='), ..] => Some(("=", 1)),
        _ => None,
    }
}

fn flip(op: &str) -> &'static str {
    match op {
        "<" => ">",
        "<=" => ">=",
        ">" => "<",
        ">=" => "<=",
        _ => "=",
    }
}

fn test(have: f32, op: &str, want: f32) -> bool {
    match op {
        "<" => have < want,
        "<=" => have <= want,
        ">" => have > want,
        ">=" => have >= want,
        _ => (have - want).abs() < 0.001,
    }
}

/// A length in pixels (`em` and `rem` are 16px, as in a fresh window),
/// a resolution in dots per pixel, a ratio like `16/9`, or a number.
fn value_of(toks: &[&Tok]) -> Option<f32> {
    match toks {
        [Tok::Dimension { value, unit }] => Some(
            value
                * match &*unit.to_ascii_lowercase() {
                    "px" | "dppx" | "x" => 1.0,
                    "em" | "rem" => 16.0,
                    "dpi" => 1.0 / 96.0,
                    "dpcm" => 2.54 / 96.0,
                    _ => return None,
                },
        ),
        [Tok::Number { value, .. }] => Some(*value),
        [
            Tok::Number { value: a, .. },
            Tok::Delim('/'),
            Tok::Number { value: b, .. },
        ] if *b != 0.0 => Some(a / b),
        _ => None,
    }
}

/// The features that are numbers: sizes, ratios and resolutions.
fn number(name: &str, w: Window) -> Option<f32> {
    Some(match name {
        "width" | "device-width" | "inline-size" => w.width,
        "height" | "device-height" | "block-size" => w.height,
        "aspect-ratio" | "device-aspect-ratio" => w.width / w.height,
        "resolution" | "device-pixel-ratio" => 1.0,
        "color" => 8.0,
        "monochrome" | "grid" | "color-index" => 0.0,
        _ => return None,
    })
}

/// A feature written alone, like `(hover)`: true unless its value is
/// zero or `none`.
fn boolean(name: &str, w: Window) -> Option<bool> {
    let name = name.to_ascii_lowercase();
    if let Some(n) = number(&name, w) {
        return Some(n != 0.0);
    }
    let word = known(&name)?;
    Some(!matches!(word, "none" | "no-preference"))
}

/// A feature with a word for its value, like `(orientation: landscape)`.
fn discrete(name: &str, rest: &[&Tok]) -> Option<bool> {
    let [Tok::Ident(value)] = rest else {
        return None;
    };
    Some(value.eq_ignore_ascii_case(known(name)?))
}

/// The value of each word-valued feature for PRISM's window: a desktop
/// screen with a mouse, light colors, no scripts.
fn known(name: &str) -> Option<&'static str> {
    Some(match name {
        "orientation" => "landscape",
        "hover" | "any-hover" => "hover",
        "pointer" | "any-pointer" => "fine",
        "prefers-color-scheme" => "light",
        "prefers-reduced-motion"
        | "prefers-contrast"
        | "prefers-reduced-transparency"
        | "prefers-reduced-data" => "no-preference",
        "forced-colors" | "inverted-colors" => "none",
        "scripting" => "none",
        "color-gamut" => "srgb",
        "dynamic-range" | "video-dynamic-range" => "standard",
        "display-mode" => "browser",
        "update" => "fast",
        "overflow-block" => "scroll",
        "overflow-inline" => "scroll",
        _ => return None,
    })
}

/// Whether a `@supports` condition holds: PRISM can read the declaration
/// or selector in each test.
pub(crate) fn supports(toks: &[Tok]) -> bool {
    let mut input = Input::new(toks);
    condition(&mut input, &supports_test) == Some(true) && input.at_end()
}

fn supports_test(mut input: Input) -> bool {
    let toks = input.rest();
    match input.next() {
        Some(Tok::Function(f)) if f.eq_ignore_ascii_case("selector") => {
            let args = input.block();
            parse_list(args.rest()).is_some_and(|list| list.iter().all(|s| !s.never))
        }
        Some(Tok::Ident(name)) if matches!(input.next(), Some(Tok::Colon)) => {
            name.starts_with("--") || !crate::sheet::declarations(toks).is_empty()
        }
        _ => false,
    }
}
