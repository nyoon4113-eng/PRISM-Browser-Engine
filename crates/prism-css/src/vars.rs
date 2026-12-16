// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Custom properties (`--name: value`) and `var()`.
//!
//! A custom property holds any tokens at all and is inherited, like
//! `color`. A declaration that uses `var()` cannot be read when the sheet
//! is read, because the value depends on the element: it is kept as
//! tokens ([`Pending`]) and read when the element's style is computed,
//! after the `var()`s are swapped for their values. If that fails, the
//! property acts as if it were `unset`, as CSS says.

use crate::props::Shorthand;
use crate::tokens::Tok;
use prism_core::{Fx, Map};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// A custom property's value: its tokens, shared rather than copied.
type Toks = Arc<[Tok]>;
/// Custom properties by name.
type Table = Map<Arc<str>, Toks>;
/// Looks up a custom property by name, at a given depth of `var()`s.
type Lookup<'a> = dyn Fn(&str, usize) -> Option<Toks> + 'a;

/// How deep `var()`s may nest inside each other's values. Deeper (or a
/// loop, like `--a: var(--b); --b: var(--a)`) makes the value invalid.
const MAX_DEPTH: usize = 32;

/// A custom property declaration, like `--gap: 4px`.
#[derive(Debug, Clone)]
pub(crate) struct Var {
    pub name: Arc<str>,
    pub toks: Arc<[Tok]>,
    pub important: bool,
}

/// A declaration that uses `var()`, kept until an element's custom
/// properties are known. For a shorthand, each longhand gets one, with
/// its place among the shorthand's longhands.
pub struct Pending {
    pub(crate) toks: Arc<[Tok]>,
    pub(crate) short: Option<(&'static Shorthand, u8)>,
    pub(crate) text: Box<str>,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pending({:?})", self.text)
    }
}

impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text && self.short.map(|s| s.1) == other.short.map(|s| s.1)
    }
}

impl Hash for Pending {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.text.hash(h);
    }
}

/// An element's custom properties, with their `var()`s already swapped
/// out. Shared with the parent until the element sets one of its own.
#[derive(Debug, Clone, Default)]
pub(crate) struct Vars(pub Option<Arc<Shared>>);

/// An element's own custom properties on top of its parent's, and a
/// fingerprint of them all: the sum of one hash per property. Pages like
/// GitHub's set thousands at the root, so a child keeps only what it
/// changes (`None` for one it unsets) and points up to its parent's,
/// instead of copying them all, and two lists are first told apart by
/// their fingerprints. A child's fingerprint is its parent's with the
/// changed properties taken out and put back in.
#[derive(Debug)]
pub(crate) struct Shared {
    own: Map<Arc<str>, Option<Toks>>,
    up: Option<Arc<Shared>>,
    print: u64,
    /// How many lists, this one included, a look-up may walk through.
    depth: u8,
}

/// Past this many levels, a new list folds the small ones above it into
/// one, so a look-up never walks far.
const MAX_LEVELS: u8 = 24;

/// A list with more properties than this (like a page's `:root`) is
/// never folded into another: it stays shared by everything below it.
const BIG: usize = 64;

impl Shared {
    fn get(&self, name: &str) -> Option<&Toks> {
        let mut at = self;
        loop {
            if let Some(found) = at.own.get(name) {
                return found.as_ref();
            }
            at = at.up.as_deref()?;
        }
    }

    /// Every property, flattened into one table.
    fn flat(&self) -> Table {
        let mut out = self.up.as_ref().map(|u| u.flat()).unwrap_or_default();
        for (name, toks) in &self.own {
            match toks {
                Some(t) => out.insert(name.clone(), t.clone()),
                None => out.remove(name),
            };
        }
        out
    }

    /// Whether both were built the same way from equal parts: a quick
    /// check that is enough, but not needed, for equal lists.
    fn built_alike(&self, other: &Shared) -> bool {
        std::ptr::eq(self, other)
            || (self.print == other.print
                && self.own == other.own
                && match (&self.up, &other.up) {
                    (Some(a), Some(b)) => a.built_alike(b),
                    (a, b) => a.is_none() && b.is_none(),
                })
    }

    /// A new level `own` on top of `up`. When the chain gets long, the
    /// small levels above the nearest big one are folded into `own`.
    fn on_top(own: Map<Arc<str>, Option<Toks>>, up: &Arc<Shared>, print: u64) -> Shared {
        if up.depth < MAX_LEVELS {
            return Shared {
                own,
                up: Some(up.clone()),
                print,
                depth: up.depth + 1,
            };
        }
        let mut small = Vec::new();
        let mut base = up;
        while base.own.len() <= BIG {
            small.push(base);
            match &base.up {
                Some(next) => base = next,
                None => break,
            }
        }
        let mut merged: Map<Arc<str>, Option<Toks>> = Map::default();
        let base = if base.own.len() <= BIG && base.up.is_none() {
            None
        } else {
            Some(base.clone())
        };
        for level in small.iter().rev() {
            merged.extend(level.own.iter().map(|(n, t)| (n.clone(), t.clone())));
        }
        merged.extend(own);
        let depth = base.as_ref().map_or(1, |b| b.depth + 1);
        Shared {
            own: merged,
            up: base,
            print,
            depth,
        }
    }
}

impl PartialEq for Vars {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.print == b.print && (a.built_alike(b) || a.flat() == b.flat()),
            (a, b) => a.is_none() && b.is_none(),
        }
    }
}

// Tokens never hold NaN (the tokenizer reads only finite numbers).
impl Eq for Vars {}

impl Vars {
    pub fn get(&self, name: &str) -> Option<&Arc<[Tok]>> {
        self.0.as_ref()?.get(name)
    }

    /// The fingerprint of the list (0 for none), which equal lists share.
    pub fn print(&self) -> u64 {
        self.0.as_ref().map_or(0, |s| s.print)
    }

    /// The element's custom properties: the parent's, with `declared`
    /// (in cascade order, later ones win) on top.
    pub fn with(parent: &Vars, declared: &[&Var]) -> Vars {
        if declared.is_empty() {
            return parent.clone();
        }
        // Raw values first, so a declaration can use another one set on
        // the same element, whatever their order.
        let mut raw: Table = Map::default();
        for v in declared {
            raw.insert(v.name.clone(), v.toks.clone());
        }
        let mut own: Map<Arc<str>, Option<Toks>> = Map::default();
        let mut print = parent.print();
        for name in raw.keys() {
            // Invalid at computed-value time: the property is unset,
            // which for a custom property means it is not there.
            let new = resolve(name, &raw, parent, 0);
            if let Some(old) = parent.get(name) {
                print = print.wrapping_sub(entry_print(name, old));
            }
            if let Some(t) = &new {
                print = print.wrapping_add(entry_print(name, t));
            }
            own.insert(name.clone(), new);
        }
        let shared = match &parent.0 {
            Some(up) => Shared::on_top(own, up, print),
            None => Shared {
                own,
                up: None,
                print,
                depth: 1,
            },
        };
        Vars(Some(Arc::new(shared)))
    }
}

/// One entry's share of a table's fingerprint. Equal tokens give equal
/// hashes (both zeros count as one).
fn entry_print(name: &str, toks: &[Tok]) -> u64 {
    let mut h = Fx::default();
    name.hash(&mut h);
    let num = |v: f32| if v == 0.0 { 0 } else { v.to_bits() };
    for t in toks {
        std::mem::discriminant(t).hash(&mut h);
        match t {
            Tok::Ident(s) | Tok::Function(s) | Tok::AtKeyword(s) | Tok::Str(s) | Tok::Url(s) => {
                s.hash(&mut h)
            }
            Tok::Hash { name, id } => (&**name, id).hash(&mut h),
            Tok::Number { value, int } => (num(*value), int).hash(&mut h),
            Tok::Percent(v) => num(*v).hash(&mut h),
            Tok::Dimension { value, unit } => (num(*value), &**unit).hash(&mut h),
            Tok::Delim(c) | Tok::Match(c) | Tok::Open(c) => c.hash(&mut h),
            _ => {}
        }
    }
    h.finish()
}

/// The value of custom property `name` on an element whose own raw
/// declarations are `raw` and whose parent's resolved ones are `parent`.
fn resolve(name: &str, raw: &Table, parent: &Vars, depth: usize) -> Option<Arc<[Tok]>> {
    match raw.get(name) {
        // The keywords every property takes. `initial` leaves a custom
        // property with no value, so `var()`s of it take their fallback:
        // pages (MDN's among them) switch light and dark colors with it.
        Some(toks) if keyword(toks, "initial") => None,
        Some(toks)
            if ["inherit", "unset", "revert", "revert-layer"]
                .iter()
                .any(|k| keyword(toks, k)) =>
        {
            parent.get(name).cloned()
        }
        Some(toks) if has_var(toks) => {
            let look = |n: &str, d: usize| resolve(n, raw, parent, d);
            substitute_with(toks, &look, depth + 1).map(Into::into)
        }
        Some(toks) => Some(toks.clone()),
        None => parent.get(name).cloned(),
    }
}

/// Whether `toks` are just the keyword `word`.
fn keyword(toks: &[Tok], word: &str) -> bool {
    matches!(toks, [Tok::Ident(k)] if k.eq_ignore_ascii_case(word))
}

/// Whether `toks` use `var()` anywhere.
pub(crate) fn has_var(toks: &[Tok]) -> bool {
    toks.iter()
        .any(|t| matches!(t, Tok::Function(f) if f.eq_ignore_ascii_case("var")))
}

/// `toks` with every `var()` swapped for its value in `vars`, or for its
/// fallback. `None` if one has neither.
pub(crate) fn substitute(toks: &[Tok], vars: &Vars) -> Option<Vec<Tok>> {
    substitute_with(toks, &|n: &str, _| vars.get(n).cloned(), 0)
}

fn substitute_with(toks: &[Tok], look: &Lookup, depth: usize) -> Option<Vec<Tok>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            Tok::Function(f) if f.eq_ignore_ascii_case("var") => {
                let len = inside_len(&toks[i + 1..]);
                let args = &toks[i + 1..i + 1 + len];
                out.extend(one_var(args, look, depth)?);
                i += len + 2;
            }
            t => {
                out.push(t.clone());
                i += 1;
            }
        }
    }
    Some(out)
}

/// The value of one `var(--name[, fallback])`, given what is between its
/// brackets.
fn one_var(args: &[Tok], look: &Lookup, depth: usize) -> Option<Vec<Tok>> {
    let mut rest = args.iter().skip_while(|t| **t == Tok::Space);
    let Some(Tok::Ident(name)) = rest.next() else {
        return None;
    };
    if !name.starts_with("--") {
        return None;
    }
    // A custom property's own `var()`s were swapped out when it was
    // worked out; only a fallback may still hold some.
    if let Some(value) = look(name, depth) {
        return Some(value.to_vec());
    }
    let at = args.iter().position(|t| *t == Tok::Comma)?;
    substitute_with(&args[at + 1..], look, depth + 1)
}

/// How many tokens are inside a block that has just opened, up to (not
/// counting) its [`Tok::Close`].
fn inside_len(toks: &[Tok]) -> usize {
    let mut depth = 0usize;
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::Function(_) | Tok::Open(_) => depth += 1,
            Tok::Close if depth == 0 => return i,
            Tok::Close => depth -= 1,
            _ => {}
        }
    }
    toks.len()
}

/// Tokens written back as CSS text, for reading a declaration back.
pub(crate) fn to_css(toks: &[Tok]) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let mut closes = Vec::new();
    for t in toks {
        match t {
            Tok::Function(_) | Tok::Open('(') => closes.push(')'),
            Tok::Open('[') => closes.push(']'),
            Tok::Open(_) => closes.push('}'),
            _ => {}
        }
        let _ = match t {
            Tok::Ident(x) => write!(s, "{x}"),
            Tok::Function(x) => write!(s, "{x}("),
            Tok::AtKeyword(x) => write!(s, "@{x}"),
            Tok::Hash { name, .. } => write!(s, "#{name}"),
            Tok::Str(x) => write!(s, "{x:?}"),
            Tok::Url(x) => write!(s, "url({x})"),
            Tok::Number { value, .. } => write!(s, "{value}"),
            Tok::Percent(v) => write!(s, "{v}%"),
            Tok::Dimension { value, unit } => write!(s, "{value}{unit}"),
            Tok::Delim(c) => write!(s, "{c}"),
            Tok::Colon => write!(s, ":"),
            Tok::Semicolon => write!(s, ";"),
            Tok::Comma => write!(s, ","),
            Tok::Match(c) => write!(s, "{c}="),
            Tok::Space => write!(s, " "),
            Tok::Open(c) => write!(s, "{c}"),
            Tok::Close => write!(s, "{}", closes.pop().unwrap_or(')')),
            Tok::Bad => Ok(()),
        };
    }
    s.trim().to_owned()
}

/// A custom property's name, if `name` is one (`--` and at least one more
/// character).
pub(crate) fn custom_name(name: &str) -> Option<&str> {
    (name.len() > 2 && name.starts_with("--")).then_some(name)
}
