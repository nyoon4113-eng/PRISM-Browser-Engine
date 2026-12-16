// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Style sheets: rules, declarations, `@media` and `@keyframes`.
//!
//! A sheet is a list of rules like `p.note { color: red }`. Each rule has
//! selectors (before the `{`) and declarations (inside it). Anything PRISM
//! cannot read is skipped, one rule or one declaration at a time, the way
//! CSS asks: a typo spoils only the part it is in.

use crate::anim;
use crate::lexer::{End, Lexer};
use crate::props::{Name, Prop, lookup};
use crate::selector::{Selector, parse_list, top_level};
use crate::shorthand;
use crate::tokens::{Tok, tokenize};
use crate::values::{Input, Value, Wide};
use crate::vars;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

/// One declaration, after shorthands are split: a longhand and its value.
#[derive(Debug, Clone)]
pub(crate) struct Decl {
    pub prop: Prop,
    pub value: Value,
    pub important: bool,
}

#[derive(Clone)]
pub(crate) struct Rule {
    /// Shared, so a copy of the sheet costs little.
    pub selectors: Vec<Arc<Selector>>,
    pub decls: Arc<Decls>,
}

/// A rule's declarations, read the first time an element matches the
/// rule. Most rules a page ships never match anything on it, so, as in
/// Chrome, their blocks are only passed over until then.
pub(crate) struct Decls {
    /// The text of the sheet's style blocks, shared by all its rules.
    text: Arc<str>,
    /// Where this rule's block is in `text`.
    range: Range<usize>,
    read: OnceLock<Box<[Decl]>>,
}

impl Decls {
    /// The declarations, read now if this is the first time.
    pub(crate) fn get(&self) -> &[Decl] {
        self.read
            .get_or_init(|| declarations(&tokenize(&self.text[self.range.clone()])).into())
    }
}

/// A style sheet, read and ready to match.
#[derive(Clone)]
pub struct Sheet {
    /// Shared, so a sheet kept for the next page costs no second copy.
    pub(crate) rules: Arc<[Rule]>,
    pub(crate) keyframes: Vec<Arc<anim::Rule>>,
}

impl Sheet {
    /// Reads `css`. Rules inside `@media` blocks are kept only if the
    /// media query holds for a window `width` pixels wide.
    pub fn parse(css: &str, width: f32) -> Sheet {
        let mut reader = Reader {
            css,
            width,
            text: String::new(),
            found: Vec::new(),
            keyframes: Vec::new(),
        };
        reader.rules(&mut Lexer::new(css), false);
        // Only the style blocks are kept, not the selectors, comments,
        // fonts or skipped rules around them.
        let text: Arc<str> = reader.text.into();
        let rules = reader.found.into_iter().map(|(selectors, range)| Rule {
            selectors,
            decls: Arc::new(Decls {
                text: text.clone(),
                range,
                read: OnceLock::new(),
            }),
        });
        Sheet {
            rules: rules.collect(),
            keyframes: reader.keyframes,
        }
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }
}

/// What reading a sheet gathers before its rules are made.
struct Reader<'a> {
    css: &'a str,
    width: f32,
    /// The style blocks' text, one after another.
    text: String,
    /// Each style rule's selectors and where its block is in `text`.
    found: Vec<(Vec<Arc<Selector>>, Range<usize>)>,
    keyframes: Vec<Arc<anim::Rule>>,
}

impl Reader<'_> {
    /// Reads rules until the end of the text, or until the `}` of the
    /// block they are in when `nested`.
    fn rules(&mut self, lexer: &mut Lexer, nested: bool) {
        let mut prelude = Vec::new();
        loop {
            prelude.clear();
            let end = lexer.prelude(&mut prelude, nested);
            let block = end == End::Block;
            match prelude.first() {
                Some(Tok::AtKeyword(name)) if name.eq_ignore_ascii_case("media") => {
                    if !block {
                    } else if media_matches(&prelude[1..], self.width) {
                        self.rules(lexer, true);
                    } else {
                        lexer.pass_block();
                    }
                }
                Some(Tok::AtKeyword(name))
                    if name.eq_ignore_ascii_case("keyframes")
                        || name.eq_ignore_ascii_case("-webkit-keyframes") =>
                {
                    let mut body = Vec::new();
                    if block {
                        lexer.block(&mut body);
                    }
                    if let Some(rule) = anim::rule(&prelude[1..], &body) {
                        self.keyframes.push(Arc::new(rule));
                    }
                }
                _ if !block => {} // An at-rule with no block, or a selector with none.
                Some(Tok::AtKeyword(_)) => {
                    lexer.pass_block();
                }
                _ => {
                    let start = lexer.at();
                    let block = &self.css[start..lexer.pass_block()];
                    if let Some(selectors) = parse_list(&prelude) {
                        let at = self.text.len();
                        self.text.push_str(block);
                        let selectors = selectors.into_iter().map(Arc::new).collect();
                        self.found.push((selectors, at..self.text.len()));
                    }
                }
            }
            if matches!(end, End::Close | End::Eof) {
                return;
            }
        }
    }
}

/// Reads declarations like `color: red; margin: 0 !important`.
pub(crate) fn declarations(toks: &[Tok]) -> Vec<Decl> {
    let mut out = Vec::new();
    let mut rest = toks;
    while !rest.is_empty() {
        let end = top_level(rest, |t| matches!(t, Tok::Semicolon));
        declaration(&rest[..end], &mut out);
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
    out
}

fn declaration(toks: &[Tok], out: &mut Vec<Decl>) {
    let mut input = Input::new(toks);
    let (Some(Tok::Ident(name)), Some(Tok::Colon)) = (input.next(), input.next()) else {
        return;
    };
    let (toks, important) = strip_important(input.rest());
    let decl = |prop, value| Decl {
        prop,
        value,
        important,
    };
    // A custom property: any tokens, kept for `var()` to fetch. It rides
    // in the list under the first property, which the cascade knows to
    // take aside.
    if name.starts_with("--") {
        let custom = vars::Custom {
            name: name.boxed(),
            toks: trim(toks).into(),
        };
        out.push(decl(Prop::ALL[0], Value::Custom(Arc::new(custom))));
        return;
    }
    let Some(name) = lookup(&name.to_ascii_lowercase()) else {
        return;
    };
    if vars::has_var(toks) {
        let toks: Arc<[Tok]> = trim(toks).into();
        let pending = |short| {
            Value::Pending(Arc::new(vars::Pending {
                toks: toks.clone(),
                short,
            }))
        };
        match name {
            Name::Long(prop) => out.push(decl(prop, pending(None))),
            Name::Short(sh) => out.extend(
                (0..)
                    .zip(sh.longhands)
                    .map(|(i, &p)| decl(p, pending(Some((sh, i))))),
            ),
        }
        return;
    }
    let mut value = Input::new(toks);
    let wide = value
        .attempt(|v| {
            let w = v.try_keyword(&["inherit", "initial", "unset"])?;
            v.at_end().then_some(w)
        })
        .map(|w| Value::Wide(Wide::ALL[w as usize]));
    match (name, wide) {
        (Name::Long(prop), Some(w)) => out.push(decl(prop, w)),
        (Name::Short(sh), Some(w)) => out.extend(sh.longhands.iter().map(|&p| decl(p, w.clone()))),
        (Name::Long(prop), None) => {
            if let Some(v) = prop.info().ty.parse(&mut value).filter(|_| value.at_end()) {
                out.push(decl(prop, v));
            }
        }
        (Name::Short(sh), None) => {
            if let Some(values) = shorthand::expand(sh, &mut value) {
                out.extend(
                    sh.longhands
                        .iter()
                        .copied()
                        .zip(values)
                        .map(|(p, v)| decl(p, v)),
                );
            }
        }
    }
}

/// The tokens without spaces at either end.
fn trim(toks: &[Tok]) -> &[Tok] {
    let start = toks
        .iter()
        .position(|t| *t != Tok::Space)
        .unwrap_or(toks.len());
    let end = toks
        .iter()
        .rposition(|t| *t != Tok::Space)
        .map_or(start, |e| e + 1);
    &toks[start..end]
}

impl Decl {
    /// Whether this is a `--name: value` declaration.
    pub(crate) fn is_custom(&self) -> bool {
        matches!(self.value, Value::Custom(_))
    }
}

/// Takes `!important` off the end of a value, if it is there.
fn strip_important(toks: &[Tok]) -> (&[Tok], bool) {
    let mut solid = toks
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, t)| **t != Tok::Space);
    match (solid.next(), solid.next()) {
        (Some((_, Tok::Ident(word))), Some((bang, Tok::Delim('!'))))
            if word.eq_ignore_ascii_case("important") =>
        {
            (&toks[..bang], true)
        }
        _ => (toks, false),
    }
}

/// Whether a media query list like `screen and (min-width: 600px), print`
/// holds. PRISM is always a screen; widths are compared with the window,
/// and other features are taken not to hold.
fn media_matches(toks: &[Tok], width: f32) -> bool {
    if toks.iter().all(|t| *t == Tok::Space) {
        return true;
    }
    let mut rest = toks;
    loop {
        let end = top_level(rest, |t| matches!(t, Tok::Comma));
        if media_query(&rest[..end], width) {
            return true;
        }
        match rest.get(end + 1..) {
            Some(more) => rest = more,
            None => return false,
        }
    }
}

/// Whether a `media=""` attribute's query list holds.
pub(crate) fn media_holds(text: &str, width: f32) -> bool {
    media_matches(&tokenize(text), width)
}

/// One query: `[not | only] type [and (feature)]...`, or features alone.
fn media_query(toks: &[Tok], width: f32) -> bool {
    let mut input = Input::new(toks);
    let not = input.try_keyword(&["not"]).is_some();
    input.try_keyword(&["only"]);
    let mut holds = true;
    let mut need_and = false;
    if let Some(Tok::Ident(_)) = input.peek() {
        holds = input.try_keyword(&["screen", "all"]).is_some();
        if !holds {
            input.next(); // Another media type, like `print`.
        }
        need_and = true;
    }
    while !input.at_end() {
        if need_and && input.try_keyword(&["and"]).is_none() {
            return false;
        }
        need_and = true;
        let Some(Tok::Open('(')) = input.next() else {
            return false;
        };
        holds &= feature(input.block(), width);
    }
    holds != not
}

/// One `(name: value)` test. Only widths are known.
fn feature(mut input: Input, width: f32) -> bool {
    let Some(i) = input.try_keyword(&["min-width", "max-width", "width"]) else {
        return false;
    };
    let px = match (input.next(), input.next()) {
        (Some(Tok::Colon), Some(Tok::Dimension { value, unit })) => match &**unit {
            u if u.eq_ignore_ascii_case("px") => *value,
            u if u.eq_ignore_ascii_case("em") || u.eq_ignore_ascii_case("rem") => value * 16.0,
            _ => return false,
        },
        (Some(Tok::Colon), Some(Tok::Number { value, .. })) if *value == 0.0 => 0.0,
        _ => return false,
    };
    input.at_end()
        && match i {
            0 => width >= px,
            1 => width <= px,
            _ => width == px,
        }
}

/// The declarations of a `style=""` attribute or a CSSOM-like block,
/// with a way to read them back as text.
pub struct Declarations(pub(crate) Vec<Decl>);

impl Declarations {
    pub fn parse(text: &str) -> Declarations {
        Declarations(declarations(&tokenize(text)))
    }

    /// A property's value as CSS text, like `getPropertyValue` in a
    /// browser: empty if it is not set, or if a shorthand cannot say it.
    pub fn value(&self, name: &str) -> String {
        let last = |prop: Prop| {
            self.0
                .iter()
                .rev()
                .find(|d| d.prop == prop && !d.is_custom())
        };
        match lookup(&name.to_ascii_lowercase()) {
            None => String::new(),
            Some(Name::Long(prop)) => {
                last(prop).map_or(String::new(), |d| prop.info().ty.to_css(&d.value))
            }
            Some(Name::Short(sh)) => {
                let Some(values) = sh
                    .longhands
                    .iter()
                    .map(|&p| last(p).map(|d| &d.value))
                    .collect::<Option<Vec<_>>>()
                else {
                    return String::new();
                };
                let wide = values
                    .iter()
                    .filter(|v| matches!(v, Value::Wide(_)))
                    .count();
                match wide {
                    0 => shorthand::serialize(sh, &values, false).unwrap_or_default(),
                    n if n == values.len() && values.iter().all(|v| *v == values[0]) => {
                        sh.longhands[0].info().ty.to_css(values[0])
                    }
                    _ => String::new(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declarations_are_read_on_first_use() {
        let css = "a, b { color: red; margin: 0 } @media (min-width: 9999px) { c { color: blue } }";
        let sheet = Sheet::parse(css, 800.0);
        assert_eq!(sheet.rules.len(), 1);
        let decls = &sheet.rules[0].decls;
        assert!(decls.read.get().is_none(), "read before any use");
        assert_eq!(&decls.text[decls.range.clone()], " color: red; margin: 0 ");
        assert_eq!(decls.get().len(), 5); // margin is four longhands
        assert!(decls.read.get().is_some());
    }
}
