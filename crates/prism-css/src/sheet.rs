// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Style sheets: rules, declarations, `@media`, `@supports`, `@layer`
//! and `@keyframes`.
//!
//! A sheet is a list of rules like `p.note { color: red }`. Each rule has
//! selectors (before the `{`) and declarations (inside it). Anything PRISM
//! cannot read is skipped, one rule or one declaration at a time, the way
//! CSS asks: a typo spoils only the part it is in.

use crate::anim;
use crate::face::FontFace;
use crate::lexer::{End, Lexer};
use crate::media::{self, Window};
use crate::props::{Name, Prop, lookup};
use crate::selector::{Selector, parse_list, top_level};
use crate::shorthand;
use crate::tokens::{Tok, tokenize};
use crate::values::{Input, Value, Wide, block_len};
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
    /// The `@layer` it is in, as a place in [`Sheet::layers`], or
    /// [`UNLAYERED`].
    pub layer: u32,
    /// The `@container` condition it is under, if any.
    pub container: Option<Arc<Query>>,
}

/// An `@container` condition: the name of the container it asks about,
/// if it names one, the condition, and the `@container` it is inside.
#[derive(Debug)]
pub(crate) struct Query {
    pub name: Option<Box<str>>,
    pub cond: Vec<Tok>,
    pub outer: Option<Arc<Query>>,
}

impl Query {
    /// Reads `[name] condition`; `None` if it is not one.
    fn read(prelude: &[Tok], outer: Option<Arc<Query>>) -> Option<Query> {
        let mut toks = prelude.iter().skip_while(|t| **t == Tok::Space).peekable();
        let name = match toks.peek() {
            Some(Tok::Ident(w)) if !w.eq_ignore_ascii_case("not") => {
                let name = w.to_string().into_boxed_str();
                toks.next();
                Some(name)
            }
            _ => None,
        };
        let cond: Vec<Tok> = toks.cloned().collect();
        (name.is_some() || cond.iter().any(|t| *t != Tok::Space)).then_some(Query {
            name,
            cond,
            outer,
        })
    }
}

/// The layer of a rule outside every `@layer` block.
pub(crate) const UNLAYERED: u32 = u32::MAX;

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

    /// Whether it may say how a shape is painted.
    pub(crate) fn paints(&self) -> bool {
        let text = &self.text[self.range.clone()];
        ["fill", "stroke", "stop-"].iter().any(|w| text.contains(w))
    }

    /// The names and values as they are written.
    pub(crate) fn written(&self) -> impl Iterator<Item = (&str, &str)> {
        let text = &self.text[self.range.clone()];
        text.split(';').filter_map(|d| {
            let (name, value) = d.split_once(':')?;
            let value = value.trim().trim_end_matches("!important").trim_end();
            Some((name.trim(), value))
        })
    }
}

/// A style sheet, read and ready to match.
#[derive(Clone)]
pub struct Sheet {
    /// Shared, so a sheet kept for the next page costs no second copy.
    pub(crate) rules: Arc<[Rule]>,
    pub(crate) keyframes: Vec<Arc<anim::Rule>>,
    pub(crate) faces: Vec<Arc<FontFace>>,
    /// The custom properties its `@property` rules register: name,
    /// initial value, whether inherited.
    pub(crate) properties: Vec<Registration>,
    /// The full names of the sheet's layers (`a.b` for `b` inside `a`),
    /// each where it is first named, so in the order the cascade ranks
    /// them by (CSS Cascade 5, section 6.4).
    pub(crate) layers: Vec<Box<str>>,
    /// Whether the text has container units (`cqw` and the rest), whose
    /// lengths need the sizes layout gives containers.
    pub(crate) container_units: bool,
}

/// Whether `css` has a number with a container unit, like `100cqw`.
fn has_container_units(css: &str) -> bool {
    let bytes = css.as_bytes();
    let mut from = 0;
    while let Some(at) = css[from..].find("cq").map(|i| from + i) {
        from = at + 2;
        let after = bytes.get(at + 2).copied().unwrap_or(b' ');
        let unit = matches!(after.to_ascii_lowercase(), b'w' | b'h' | b'i' | b'b' | b'm');
        if unit && at > 0 && (bytes[at - 1].is_ascii_digit() || bytes[at - 1] == b'.') {
            return true;
        }
    }
    false
}

impl Sheet {
    /// Reads `css`. Rules inside `@media` blocks are kept only if the
    /// media query holds for a window `width` pixels wide and 800 tall.
    pub fn parse(css: &str, width: f32) -> Sheet {
        Sheet::parse_for(css, width, 800.0)
    }

    /// Reads `css` for a window `width` by `height` pixels.
    pub fn parse_for(css: &str, width: f32, height: f32) -> Sheet {
        let mut reader = Reader {
            css,
            window: Window { width, height },
            text: String::new(),
            found: Vec::new(),
            keyframes: Vec::new(),
            faces: Vec::new(),
            properties: Vec::new(),
            layers: Vec::new(),
            layer: UNLAYERED,
            container: None,
            parent: None,
        };
        reader.rules(&mut Lexer::new(css), false);
        // Only the style blocks are kept, not the selectors, comments,
        // fonts or skipped rules around them.
        let text: Arc<str> = reader.text.into();
        let rules = reader
            .found
            .into_iter()
            .map(|(selectors, range, layer, container)| Rule {
                selectors,
                decls: Arc::new(Decls {
                    text: text.clone(),
                    range,
                    read: OnceLock::new(),
                }),
                layer,
                container,
            });
        Sheet {
            rules: rules.collect(),
            keyframes: reader.keyframes,
            faces: reader.faces,
            properties: reader.properties,
            layers: reader.layers,
            container_units: has_container_units(css),
        }
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }
}

/// A style rule as reading finds it: its selectors, where its block is in
/// the text, its layer and its `@container` condition.
type Found = (Vec<Arc<Selector>>, Range<usize>, u32, Option<Arc<Query>>);

/// A custom property an `@property` rule registers: its name, its
/// initial value (if it gives one) and whether it is inherited.
pub(crate) type Registration = (Box<str>, Option<Arc<[Tok]>>, bool);

/// Reads `@property --name { syntax: ...; inherits: ...; initial-value:
/// ... }`. Without `syntax` and `inherits` the rule is no rule, as in
/// Chrome.
fn registration(prelude: &[Tok], body: &[Tok]) -> Option<Registration> {
    let mut names = prelude.iter().filter(|t| !matches!(t, Tok::Space));
    let (Some(Tok::Ident(name)), None) = (names.next(), names.next()) else {
        return None;
    };
    if !name.starts_with("--") {
        return None;
    }
    let (mut syntax, mut inherits, mut initial) = (false, None, None);
    let mut rest = body;
    while !rest.is_empty() {
        let end = top_level(rest, |t| matches!(t, Tok::Semicolon));
        let mut input = Input::new(&rest[..end]);
        if let (Some(Tok::Ident(what)), Some(Tok::Colon)) = (input.next(), input.next()) {
            let value = trim(input.rest());
            match &*what.to_ascii_lowercase() {
                "syntax" => syntax = true,
                "inherits" => {
                    inherits = match value {
                        [Tok::Ident(w)] if w.eq_ignore_ascii_case("true") => Some(true),
                        [Tok::Ident(w)] if w.eq_ignore_ascii_case("false") => Some(false),
                        _ => None,
                    }
                }
                "initial-value" if !value.is_empty() => initial = Some(value.into()),
                _ => {}
            }
        }
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
    Some((name.boxed(), initial, inherits.filter(|_| syntax)?))
}

/// The selectors of a rule nested in one with selectors `parent`: each
/// `&` becomes `:is(parent)`, and a selector with none is relative to
/// the parent, as if it began with `& ` (CSS Nesting, section 3).
fn nest(parent: &[Tok], child: &[Tok]) -> Vec<Tok> {
    let is = |out: &mut Vec<Tok>| {
        out.push(Tok::Colon);
        out.push(Tok::Function("is".into()));
        out.extend_from_slice(parent);
        out.push(Tok::Close);
    };
    let mut out = Vec::new();
    let mut rest = child;
    loop {
        let end = top_level(rest, |t| t == &Tok::Comma);
        let part = trim(&rest[..end]);
        if !out.is_empty() {
            out.push(Tok::Comma);
        }
        if part.contains(&Tok::Delim('&')) {
            for t in part {
                match t {
                    Tok::Delim('&') => is(&mut out),
                    t => out.push(t.clone()),
                }
            }
        } else {
            is(&mut out);
            out.push(Tok::Space);
            out.extend_from_slice(part);
        }
        if end == rest.len() {
            return out;
        }
        rest = &rest[end + 1..];
    }
}

/// What reading a sheet gathers before its rules are made.
struct Reader<'a> {
    css: &'a str,
    window: Window,
    /// The style blocks' text, one after another.
    text: String,
    /// Each style rule's selectors, where its block is in `text`, its
    /// layer and its `@container` condition.
    found: Vec<Found>,
    keyframes: Vec<Arc<anim::Rule>>,
    faces: Vec<Arc<FontFace>>,
    properties: Vec<Registration>,
    layers: Vec<Box<str>>,
    /// The layer of the block being read.
    layer: u32,
    /// The `@container` condition of the block being read.
    container: Option<Arc<Query>>,
    /// The selectors of the style rule whose block is being read, with
    /// the selectors of the rules it is nested in filled in.
    parent: Option<Vec<Tok>>,
}

impl Reader<'_> {
    /// Inside a style rule, an at-rule's block from `start` to just past
    /// its `}` at `end` holds declarations for that rule as well as rules:
    /// they become a rule of the parent's selectors.
    fn bare_decls(&mut self, start: usize, end: usize) {
        let Some(parent) = &self.parent else {
            return;
        };
        let Some(selectors) = parse_list(parent) else {
            return;
        };
        let at = self.text.len();
        self.text
            .push_str(&self.css[start..end.saturating_sub(1).max(start)]);
        let selectors = selectors.into_iter().map(Arc::new).collect();
        self.found.push((
            selectors,
            at..self.text.len(),
            self.layer,
            self.container.clone(),
        ));
    }

    /// Reads rules until the end of the text, or until the `}` of the
    /// block they are in when `nested`.
    fn rules(&mut self, lexer: &mut Lexer, nested: bool) {
        let mut prelude = Vec::new();
        loop {
            prelude.clear();
            let end = lexer.prelude(&mut prelude, nested);
            let block = end == End::Block;
            match prelude.first() {
                Some(Tok::AtKeyword(name))
                    if name.eq_ignore_ascii_case("media")
                        || name.eq_ignore_ascii_case("supports") =>
                {
                    let holds = match name.eq_ignore_ascii_case("media") {
                        true => media::media_matches(&prelude[1..], self.window),
                        false => media::supports(&prelude[1..]),
                    };
                    if !block {
                    } else if holds {
                        let start = lexer.at();
                        self.rules(lexer, true);
                        self.bare_decls(start, lexer.at());
                    } else {
                        lexer.pass_block();
                    }
                }
                Some(Tok::AtKeyword(name)) if name.eq_ignore_ascii_case("layer") => {
                    let names = layer_names(&prelude[1..]);
                    // `@layer x { ... }`, or with no name a layer of its
                    // own; `@layer a, b;` only names layers, to set their
                    // order.
                    let block_name = match names.as_slice() {
                        [] => Some(format!("\u{0}{}", self.found.len() + self.layers.len())),
                        [one] => one.clone(),
                        _ => None,
                    };
                    if !block {
                        for name in names.iter().flatten() {
                            self.name_layer(name);
                        }
                    } else if let Some(name) = block_name {
                        let outer = self.layer;
                        self.layer = self.name_layer(&name);
                        let start = lexer.at();
                        self.rules(lexer, true);
                        self.bare_decls(start, lexer.at());
                        self.layer = outer;
                    } else {
                        lexer.pass_block();
                    }
                }
                // Rules under `@container` are kept with their condition,
                // which is tested for each element once its containers'
                // sizes are known.
                Some(Tok::AtKeyword(name)) if name.eq_ignore_ascii_case("container") => {
                    let query = Query::read(&prelude[1..], self.container.clone());
                    match (block, query) {
                        (false, _) => {}
                        (true, Some(q)) => {
                            let outer = self.container.replace(Arc::new(q));
                            let start = lexer.at();
                            self.rules(lexer, true);
                            self.bare_decls(start, lexer.at());
                            self.container = outer;
                        }
                        (true, None) => {
                            lexer.pass_block();
                        }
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
                Some(Tok::AtKeyword(name)) if block && name.eq_ignore_ascii_case("font-face") => {
                    let start = lexer.at();
                    let body = &self.css[start..lexer.pass_block()];
                    self.faces.extend(FontFace::parse(body).map(Arc::new));
                }
                Some(Tok::AtKeyword(name)) if name.eq_ignore_ascii_case("property") => {
                    let mut body = Vec::new();
                    if block {
                        lexer.block(&mut body);
                    }
                    if let Some(found) = registration(&prelude[1..], &body) {
                        self.properties.push(found);
                    }
                }
                _ if !block => {} // An at-rule with no block, or a selector with none.
                Some(Tok::AtKeyword(_)) => {
                    lexer.pass_block();
                }
                _ => {
                    let start = lexer.at();
                    let block = &self.css[start..lexer.pass_block()];
                    // A rule nested in another has `&` for that rule's
                    // selectors, or stands for its descendants.
                    let nested_in = self.parent.as_ref().map(|p| nest(p, &prelude));
                    let toks = nested_in.as_deref().unwrap_or(&prelude);
                    if let Some(selectors) = parse_list(toks) {
                        let at = self.text.len();
                        self.text.push_str(block);
                        let selectors = selectors.into_iter().map(Arc::new).collect();
                        self.found.push((
                            selectors,
                            at..self.text.len(),
                            self.layer,
                            self.container.clone(),
                        ));
                        // Rules nested in this one (CSS Nesting).
                        if block.contains('{') {
                            let toks = nested_in.unwrap_or_else(|| prelude.clone());
                            let outer = self.parent.replace(toks);
                            self.rules(&mut Lexer::style_block(self.css, start), true);
                            self.parent = outer;
                        }
                    }
                }
            }
            if matches!(end, End::Close | End::Eof) {
                return;
            }
        }
    }

    /// The place of layer `name`, inside the layer being read, adding it
    /// (and the layers that hold it) if this is its first mention.
    fn name_layer(&mut self, name: &str) -> u32 {
        let full = match self.layer {
            UNLAYERED => name.to_owned(),
            outer => format!("{}.{name}", self.layers[outer as usize]),
        };
        // `a.b` names `a` too, which so comes first.
        let mut at = UNLAYERED;
        for i in full.match_indices('.').map(|(i, _)| i).chain([full.len()]) {
            let part = &full[..i];
            at = match self.layers.iter().position(|l| **l == *part) {
                Some(p) => p as u32,
                None => {
                    self.layers.push(part.into());
                    (self.layers.len() - 1) as u32
                }
            };
        }
        at
    }
}

/// The names in a `@layer` prelude, like `a, b.c`: `None` for one that is
/// not a dotted name.
fn layer_names(toks: &[Tok]) -> Vec<Option<String>> {
    let mut names = Vec::new();
    let mut rest = toks;
    while rest.iter().any(|t| *t != Tok::Space) {
        let end = top_level(rest, |t| matches!(t, Tok::Comma));
        let mut name = String::new();
        let mut good = true;
        for t in rest[..end].iter().filter(|t| **t != Tok::Space) {
            match t {
                Tok::Ident(part) if name.is_empty() || name.ends_with('.') => name.push_str(part),
                Tok::Delim('.') if !name.is_empty() && !name.ends_with('.') => name.push('.'),
                _ => good = false,
            }
        }
        names.push((good && !name.is_empty() && !name.ends_with('.')).then_some(name));
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
    names
}

/// Reads declarations like `color: red; margin: 0 !important`.
pub(crate) fn declarations(toks: &[Tok]) -> Vec<Decl> {
    let mut out = Vec::new();
    let mut rest = toks;
    while !rest.is_empty() {
        // A nested rule ends at its block's `}`, with no `;` after it.
        let end = top_level(rest, |t| matches!(t, Tok::Semicolon | Tok::Open('{')));
        if rest.get(end) == Some(&Tok::Open('{')) {
            let close = end + 1 + block_len(&rest[end + 1..]);
            rest = rest.get(close + 1..).unwrap_or(&[]);
            continue;
        }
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
    // `all`: one of the CSS-wide words for every property but `direction`
    // (CSS Cascade 4, section 3.2).
    if name.eq_ignore_ascii_case("all") {
        let mut value = Input::new(toks);
        let Some(w) = value.try_keyword(&Wide::WORDS).filter(|_| value.at_end()) else {
            return;
        };
        let w = Value::Wide(Wide::ALL[w as usize]);
        let props = Prop::ALL.into_iter().filter(|&p| p != Prop::Direction);
        out.extend(props.map(|p| decl(p, w.clone())));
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
            let w = v.try_keyword(&Wide::WORDS)?;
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

/// The declarations of a `style=""` attribute or a CSSOM-like block,
/// with a way to read them back as text.
pub struct Declarations(pub(crate) Vec<Decl>);

impl Declarations {
    pub fn parse(text: &str) -> Declarations {
        Declarations(declarations(&tokenize(text)))
    }

    /// Whether nothing in the text was a declaration PRISM knows.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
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
