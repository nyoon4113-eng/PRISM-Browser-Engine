// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Custom properties (`--name: value`) and `var()`.
//!
//! A custom property holds any tokens and is inherited. A value with
//! `var(--name, fallback)` in it can't be read until the element's custom
//! properties are known, so it is kept as tokens ([`Pending`]) and read
//! when the style is computed. If it still doesn't read then, the
//! property acts as if it said `unset`, as CSS asks.

use crate::props::{Prop, Shorthand};
use crate::shorthand;
use crate::tokens::Tok;
use crate::values::{Input, Value, block_len};
use std::sync::Arc;

/// How deep `var()`s may lead to other `var()`s; deeper is a loop.
const DEEPEST: u8 = 32;

/// A value with `var()` in it, as tokens. A shorthand's longhands each
/// keep the shorthand's tokens and which longhand they are.
pub struct Pending {
    pub(crate) toks: Arc<[Tok]>,
    pub(crate) short: Option<(&'static Shorthand, u8)>,
}

impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        let same_short = match (self.short, other.short) {
            (Some((a, i)), Some((b, j))) => std::ptr::eq(a, b) && i == j,
            (a, b) => a.is_none() && b.is_none(),
        };
        same_short && self.toks == other.toks
    }
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pending({:?})", self.toks)
    }
}

/// One `--name: value` declaration.
#[derive(Debug, PartialEq)]
pub struct Custom {
    pub(crate) name: Box<str>,
    pub(crate) toks: Arc<[Tok]>,
}

/// An element's custom properties, sorted by name, with every `var()`
/// in them already replaced. Names are shared, so a child that adds one
/// property copies its parent's list without copying every name. The
/// flag says whether one of them is registered as not inherited, so its
/// children must leave it out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Customs(Vec<(Arc<str>, Arc<[Tok]>)>, bool);

/// A registered property's initial value, if it has one, and whether it
/// is inherited.
type Registration = (Option<Arc<[Tok]>>, bool);

/// The custom properties `@property` rules register: each one's initial
/// value, if it has one, and whether it is inherited.
#[derive(Debug, Default)]
pub struct Registered {
    /// Each name's initial value and whether it is inherited.
    map: prism_core::Map<Box<str>, Registration>,
    /// Whether some registered property is not inherited.
    local: bool,
}

impl Registered {
    /// Registers `name`; a later rule for a name wins.
    pub(crate) fn insert(&mut self, name: Box<str>, initial: Option<Arc<[Tok]>>, inherits: bool) {
        self.local |= !inherits;
        self.map.insert(name, (initial, inherits));
    }

    /// The initial value of `name`, if it is registered with one.
    fn initial(&self, name: &str) -> Option<&Arc<[Tok]>> {
        self.map.get(name)?.0.as_ref()
    }

    /// Whether `name` is registered as not inherited.
    fn local(&self, name: &str) -> bool {
        self.local && self.map.get(name).is_some_and(|r| !r.1)
    }
}

// Tokens never hold NaN (the tokenizer reads only finite numbers).
impl Eq for Customs {}

impl Customs {
    fn get(&self, name: &str) -> Option<&Arc<[Tok]>> {
        let at = self.0.binary_search_by(|(n, _)| (**n).cmp(name)).ok()?;
        Some(&self.0[at].1)
    }

    fn set(&mut self, name: &str, toks: Option<Arc<[Tok]>>) {
        match (self.0.binary_search_by(|(n, _)| (**n).cmp(name)), toks) {
            (Ok(at), Some(t)) => self.0[at].1 = t,
            (Ok(at), None) => drop(self.0.remove(at)),
            (Err(at), Some(t)) => self.0.insert(at, (name.into(), t)),
            (Err(_), None) => {}
        }
    }

    /// An element's custom properties: its parent's, then the ones the
    /// cascade gave it, weakest first. Shares the parent's when it
    /// declares none.
    pub(crate) fn compute(
        parent: Option<&Arc<Customs>>,
        declared: &[&Custom],
        reg: &Registered,
    ) -> Option<Arc<Customs>> {
        // Properties registered as not inherited start at their initial
        // value on every element, so they are not copied down.
        let parent_local = parent.is_some_and(|p| p.1);
        if declared.is_empty() && !parent_local {
            return parent.cloned();
        }
        let mut raw = parent.map(|p| (**p).clone()).unwrap_or_default();
        if parent_local {
            raw.0.retain(|(n, _)| !reg.local(n));
        }
        for c in declared {
            let toks = match wide_word(&c.toks) {
                Some("inherit" | "unset") => parent.and_then(|p| p.get(&c.name)).cloned(),
                Some(_) => None,
                None => Some(c.toks.clone()),
            };
            raw.set(&c.name, toks);
        }
        // Replace the `var()`s in what was declared. A name that leads
        // back to itself, or to a missing name with no fallback, drops out.
        let fixed: Vec<_> = declared
            .iter()
            .map(|c| {
                let toks = raw.get(&c.name);
                toks.and_then(|t| substitute(t, &raw, reg, 0).map(Arc::from))
            })
            .collect();
        let mut done = raw;
        for (c, toks) in declared.iter().zip(fixed) {
            done.set(&c.name, toks);
        }
        done.1 = reg.local && done.0.iter().any(|(n, _)| reg.local(n));
        (!done.0.is_empty()).then(|| Arc::new(done))
    }
}

/// `inherit`, `initial` or `unset`, if the tokens are just that word.
fn wide_word(toks: &[Tok]) -> Option<&'static str> {
    let mut words = toks.iter().filter(|t| !matches!(t, Tok::Space));
    let (Some(Tok::Ident(w)), None) = (words.next(), words.next()) else {
        return None;
    };
    crate::values::Wide::WORDS
        .into_iter()
        .find(|k| w.eq_ignore_ascii_case(k))
}

/// Whether the tokens use `var()` or `env()`, which are filled in when
/// styles are computed.
pub(crate) fn has_var(toks: &[Tok]) -> bool {
    toks.iter().any(|t| {
        matches!(t, Tok::Function(f) if f.eq_ignore_ascii_case("var") || f.eq_ignore_ascii_case("env"))
    })
}

/// The environment variables a desktop window has, all zero: no notch,
/// rounded corner or on-screen keyboard takes room from the page.
fn env_known(name: &str) -> bool {
    const SIDES: [&str; 6] = ["top", "right", "bottom", "left", "width", "height"];
    let side = |prefix: &str, n: usize| {
        name.strip_prefix(prefix)
            .is_some_and(|s| SIDES[..n].contains(&s))
    };
    side("safe-area-inset-", 4) || side("safe-area-max-inset-", 4) || side("keyboard-inset-", 6)
}

/// The tokens with every `var()` replaced, or `None` if one names a
/// missing property and has no fallback, or the names loop.
fn substitute(toks: &[Tok], customs: &Customs, reg: &Registered, depth: u8) -> Option<Vec<Tok>> {
    replace(toks, customs, reg, depth).ok()
}

/// Why a `var()` has no value.
enum Empty {
    /// It names a missing property, or one that names a missing property.
    Missing,
    /// The names lead back to where they started. No fallback helps.
    Loop,
}

fn replace(
    toks: &[Tok],
    customs: &Customs,
    reg: &Registered,
    depth: u8,
) -> Result<Vec<Tok>, Empty> {
    if depth > DEEPEST {
        return Err(Empty::Loop);
    }
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0;
    while let Some(tok) = toks.get(i) {
        let Tok::Function(f) = tok else {
            out.push(tok.clone());
            i += 1;
            continue;
        };
        let len = block_len(&toks[i + 1..]);
        let inner = &toks[i + 1..i + 1 + len];
        if f.eq_ignore_ascii_case("var") {
            let mut parts = inner.splitn(2, |t| matches!(t, Tok::Comma));
            let mut head = parts
                .next()
                .ok_or(Empty::Missing)?
                .iter()
                .filter(|t| !matches!(t, Tok::Space));
            let (Some(Tok::Ident(name)), None) = (head.next(), head.next()) else {
                return Err(Empty::Missing);
            };
            if !name.starts_with("--") {
                return Err(Empty::Missing);
            }
            let value = customs.get(name).or_else(|| reg.initial(name));
            let found = match (value, parts.next()) {
                (Some(value), _) => replace(value, customs, reg, depth + 1)?,
                (None, Some(fallback)) => replace(fallback, customs, reg, depth + 1)?,
                (None, None) => return Err(Empty::Missing),
            };
            out.extend(found);
        } else if f.eq_ignore_ascii_case("env") {
            // `env(name, fallback)`: zero for the variables a window has,
            // else the fallback.
            let mut parts = inner.splitn(2, |t| matches!(t, Tok::Comma));
            let mut head = parts
                .next()
                .ok_or(Empty::Missing)?
                .iter()
                .filter(|t| !matches!(t, Tok::Space));
            let (Some(Tok::Ident(name)), None) = (head.next(), head.next()) else {
                return Err(Empty::Missing);
            };
            match (env_known(name), parts.next()) {
                (true, _) => out.push(Tok::Dimension {
                    value: 0.0,
                    unit: "px".into(),
                }),
                (false, Some(fallback)) => out.extend(replace(fallback, customs, reg, depth + 1)?),
                (false, None) => return Err(Empty::Missing),
            }
        } else {
            // A var() can sit inside another function, like calc().
            out.push(tok.clone());
            out.extend(replace(inner, customs, reg, depth)?);
            out.push(Tok::Close);
        }
        i += len + 2;
    }
    Ok(out)
}

/// `text` with every `var()` replaced, or `None` as above.
pub(crate) fn fill_in(text: &str, customs: Option<&Customs>, reg: &Registered) -> Option<String> {
    let empty = Customs::default();
    let toks = crate::tokens::tokenize(text);
    let toks = substitute(&toks, customs.unwrap_or(&empty), reg, 0)?;
    Some(to_text(&toks))
}

/// The tokens written back as CSS text.
pub(crate) fn to_text(toks: &[Tok]) -> String {
    let (mut out, mut closers) = (String::new(), Vec::new());
    for tok in toks {
        match tok {
            Tok::Ident(s) => out += s,
            Tok::Function(f) => {
                out += &format!("{f}(");
                closers.push(')');
            }
            Tok::AtKeyword(s) => out += &format!("@{s}"),
            Tok::Hash { name, .. } => out += &format!("#{name}"),
            Tok::Str(s) => out += &format!("{s:?}"),
            Tok::Url(u) => out += &format!("url({u})"),
            Tok::Number { value, .. } => out += &crate::values::num(*value),
            Tok::Percent(n) => out += &format!("{}%", crate::values::num(*n)),
            Tok::Dimension { value, unit } => {
                out += &format!("{}{unit}", crate::values::num(*value))
            }
            Tok::Delim(c) => out.push(*c),
            Tok::Colon => out.push(':'),
            Tok::Semicolon => out.push(';'),
            Tok::Comma => out.push(','),
            Tok::Match(c) => out += &format!("{c}="),
            Tok::Space => out.push(' '),
            Tok::Open(c) => {
                out.push(*c);
                closers.push(match c {
                    '[' => ']',
                    '{' => '}',
                    _ => ')',
                });
            }
            Tok::Close => out.push(closers.pop().unwrap_or(')')),
            Tok::Bad => {}
        }
    }
    out
}

/// Reads a pending value for `prop` now that the element's custom
/// properties are known: `None` if it doesn't read, which acts as
/// `unset`.
pub(crate) fn resolve(
    p: &Pending,
    prop: Prop,
    customs: Option<&Customs>,
    reg: &Registered,
) -> Option<Value> {
    let empty = Customs::default();
    let toks = substitute(&p.toks, customs.unwrap_or(&empty), reg, 0)?;
    if let Some(word) = wide_word(&toks) {
        let at = crate::values::Wide::WORDS.iter().position(|w| *w == word)?;
        return Some(Value::Wide(crate::values::Wide::ALL[at]));
    }
    let mut input = Input::new(&toks);
    match p.short {
        None => prop.info().ty.parse(&mut input).filter(|_| input.at_end()),
        Some((sh, i)) => shorthand::expand(sh, &mut input)?
            .into_iter()
            .nth(usize::from(i)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::tokenize;

    fn customs(pairs: &[(&str, &str)]) -> Customs {
        let mut c = Customs::default();
        for (n, v) in pairs {
            c.set(n, Some(tokenize(v).into()));
        }
        c
    }

    #[test]
    fn var_takes_the_property_or_the_fallback() {
        let c = customs(&[("--a", "5px")]);
        let swap = |text: &str| substitute(&tokenize(text), &c, &Registered::default(), 0);
        assert_eq!(swap("var(--a)"), Some(tokenize("5px")));
        assert_eq!(swap("var(--b, 7px)"), Some(tokenize(" 7px")));
        assert_eq!(swap("var(--b)"), None);
        let calc = swap("calc(var(--a) + 1px)").expect("reads");
        assert_eq!(calc, tokenize("calc(5px + 1px)"));
    }

    #[test]
    fn names_that_loop_drop_out() {
        let decl = |n: &str, v: &str| Custom {
            name: n.into(),
            toks: tokenize(v).into(),
        };
        let (a, b, c) = (
            decl("--a", "var(--b)"),
            decl("--b", "var(--a)"),
            decl("--c", "1"),
        );
        let out = Customs::compute(None, &[&a, &b, &c], &Registered::default()).expect("--c stays");
        assert!(out.get("--a").is_none() && out.get("--b").is_none());
        assert!(out.get("--c").is_some());
    }
}
