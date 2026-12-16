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
use crate::lexer::{End, Lexer};
use crate::props::{Name, Prop, lookup};
use crate::selector::{Selector, parse_list, top_level};
use crate::shadow::{HOST, Tree};
use crate::shorthand;
use crate::tokens::{Tok, tokenize};
use crate::values::{Input, Value, Wide, block_len};
use crate::vars::{self, Pending, Var};
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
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
    /// The cascade layer the rule is in, by its full dotted name, like
    /// `base.reset`; `None` outside every `@layer`.
    pub layer: Option<Arc<str>>,
}

/// A rule's declarations and custom properties, read the first time an
/// element matches the rule. Most rules a page ships never match
/// anything on it, so, as in Chrome, their blocks are only passed over
/// until then.
pub(crate) struct Decls {
    /// The text of the sheet's style blocks, shared by all its rules.
    text: Arc<str>,
    /// Where this rule's block is in `text`.
    range: Range<usize>,
    read: OnceLock<Read>,
}

/// A rule's declarations and its custom properties, once read.
type Read = (Box<[Decl]>, Box<[Var]>);

impl Decls {
    /// The declarations, read now if this is the first time.
    pub(crate) fn get(&self) -> &[Decl] {
        &self.both().0
    }

    /// The custom properties, like `--gap: 4px`.
    pub(crate) fn vars(&self) -> &[Var] {
        &self.both().1
    }

    fn both(&self) -> &Read {
        self.read.get_or_init(|| {
            let (decls, vars) = declarations_and_vars(&tokenize(&self.text[self.range.clone()]));
            (decls.into(), vars.into())
        })
    }
}

/// A style sheet, read and ready to match.
#[derive(Clone)]
pub struct Sheet {
    pub(crate) rules: Vec<Rule>,
    pub(crate) keyframes: Vec<Arc<anim::Rule>>,
    /// Every layer name, in the order the sheet first names it. That
    /// order decides which layer wins.
    pub(crate) layers: Vec<Arc<str>>,
    /// The tree of the page the sheet styles.
    pub(crate) tree: Tree,
}

impl Sheet {
    /// Reads `css`. Rules inside `@media` blocks are kept only if the
    /// media query holds for a window `width` pixels wide.
    pub fn parse(css: &str, width: f32) -> Sheet {
        Sheet::parse_in(css, width, Tree::Document)
    }

    /// Reads `css` as a sheet for one `tree` of the page. A shadow tree's
    /// sheet is a layer of its own below every layer of the page, since
    /// the page's rules win on a host.
    pub(crate) fn parse_in(css: &str, width: f32, tree: Tree) -> Sheet {
        let layer: Option<Arc<str>> = match &tree {
            Tree::Shadow(id) => Some(format!("\u{1}{id}").into()),
            _ => None,
        };
        let mut reader = Reader {
            css,
            width,
            text: String::new(),
            found: Vec::new(),
            sheet: Sheet {
                rules: Vec::new(),
                keyframes: Vec::new(),
                layers: layer.iter().cloned().collect(),
                tree,
            },
        };
        reader.rules(&mut Lexer::new(css), false, layer.as_ref());
        // Only the style blocks are kept, not the selectors, comments,
        // fonts or skipped rules around them.
        let text: Arc<str> = reader.text.into();
        let mut sheet = reader.sheet;
        sheet.rules = reader
            .found
            .into_iter()
            .map(|(selectors, range, layer)| Rule {
                selectors,
                decls: Arc::new(Decls {
                    text: text.clone(),
                    range,
                    read: OnceLock::new(),
                }),
                layer,
            })
            .collect();
        sheet
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }
}

/// A style rule found while reading: its selectors, where its block is
/// in the kept text, and its layer.
type Found = (Vec<Arc<Selector>>, Range<usize>, Option<Arc<str>>);

/// What reading a sheet gathers before its rules are made.
struct Reader<'a> {
    css: &'a str,
    width: f32,
    /// The style blocks' text, one after another.
    text: String,
    /// The style rules found so far.
    found: Vec<Found>,
    /// The sheet so far: its keyframes, layer names and tree.
    sheet: Sheet,
}

impl Reader<'_> {
    /// Reads rules until the end of the text, or until the `}` of the
    /// block they are in when `nested`. They go in `layer`.
    fn rules(&mut self, lexer: &mut Lexer, nested: bool, layer: Option<&Arc<str>>) {
        let mut prelude = Vec::new();
        loop {
            prelude.clear();
            let end = lexer.prelude(&mut prelude, nested);
            let block = end == End::Block;
            match prelude.first() {
                _ if !block && !matches!(prelude.first(), Some(Tok::AtKeyword(_))) => {
                    // A selector with no block.
                }
                Some(Tok::AtKeyword(name)) if name.eq_ignore_ascii_case("media") => {
                    if !block {
                    } else if media_matches(&prelude[1..], self.width) {
                        self.rules(lexer, true, layer);
                    } else {
                        lexer.pass_block();
                    }
                }
                Some(Tok::AtKeyword(name)) if name.eq_ignore_ascii_case("supports") => {
                    if !block {
                    } else if supports(Input::new(&prelude[1..])) {
                        self.rules(lexer, true, layer);
                    } else {
                        lexer.pass_block();
                    }
                }
                // `@layer a, b;` only names layers, fixing their order;
                // `@layer a { ... }` (or with no name) holds rules.
                Some(Tok::AtKeyword(name)) if name.eq_ignore_ascii_case("layer") => {
                    let mut names = layer_names(&prelude[1..]);
                    if block && names.is_empty() {
                        // Each nameless layer is its own, even across sheets.
                        static NAMELESS: AtomicUsize = AtomicUsize::new(0);
                        names.push(format!("\0{}", NAMELESS.fetch_add(1, Relaxed)));
                    }
                    let mut full_names = names.iter().map(|name| -> Arc<str> {
                        match layer {
                            Some(outer) => format!("{outer}.{name}").into(),
                            None => name.as_str().into(),
                        }
                    });
                    if block {
                        let full = full_names.next();
                        if let Some(full) = &full
                            && !self.sheet.layers.contains(full)
                        {
                            self.sheet.layers.push(full.clone());
                        }
                        self.rules(lexer, true, full.as_ref());
                    } else {
                        for full in full_names {
                            if !self.sheet.layers.contains(&full) {
                                self.sheet.layers.push(full);
                            }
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
                        self.sheet.keyframes.push(Arc::new(rule));
                    }
                }
                Some(Tok::AtKeyword(_)) => {
                    if block {
                        lexer.pass_block();
                    }
                }
                _ => {
                    let start = lexer.at();
                    let body = &self.css[start..lexer.pass_block()];
                    self.style_rule(&prelude, body, layer);
                }
            }
            if matches!(end, End::Close | End::Eof) {
                return;
            }
        }
    }

    /// Keeps a style rule whose selectors read, with its block's text
    /// `body` set aside to read when the rule first matches.
    fn style_rule(&mut self, prelude: &[Tok], body: &str, layer: Option<&Arc<str>>) {
        let host;
        let prelude = match &self.sheet.tree {
            Tree::Shadow(id) => {
                host = host_to_attr(prelude, id);
                &host[..]
            }
            _ => prelude,
        };
        let Some(selectors) = parse_list(prelude) else {
            return;
        };
        let tree = &self.sheet.tree;
        let scoped = selectors.into_iter().map(|mut s| {
            s.scope(tree);
            Arc::new(s)
        });
        let at = self.text.len();
        self.text.push_str(body);
        self.found
            .push((scoped.collect(), at..self.text.len(), layer.cloned()));
    }
}

/// Writes `:host` as `[prism-host="id"]`, and `:host(x)` as `x` with
/// that test, so a shadow tree's sheet can style its host.
fn host_to_attr(toks: &[Tok], id: &str) -> Vec<Tok> {
    let attr = [
        Tok::Open('['),
        Tok::Ident(HOST.into()),
        Tok::Delim('='),
        Tok::Str(id.into()),
        Tok::Close,
    ];
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0;
    while let Some(tok) = toks.get(i) {
        match (tok, toks.get(i + 1)) {
            (Tok::Colon, Some(Tok::Ident(h))) if h.eq_ignore_ascii_case("host") => {
                out.extend(attr.iter().cloned());
                i += 2;
            }
            (Tok::Colon, Some(Tok::Function(h))) if h.eq_ignore_ascii_case("host") => {
                let len = block_len(&toks[i + 2..]);
                out.extend_from_slice(&toks[i + 2..i + 2 + len]);
                out.extend(attr.iter().cloned());
                i += 3 + len;
            }
            _ => {
                out.push(tok.clone());
                i += 1;
            }
        }
    }
    out
}

/// The names in an `@layer` prelude, like `a, b.c`.
fn layer_names(toks: &[Tok]) -> Vec<String> {
    let mut names = vec![String::new()];
    for t in toks {
        match t {
            Tok::Ident(part) => names.last_mut().unwrap().push_str(part),
            Tok::Delim('.') => names.last_mut().unwrap().push('.'),
            Tok::Comma => names.push(String::new()),
            _ => {}
        }
    }
    names.retain(|n| !n.is_empty());
    names
}

/// Reads declarations like `color: red; margin: 0 !important`, leaving
/// out custom properties.
pub(crate) fn declarations(toks: &[Tok]) -> Vec<Decl> {
    declarations_and_vars(toks).0
}

/// Reads declarations, with custom properties apart.
pub(crate) fn declarations_and_vars(toks: &[Tok]) -> (Vec<Decl>, Vec<Var>) {
    let mut out = (Vec::new(), Vec::new());
    let mut rest = toks;
    while !rest.is_empty() {
        let end = top_level(rest, |t| matches!(t, Tok::Semicolon));
        declaration(&rest[..end], &mut out.0, &mut out.1);
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
    out
}

fn declaration(toks: &[Tok], out: &mut Vec<Decl>, vars_out: &mut Vec<Var>) {
    let mut input = Input::new(toks);
    let (Some(Tok::Ident(name)), Some(Tok::Colon)) = (input.next(), input.next()) else {
        return;
    };
    if let Some(custom) = vars::custom_name(name) {
        let (toks, important) = strip_important(input.rest());
        let solid = |t: &Tok| *t != Tok::Space;
        let from = toks.iter().position(solid).unwrap_or(toks.len());
        let to = toks.iter().rposition(solid).map_or(from, |i| i + 1);
        vars_out.push(Var {
            name: custom.into(),
            toks: toks[from..to].into(),
            important,
        });
        return;
    }
    let Some(name) = lookup(&name.to_ascii_lowercase()) else {
        return;
    };
    let (toks, important) = strip_important(input.rest());
    let decl = |prop, value| Decl {
        prop,
        value,
        important,
    };
    // A value with `var()` is read later, for each element.
    if vars::has_var(toks) {
        let pending = |short| {
            Value::Pending(Arc::new(Pending {
                toks: toks.into(),
                short,
                text: vars::to_css(toks).into(),
            }))
        };
        match name {
            Name::Long(prop) => out.push(decl(prop, pending(None))),
            Name::Short(sh) => out.extend(
                (0..sh.longhands.len())
                    .map(|i| decl(sh.longhands[i], pending(Some((sh, i as u8))))),
            ),
        }
        return;
    }
    let mut value = Input::new(toks);
    let wide = wide_keyword(&mut value);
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

/// `inherit`, `initial` or `unset`, if that is the whole value.
fn wide_keyword(value: &mut Input) -> Option<Value> {
    value
        .attempt(|v| {
            let w = v.try_keyword(&["inherit", "initial", "unset"])?;
            v.at_end().then_some(w)
        })
        .map(|w| Value::Wide([Wide::Inherit, Wide::Initial, Wide::Unset][w as usize]))
}

/// Reads a [`Pending`] value for `prop` once its `var()`s are swapped
/// out for `toks`. `None` makes the property act as `unset`.
pub(crate) fn read_pending(prop: Prop, p: &Pending, toks: &[Tok]) -> Option<Value> {
    let mut input = Input::new(toks);
    if let Some(w) = wide_keyword(&mut input) {
        return Some(w);
    }
    match p.short {
        None => prop.info().ty.parse(&mut input).filter(|_| input.at_end()),
        Some((sh, i)) => shorthand::expand(sh, &mut input)?
            .into_iter()
            .nth(i as usize),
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

/// Whether an `@supports` condition holds: `(prop: value)` holds when
/// PRISM reads that declaration, `selector(...)` when it reads that
/// selector, joined with `not`, `and` and `or`.
fn supports(mut input: Input) -> bool {
    if input.try_keyword(&["not"]).is_some() {
        return !supports_one(&mut input);
    }
    let mut holds = supports_one(&mut input);
    while let Some(op) = input.try_keyword(&["and", "or"]) {
        let next = supports_one(&mut input);
        holds = if op == 0 {
            holds && next
        } else {
            holds || next
        };
    }
    holds && input.at_end()
}

/// One `(...)` or `selector(...)` of an `@supports` condition.
fn supports_one(input: &mut Input) -> bool {
    match input.next() {
        Some(Tok::Open('(')) => {
            let inner = input.block();
            let toks = inner.rest();
            // A nested condition, like `((a: b) or (c: d))`, or one test.
            if matches!(Input::new(toks).peek(), Some(Tok::Open('(')))
                || Input::new(toks).try_keyword(&["not"]).is_some()
            {
                return supports(Input::new(toks));
            }
            let (decls, vars) = declarations_and_vars(toks);
            !decls.is_empty() || !vars.is_empty()
        }
        Some(Tok::Function(name)) if name.eq_ignore_ascii_case("selector") => {
            parse_list(input.block().rest()).is_some()
        }
        Some(Tok::Function(_)) => {
            input.block();
            false
        }
        _ => false,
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
    // Features joined by `and`, or by `or` when there is no media type.
    let no_type = !need_and;
    let mut or = false;
    while !input.at_end() {
        if need_and {
            match input.try_keyword(&["and", "or"]) {
                Some(0) if !or => {}
                Some(1) if no_type => or = true,
                _ => return false,
            }
        }
        let first = !need_and;
        need_and = true;
        let Some(Tok::Open('(')) = input.next() else {
            return false;
        };
        let this = feature(input.block(), width);
        holds = if or && !first {
            holds || this
        } else {
            holds && this
        };
    }
    holds != not
}

/// One `(name: value)` or `(width >= 600px)` test. PRISM knows the
/// window's width, and answers the common yes-or-no features the way a
/// desktop browser in light mode would.
fn feature(mut input: Input, width: f32) -> bool {
    // Features that are the same on every desktop PRISM runs on.
    const FIXED: &[(&str, &str)] = &[
        ("prefers-color-scheme", "light"),
        ("prefers-reduced-motion", "no-preference"),
        ("prefers-contrast", "no-preference"),
        ("hover", "hover"),
        ("any-hover", "hover"),
        ("pointer", "fine"),
        ("any-pointer", "fine"),
        ("orientation", "landscape"),
        ("scripting", "enabled"),
    ];
    if let Some(Tok::Ident(name)) = input.peek()
        && let Some(&(_, want)) = FIXED.iter().find(|f| f.0.eq_ignore_ascii_case(name))
    {
        input.next();
        return match (input.next(), input.next()) {
            (Some(Tok::Colon), Some(Tok::Ident(v))) => {
                v.eq_ignore_ascii_case(want) && input.at_end()
            }
            (None, None) => true, // `(hover)` alone asks whether it is not `none`.
            _ => false,
        };
    }
    if let Some(i) = input.try_keyword(&["min-width", "max-width", "width"]) {
        if input.peek() != Some(&Tok::Colon) {
            // Range syntax: `(width >= 600px)`.
            return i == 2 && range(&mut input, width);
        }
        input.next();
        let Some(px) = input.attempt(px) else {
            return false;
        };
        return input.at_end()
            && match i {
                0 => width >= px,
                1 => width <= px,
                _ => width == px,
            };
    }
    // `(600px <= width)` or `(400px < width < 900px)`.
    let Some(px) = input.attempt(px) else {
        return false;
    };
    let Some(op) = operator(&mut input) else {
        return false;
    };
    if input.try_keyword(&["width"]).is_none() || !compare(px, op, width) {
        return false;
    }
    input.at_end() || range(&mut input, width)
}

/// After `width`: `>= 600px` or the like.
fn range(input: &mut Input, width: f32) -> bool {
    let Some(op) = operator(input) else {
        return false;
    };
    let Some(px) = input.attempt(px) else {
        return false;
    };
    input.at_end() && compare(width, op, px)
}

/// `<`, `<=`, `>`, `>=` or `=`, as a pair of what it allows: (less, equal, more).
fn operator(input: &mut Input) -> Option<(bool, bool, bool)> {
    let Some(Tok::Delim(c)) = input.next() else {
        return None;
    };
    let eq = input
        .attempt(|i| matches!(i.next(), Some(Tok::Delim('='))).then_some(()))
        .is_some();
    match c {
        '<' => Some((true, eq, false)),
        '>' => Some((false, eq, true)),
        '=' => Some((false, true, false)),
        _ => None,
    }
}

fn compare(a: f32, (less, equal, more): (bool, bool, bool), b: f32) -> bool {
    (less && a < b) || (equal && a == b) || (more && a > b)
}

/// A length in a media query, in pixels. `em` and `rem` are 16px here,
/// and `calc()` may add, take away, multiply and divide them.
fn px(input: &mut Input) -> Option<f32> {
    match input.next()? {
        Tok::Dimension { value, unit } => match &**unit {
            u if u.eq_ignore_ascii_case("px") => Some(*value),
            u if u.eq_ignore_ascii_case("em") || u.eq_ignore_ascii_case("rem") => {
                Some(value * 16.0)
            }
            _ => None,
        },
        Tok::Number { value, .. } => Some(*value),
        Tok::Function(f) if f.eq_ignore_ascii_case("calc") => sum(&mut input.block()),
        Tok::Open('(') => sum(&mut input.block()),
        _ => None,
    }
}

/// Terms joined by `+` and `-`, in a media query's `calc()`.
fn sum(input: &mut Input) -> Option<f32> {
    let mut total = product(input)?;
    while let Some(Tok::Delim(c @ ('+' | '-'))) = input.peek() {
        input.next();
        let next = product(input)?;
        total = if *c == '+' {
            total + next
        } else {
            total - next
        };
    }
    input.at_end().then_some(total)
}

/// Lengths and numbers joined by `*` and `/`.
fn product(input: &mut Input) -> Option<f32> {
    let mut total = px(input)?;
    while let Some(Tok::Delim(c @ ('*' | '/'))) = input.peek() {
        input.next();
        let next = px(input)?;
        total = if *c == '*' {
            total * next
        } else {
            total / next
        };
    }
    Some(total)
}

/// The declarations of a `style=""` attribute or a CSSOM-like block,
/// with a way to read them back as text.
pub struct Declarations(pub(crate) Vec<Decl>, pub(crate) Vec<Var>);

impl Declarations {
    pub fn parse(text: &str) -> Declarations {
        let (decls, vars) = declarations_and_vars(&tokenize(text));
        Declarations(decls, vars)
    }

    /// A property's value as CSS text, like `getPropertyValue` in a
    /// browser: empty if it is not set, or if a shorthand cannot say it.
    pub fn value(&self, name: &str) -> String {
        if let Some(name) = vars::custom_name(name) {
            let set = self.1.iter().rev().find(|v| &*v.name == name);
            return set.map_or(String::new(), |v| vars::to_css(&v.toks));
        }
        let last = |prop: Prop| self.0.iter().rev().find(|d| d.prop == prop);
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
                // A shorthand with `var()` reads back as written.
                if let Value::Pending(p) = values[0] {
                    return p.text.to_string();
                }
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
