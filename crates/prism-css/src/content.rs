// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `content` property, which gives `::before` and `::after` their
//! text: quoted strings, `attr()` (the text of one of the element's
//! attributes) and quote marks. Counters and images are read but left
//! out, so a page that uses them still gets the rest of its text.

use crate::tokens::Tok;
use crate::values::{Input, Value};
use prism_dom::{Dom, NodeId};

/// Reads the parts of a `content` value; `normal` and `none` are read
/// as keywords before this. Each part is a `Value::Str` of text or a
/// `Value::Ident` naming an attribute to show.
pub(crate) fn parse(input: &mut Input) -> Option<Value> {
    let mut parts = Vec::new();
    while let Some(tok) = input.next() {
        match tok {
            Tok::Str(text) => parts.push(Value::Str(text.boxed())),
            Tok::Ident(word) => match word.to_ascii_lowercase().as_str() {
                "open-quote" => parts.push(Value::Str("\u{201c}".into())),
                "close-quote" => parts.push(Value::Str("\u{201d}".into())),
                "no-open-quote" | "no-close-quote" => {}
                _ => return None,
            },
            Tok::Function(name) => {
                let mut inner = input.block();
                match name.to_ascii_lowercase().as_str() {
                    "attr" => match inner.next()? {
                        Tok::Ident(attr) => {
                            parts.push(Value::Ident(attr.to_ascii_lowercase().into()))
                        }
                        _ => return None,
                    },
                    "counter" => counter(&mut inner, false)?,
                    "counters" => counter(&mut inner, true)?,
                    "url" | "image-set" | "linear-gradient" => {}
                    _ => return None,
                }
            }
            Tok::Url(_) => {}
            // Alternative text for screen readers, after a slash.
            Tok::Delim('/') => while input.next().is_some() {},
            _ => return None,
        }
    }
    Some(Value::List(parts.into()))
}

/// Checks the inside of `counter(name, style)`, or of `counters(name,
/// "joiner", style)` when `joined`; the style may be left out.
fn counter(input: &mut Input, joined: bool) -> Option<()> {
    let style_ok = |w: &str| !["none", "inherit", "initial", "unset", "default"].contains(&w);
    let Tok::Ident(name) = input.next()? else {
        return None;
    };
    if !style_ok(&name.to_ascii_lowercase()) {
        return None;
    }
    if joined {
        matches!(input.next()?, Tok::Comma).then_some(())?;
        matches!(input.next()?, Tok::Str(_)).then_some(())?;
    }
    if input.at_end() {
        return Some(());
    }
    matches!(input.next()?, Tok::Comma).then_some(())?;
    match input.next()? {
        Tok::Ident(style) if style_ok(&style.to_ascii_lowercase()) => {}
        Tok::Function(f) if f.eq_ignore_ascii_case("symbols") => {
            input.block();
        }
        _ => return None,
    }
    input.at_end().then_some(())
}

/// The text a computed `content` value shows for element `el`.
pub(crate) fn text(value: &Value, dom: &Dom, el: NodeId) -> String {
    let Value::List(parts) = value else {
        return String::new();
    };
    let mut out = String::new();
    for part in parts.iter() {
        match part {
            Value::Str(text) => out.push_str(text),
            Value::Ident(attr) => out.push_str(dom.attr(el, attr).unwrap_or("")),
            _ => {}
        }
    }
    out
}

/// `content` written back as CSS.
pub(crate) fn to_css(parts: &[Value]) -> String {
    let all: Vec<String> = parts
        .iter()
        .map(|p| match p {
            Value::Str(text) => format!("{text:?}"),
            Value::Ident(attr) => format!("attr({attr})"),
            _ => String::new(),
        })
        .collect();
    all.join(" ")
}
