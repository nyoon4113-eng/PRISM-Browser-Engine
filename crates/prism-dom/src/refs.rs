// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Character references: `&amp;`, `&#169;`, `&#xA9;` and all 2,231 named
//! ones from the HTML Standard, decoded the way browsers do.

use std::borrow::Cow;

// The table `build.rs` makes: `SEED`, `DISP`, `NAMES` and `CHARS`.
include!(concat!(env!("OUT_DIR"), "/entities.rs"));

/// The longest name in the table, `&CounterClockwiseContourIntegral;`.
const LONGEST: usize = 32;
/// The longest old name that works without `;`, like `&frac34`.
const LONGEST_OLD: usize = 6;

/// What numeric references to 0x80 to 0x9F mean: old pages wrote them
/// as Windows-1252 bytes, so `&#150;` is an en dash, not a control code.
#[rustfmt::skip]
const WINDOWS_1252: [char; 32] = [
    '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}', '\u{8f}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}', '\u{178}',
];

/// Looks up a name, with its `;` if it has one.
fn named(name: &[u8]) -> Option<(char, char)> {
    let (g, f1, f2) = crate::phf::hash(name, SEED);
    let disp = DISP[g as usize % DISP.len()];
    let at = crate::phf::slot(f1, f2, disp, NAMES.len());
    (NAMES[at].as_bytes() == name).then(|| CHARS[at])
}

/// Replaces character references with the characters they stand for.
/// In an attribute value, `in_attr`, an old name with no `;` followed by
/// a letter, digit or `=` is left alone, so links like `?a=1&copy=2` work.
pub(crate) fn decode(s: &str, in_attr: bool) -> Cow<'_, str> {
    // Most text has no references; a byte search is the quickest check.
    if !s.as_bytes().contains(&b'&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match reference(rest, in_attr) {
            Some((c, extra, used)) => {
                out.push(c);
                if extra != '\0' {
                    out.push(extra);
                }
                rest = &rest[used..];
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// The character (or two) a reference after `&` stands for, and the
/// bytes it used. The second character is `'\0'` when there is one.
fn reference(s: &str, in_attr: bool) -> Option<(char, char, usize)> {
    let b = s.as_bytes();
    if b.first() == Some(&b'#') {
        return numeric(&s[1..]).map(|(c, used)| (c, '\0', used + 1));
    }
    let run = b
        .iter()
        .take(LONGEST)
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    // The usual case: a whole name and its `;`.
    if b.get(run) == Some(&b';')
        && let Some((c, d)) = named(&b[..=run])
    {
        return Some((c, d, run + 1));
    }
    // Otherwise the longest old name the text starts with.
    let (len, c, d) = (1..=run.min(LONGEST_OLD))
        .rev()
        .find_map(|len| named(&b[..len]).map(|(c, d)| (len, c, d)))?;
    let next = b.get(len).copied().unwrap_or(b' ');
    if in_attr && (next == b'=' || next.is_ascii_alphanumeric()) {
        return None;
    }
    Some((c, d, len))
}

/// `#169;` or `#xA9;` after the `&#`: the character and the bytes used.
fn numeric(s: &str) -> Option<(char, usize)> {
    let (digits, radix, skip) = match s.strip_prefix(['x', 'X']) {
        Some(hex) => (hex, 16, 1),
        None => (s, 10, 0),
    };
    let len = digits
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(digits.len());
    if len == 0 {
        return None;
    }
    let code = u32::from_str_radix(&digits[..len], radix).unwrap_or(u32::MAX);
    let c = match code {
        0x80..=0x9f => WINDOWS_1252[code as usize - 0x80],
        0 => '\u{fffd}',
        _ => char::from_u32(code).unwrap_or('\u{fffd}'),
    };
    let semi = usize::from(digits[len..].starts_with(';'));
    Some((c, skip + len + semi))
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn named_references() {
        assert_eq!(
            decode("&amp; &copy; &CounterClockwiseContourIntegral;", false),
            "& © ∳"
        );
        assert_eq!(decode("&NotEqualTilde;", false), "≂\u{338}");
        assert_eq!(decode("&notit; &notin;", false), "¬it; ∉");
        assert_eq!(decode("&nosuch; &", false), "&nosuch; &");
    }

    #[test]
    fn old_names_in_attributes() {
        assert_eq!(decode("?a=1&copy=2&amp;x&copy;", true), "?a=1&copy=2&x©");
        assert_eq!(decode("&copy=2 &copy.", false), "©=2 ©.");
    }

    #[test]
    fn numeric_references() {
        assert_eq!(
            decode("&#150;&#x80;&#129;&#0;&#xD800;&#1114112;&#65", false),
            "–€\u{81}\u{fffd}\u{fffd}\u{fffd}A"
        );
        assert_eq!(decode("&#; &#x;", false), "&#; &#x;");
    }
}
