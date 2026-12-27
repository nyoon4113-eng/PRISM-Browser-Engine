// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `@font-face` rules: fonts a page brings along.

use crate::selector::top_level;
use crate::tokens::{Tok, tokenize};
use crate::values::Input;

/// Where a font may come from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FontSource {
    /// A file at this address.
    Url(Box<str>),
    /// A font of this name on the computer.
    Local(Box<str>),
}

/// One `@font-face` rule.
#[derive(Debug, Clone, PartialEq)]
pub struct FontFace {
    /// The family the page calls it by, lowercased.
    pub family: Box<str>,
    /// The first of these that is there is used.
    pub sources: Vec<FontSource>,
    /// The lightest and the heaviest weight it is for.
    pub weight: [f32; 2],
    pub italic: bool,
    /// The letters it is for, from and to; empty for all of them.
    pub letters: Vec<(u32, u32)>,
}

impl FontFace {
    /// Reads what is between the `{` and `}` of a rule.
    pub fn parse(block: &str) -> Option<FontFace> {
        let mut face = FontFace {
            family: "".into(),
            sources: Vec::new(),
            weight: [400.0; 2],
            italic: false,
            letters: Vec::new(),
        };
        let toks = tokenize(block);
        let mut rest = &toks[..];
        while !rest.is_empty() {
            let end = top_level(rest, |t| matches!(t, Tok::Semicolon));
            let mut input = Input::new(&rest[..end]);
            if let (Some(Tok::Ident(what)), Some(Tok::Colon)) = (input.next(), input.next()) {
                let value: Vec<&Tok> = input.rest().iter().filter(|t| **t != Tok::Space).collect();
                match &*what.to_ascii_lowercase() {
                    "font-family" => face.family = name(&value).to_lowercase().into(),
                    "src" => face.sources = sources(&value),
                    "font-weight" => face.weight = weights(&value).unwrap_or(face.weight),
                    "font-style" => {
                        let slants = ["italic", "oblique"];
                        face.italic = matches!(value.first(), Some(Tok::Ident(w))
                            if slants.iter().any(|s| s.eq_ignore_ascii_case(w)));
                    }
                    _ => {}
                }
            }
            rest = rest.get(end + 1..).unwrap_or(&[]);
        }
        face.letters = letters(block);
        (!face.family.is_empty() && !face.sources.is_empty()).then_some(face)
    }

    /// Whether it is for the letter `ch`.
    pub fn is_for(&self, ch: char) -> bool {
        let c = ch as u32;
        self.letters.is_empty() || self.letters.iter().any(|&(a, b)| (a..=b).contains(&c))
    }
}

/// A name in quotes, or of plain words.
fn name(value: &[&Tok]) -> String {
    let words = value.iter().filter_map(|t| match t {
        Tok::Str(s) | Tok::Ident(s) => Some(s.to_string()),
        _ => None,
    });
    words.collect::<Vec<_>>().join(" ")
}

fn weights(value: &[&Tok]) -> Option<[f32; 2]> {
    let one = |t: &&Tok| match t {
        Tok::Number { value, .. } => Some(*value),
        Tok::Ident(w) if w.eq_ignore_ascii_case("normal") => Some(400.0),
        Tok::Ident(w) if w.eq_ignore_ascii_case("bold") => Some(700.0),
        _ => None,
    };
    let first = one(value.first()?)?;
    let last = value.get(1).and_then(one).unwrap_or(first);
    Some([first.min(last), first.max(last)])
}

/// The list of `src`, without the kinds of file PRISM does not read.
fn sources(value: &[&Tok]) -> Vec<FontSource> {
    /// Formats of `format()` that are read.
    const FORMATS: [&str; 8] = [
        "woff2",
        "woff",
        "truetype",
        "opentype",
        "woff2-variations",
        "woff-variations",
        "truetype-variations",
        "opentype-variations",
    ];
    let mut out: Vec<FontSource> = Vec::new();
    for one in value.split(|t| **t == Tok::Comma) {
        let mut found = None;
        let mut known = true;
        let mut i = 0;
        while let Some(t) = one.get(i) {
            i += 1;
            match t {
                Tok::Url(u) => found = Some(FontSource::Url(u.to_string().into())),
                Tok::Function(f) => {
                    let end = one[i..].iter().position(|t| **t == Tok::Close);
                    let inside = &one[i..end.map_or(one.len(), |e| i + e)];
                    i += inside.len() + 1;
                    match &*f.to_ascii_lowercase() {
                        "url" => found = Some(FontSource::Url(name(inside).into())),
                        "local" => found = Some(FontSource::Local(name(inside).into())),
                        "format" => {
                            let kind = name(inside).to_ascii_lowercase();
                            known = FORMATS.contains(&&*kind);
                        }
                        // Fonts with colors of a kind that is not drawn are
                        // still letters.
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        out.extend(found.filter(|_| known));
    }
    out
}

/// What `unicode-range` says. Its `U+26` and `U+0-7F` are like nothing else
/// in CSS, so they are read from the text itself.
fn letters(block: &str) -> Vec<(u32, u32)> {
    let lower = block.to_ascii_lowercase();
    let Some((_, after)) = lower.split_once("unicode-range") else {
        return Vec::new();
    };
    let value = after.split([';', '}']).next().unwrap_or("");
    let value = value.trim_start().trim_start_matches(':');
    let one = |part: &str| {
        let part = part.trim().strip_prefix("u+")?;
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.to_owned(), b.to_owned()),
            None => (part.replace('?', "0"), part.replace('?', "f")),
        };
        let hex = |s: &str| u32::from_str_radix(s.trim(), 16).ok();
        Some((hex(&a)?, hex(&b)?))
    };
    value.split(',').filter_map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_say_what_a_font_is_and_where() {
        let face = FontFace::parse(
            "font-family: 'Open Sans'; font-style: italic; font-weight: 300 800;
             src: url(a.eot); src: local(Open Sans), url('b.eot?#x') format('embedded-opentype'),
                  url(\"b.woff2\") format(\"woff2\") tech(variations), url(b.ttf);
             unicode-range: U+26, u+0-7F, U+4??",
        )
        .expect("a font");
        assert_eq!(&*face.family, "open sans");
        assert_eq!((face.weight, face.italic), ([300.0, 800.0], true));
        assert_eq!(
            face.sources,
            [
                FontSource::Local("Open Sans".into()),
                FontSource::Url("b.woff2".into()),
                FontSource::Url("b.ttf".into())
            ]
        );
        assert_eq!(face.letters, [(0x26, 0x26), (0, 0x7f), (0x400, 0x4ff)]);
        assert!(face.is_for('a') && !face.is_for('é'));
        assert_eq!(FontFace::parse("font-family: x"), None);
        assert_eq!(FontFace::parse("src: url(x)"), None);
    }
}
