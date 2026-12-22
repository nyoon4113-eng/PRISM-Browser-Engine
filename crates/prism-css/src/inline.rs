// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reading and changing a `style` attribute one property at a time, for
//! `element.style` in scripts.

use crate::props::{Name, lookup};
use crate::sheet::Declarations;

/// Whether `name` is a property `element.style` has.
pub fn is_property(name: &str) -> bool {
    name.starts_with("--") || lookup(name).is_some()
}

/// The value of property `name` in the `style` attribute `text`, empty if
/// it is not set.
pub fn inline_value(text: &str, name: &str) -> String {
    if name.starts_with("--") {
        let found = split(text).into_iter().rev().find(|d| d.0 == name);
        return found.map_or(String::new(), |d| d.1);
    }
    Declarations::parse(text).value(name)
}

/// The `style` attribute `text` with property `name` set to `value`, or
/// taken away if `value` is empty. `None` if the property does not take
/// that value, which changes nothing.
pub fn with_inline_value(text: &str, name: &str, value: &str, important: bool) -> Option<String> {
    let value = value.trim();
    let custom = name.starts_with("--");
    let mut list = split(text);
    if !value.is_empty() {
        // One declaration, and nothing after it.
        let one = split(&format!("{name}:{value}"));
        let whole = one.len() == 1 && !value.contains(['{', '}']) && !has_important(value);
        if !custom && (!whole || Declarations::parse(&format!("{name}:{value}")).is_empty()) {
            return None;
        }
    }
    let parts = longhands(name);
    list.retain(|(n, _)| n != name && !parts.contains(&n.as_str()));
    if !value.is_empty() {
        let end = if important { " !important" } else { "" };
        list.push((name.to_owned(), format!("{value}{end}")));
    }
    let one = |(n, v): &(String, String)| format!("{n}: {v};");
    Some(list.iter().map(one).collect::<Vec<_>>().join(" "))
}

/// The names of the properties a shorthand sets.
fn longhands(name: &str) -> Vec<&'static str> {
    match lookup(name) {
        Some(Name::Short(sh)) => sh.longhands.iter().map(|p| p.name()).collect(),
        _ => Vec::new(),
    }
}

fn has_important(value: &str) -> bool {
    value
        .rsplit_once('!')
        .is_some_and(|(_, w)| w.trim().eq_ignore_ascii_case("important"))
}

/// The declarations in `text` as names and values, cut at each `;` that is
/// not inside quotes, brackets or a comment.
fn split(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut add = |part: &str| {
        if let Some((name, value)) = part.split_once(':') {
            let (name, value) = (name.trim(), value.trim());
            if !name.is_empty() && !value.is_empty() {
                let name = match name.starts_with("--") {
                    true => name.to_owned(),
                    false => name.to_ascii_lowercase(),
                };
                out.push((name, value.to_owned()));
            }
        }
    };
    let (mut part, mut depth, mut quote) = (String::new(), 0usize, None);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '\\') => {
                part.push(c);
                part.extend(chars.next());
                continue;
            }
            (Some(q), _) => {
                if c == q {
                    quote = None;
                }
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '/') if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if (last, c) == ('*', '/') {
                        break;
                    }
                    last = c;
                }
                continue;
            }
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => depth = depth.saturating_sub(1),
            (None, ';') if depth == 0 => {
                add(&std::mem::take(&mut part));
                continue;
            }
            _ => {}
        }
        part.push(c);
    }
    add(&part);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_property_changes_and_the_rest_stay() {
        let set = |text, name, value| with_inline_value(text, name, value, false);
        let css = "color: red; background: url('a;b.png')";
        assert_eq!(
            set(css, "color", "blue").as_deref(),
            Some("background: url('a;b.png'); color: blue;")
        );
        assert_eq!(
            set(css, "color", "").as_deref(),
            Some("background: url('a;b.png');")
        );
        // A shorthand takes the place of what it sets.
        assert_eq!(
            set("margin-top: 1px; top: 2px", "margin", "3px").as_deref(),
            Some("top: 2px; margin: 3px;")
        );
        assert_eq!(set("", "--x", "a b").as_deref(), Some("--x: a b;"));
        assert_eq!(inline_value("--x: a b", "--x"), "a b");
    }

    #[test]
    fn a_value_the_property_does_not_take_changes_nothing() {
        for value in ["wide", "red; top: 0", "red !important", "red } a {"] {
            assert_eq!(with_inline_value("", "color", value, false), None);
        }
        assert_eq!(
            with_inline_value("", "color", "red", true).as_deref(),
            Some("color: red !important;")
        );
    }
}
