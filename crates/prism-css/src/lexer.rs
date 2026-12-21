// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reads CSS text into tokens, following the tokenizer in the CSS Syntax
//! spec (<https://drafts.csswg.org/css-syntax/#tokenization>).
//!
//! It works a byte at a time straight into PRISM's flat token list. Names,
//! strings and URLs are cut out of the input as they are, and only one with
//! an escape (like `\66 oo`) in it is built up a character at a time.

use crate::tokens::{Text, Tok};

/// Splits `css` into tokens. Comments are dropped.
///
/// Blocks are kept flat: a function like `rgb(` or an opening `(`, `[` or
/// `{` is followed by the tokens inside it and then one [`Tok::Close`].
pub(crate) fn tokenize(css: &str) -> Vec<Tok> {
    let mut out = Vec::with_capacity(css.len() / 5);
    Lexer::new(css).read(&mut out, None);
    out
}

/// Where the reader is in the text.
pub(crate) struct Lexer<'a> {
    s: &'a str,
    b: &'a [u8],
    at: usize,
    /// Inside a style rule's block, where a `;` ends a declaration as
    /// well as an at-rule, and the rest are nested rules.
    decls: bool,
}

/// What ended a rule's prelude (see [`Lexer::prelude`]).
#[derive(Debug, PartialEq)]
pub(crate) enum End {
    /// A `{`, which the reader has passed: the rule's block follows.
    Block,
    /// The `;` that ends an at-rule with no block.
    Semicolon,
    /// The `}` that closes the block the rules are in.
    Close,
    /// The end of the text.
    Eof,
}

fn newline(b: u8) -> bool {
    matches!(b, b'\n' | b'\r' | b'\x0C')
}

fn space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0C')
}

/// Whether byte `b` carries on a name: a letter, digit, `_`, `-`, or part
/// of a non-ASCII character.
fn name_byte(b: u8) -> bool {
    NAME[usize::from(b)]
}

/// [`name_byte`] for every byte, looked up because names are most of what
/// a page's CSS holds.
static NAME: [bool; 256] = {
    let mut table = [false; 256];
    let mut b = 0;
    while b < 256 {
        let c = b as u8;
        table[b] = c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || !c.is_ascii();
        b += 1;
    }
    table
};

/// The byte that closes the block `tok` opens, if it opens one.
fn closer(tok: &Tok) -> Option<u8> {
    match tok {
        Tok::Function(_) | Tok::Open('(') => Some(b')'),
        Tok::Open('[') => Some(b']'),
        Tok::Open(_) => Some(b'}'),
        _ => None,
    }
}

/// Whether byte `b` can't appear in an unquoted URL.
fn bad_in_url(b: u8) -> bool {
    matches!(b, b'\x01'..=b'\x08' | b'\x0B' | b'\x0E'..=b'\x1F' | b'\x7F' | b'"' | b'\'' | b'(')
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(css: &'a str) -> Lexer<'a> {
        Lexer {
            s: css,
            b: css.as_bytes(),
            at: 0,
            decls: false,
        }
    }

    /// A lexer for the inside of the style rule's block that starts at
    /// byte `at` of `css`: its preludes end at a `;` too, so that each
    /// declaration is passed over and only nested rules are read.
    pub(crate) fn style_block(css: &'a str, at: usize) -> Lexer<'a> {
        Lexer {
            at,
            decls: true,
            ..Lexer::new(css)
        }
    }

    /// Reads the prelude of the next rule into `out`: the tokens up to its
    /// `{`, or up to a `;` if it is an at-rule (its first token other than
    /// spaces is an `@` word). When `nested`, the rules are inside a block
    /// and a `}` ends them. Spaces and broken tokens before the first real
    /// token are left out.
    pub(crate) fn prelude(&mut self, out: &mut Vec<Tok>, nested: bool) -> End {
        while let Some(b) = self.byte(0) {
            match b {
                b'}' if nested => {
                    self.at += 1;
                    return End::Close;
                }
                b'{' => {
                    self.at += 1;
                    return End::Block;
                }
                b';' if self.decls || matches!(out.first(), Some(Tok::AtKeyword(_))) => {
                    self.at += 1;
                    return End::Semicolon;
                }
                _ => {}
            }
            let start = out.len();
            self.read_one(b, out);
            if start == 0 && matches!(out.first(), Some(Tok::Space | Tok::Bad)) {
                out.clear();
            }
        }
        End::Eof
    }

    /// Reads the rest of a `{` block into `out`, and passes its `}`.
    pub(crate) fn block(&mut self, out: &mut Vec<Tok>) {
        self.read(out, Some(b'}'));
    }

    /// Passes the rest of a `{` block and its `}` without making tokens,
    /// and gives where the block's inside ends in the text (the end of the
    /// text if it never closes). Reading the text from where the block
    /// started up to there gives the same tokens [`Lexer::block`] would.
    pub(crate) fn pass_block(&mut self) -> usize {
        self.pass(b'}')
    }

    /// Where the reader is in the text, in bytes.
    pub(crate) fn at(&self) -> usize {
        self.at
    }

    /// Passes text up to and over the byte `close`, giving where the text
    /// before it ends. It looks only at what decides where blocks open and
    /// close: brackets, and the strings, comments, escapes and unquoted
    /// `url(`s that can hide them. [`Lexer::read`] cuts in the same places.
    fn pass(&mut self, close: u8) -> usize {
        while let Some(b) = self.byte(0) {
            match b {
                _ if b == close => {
                    self.at += 1;
                    return self.at - 1;
                }
                b'{' | b'[' | b'(' => {
                    self.at += 1;
                    self.pass(match b {
                        b'{' => b'}',
                        b'[' => b']',
                        _ => b')',
                    });
                }
                b'"' | b'\'' => self.pass_string(b),
                b'/' if self.starts_with(b"/*") => {
                    self.next(b);
                }
                b'\\' | b'\0' => self.pass_word(),
                _ if name_byte(b) => self.pass_word(),
                _ => self.at += 1,
            }
        }
        self.at
    }

    /// Passes a string, as [`Lexer::string`] reads it.
    fn pass_string(&mut self, quote: u8) {
        self.at += 1;
        while let Some(b) = self.byte(0) {
            match b {
                _ if b == quote => {
                    self.at += 1;
                    return;
                }
                _ if newline(b) => return,
                b'\\' if !self.escape_at(0) => {
                    self.at += 1;
                    self.skip_newline_or_space();
                }
                b'\\' => self.pass_escape(),
                _ => self.at += 1,
            }
        }
    }

    /// Passes a `\` and what it escapes, as [`Lexer::escape`] reads it.
    fn pass_escape(&mut self) {
        self.at += 1;
        let hex = self.b[self.at..].iter().take(6);
        match hex.take_while(|h| h.is_ascii_hexdigit()).count() {
            0 => self.at = (self.at + 1).min(self.b.len()),
            digits => {
                self.at += digits;
                self.skip_newline_or_space();
            }
        }
    }

    /// Passes a run of name bytes and escapes. What follows it matters only
    /// if it is an unquoted `url(`, whose text can hold brackets that open
    /// nothing.
    fn pass_word(&mut self) {
        let start = self.at;
        let mut plain = true;
        loop {
            match self.byte(0) {
                Some(b) if name_byte(b) => self.at += 1,
                Some(b'\\') if self.escape_at(0) => {
                    plain = false;
                    self.pass_escape();
                }
                Some(b'\0') => {
                    plain = false;
                    self.at += 1;
                }
                _ => break,
            }
        }
        if self.at == start {
            self.at += 1; // A `\` that escapes nothing.
            return;
        }
        if self.byte(0) != Some(b'(') {
            return;
        }
        // A word after `#` or `@` is a hash or at-keyword, not a function.
        let after = start.checked_sub(1).map(|i| self.b[i]);
        if !plain {
            // Rare: read the token itself to learn what its escapes spell.
            // A `#` or `@` that turns out to start no token is read alone.
            self.at = if matches!(after, Some(b'#' | b'@')) {
                start - 1
            } else {
                start
            };
            while self.at <= start {
                if let Some(tok) = self.next(self.b[self.at])
                    && let Some(closer) = closer(&tok)
                {
                    self.pass(closer);
                }
            }
            return;
        }
        let url = self.b[start..self.at].eq_ignore_ascii_case(b"url")
            && !matches!(after, Some(b'#' | b'@'));
        self.at += 1;
        let gap = self.b[self.at..].iter().take_while(|&&b| space(b)).count();
        if !url || matches!(self.byte(gap), Some(b'"' | b'\'')) {
            self.pass(b')');
            return;
        }
        // An unquoted URL, good or bad, runs to its `)`.
        while let Some(b) = self.byte(0) {
            match b {
                b')' => {
                    self.at += 1;
                    return;
                }
                b'\\' if self.escape_at(0) => self.pass_escape(),
                _ => self.at += 1,
            }
        }
    }

    /// Reads the token that starts with byte `b` into `out`, followed by
    /// its block's tokens and a [`Tok::Close`] if it opens a block.
    fn read_one(&mut self, b: u8, out: &mut Vec<Tok>) {
        let Some(tok) = self.next(b) else { return };
        let closer = closer(&tok);
        out.push(tok);
        if closer.is_some() {
            self.read(out, closer);
            out.push(Tok::Close);
        }
    }
    /// The byte `ahead` bytes on, if the text goes that far.
    fn byte(&self, ahead: usize) -> Option<u8> {
        self.b.get(self.at + ahead).copied()
    }

    fn digit(&self, ahead: usize) -> bool {
        self.byte(ahead).is_some_and(|b| b.is_ascii_digit())
    }

    fn starts_with(&self, s: &[u8]) -> bool {
        self.b[self.at..].starts_with(s)
    }

    /// Whether a `\` `ahead` bytes on starts an escape: one not followed by
    /// a new line.
    fn escape_at(&self, ahead: usize) -> bool {
        self.byte(ahead) == Some(b'\\') && !self.byte(ahead + 1).is_some_and(newline)
    }

    /// Whether a name starts here.
    fn name_starts(&self) -> bool {
        match self.byte(0) {
            Some(b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'\0') => true,
            Some(b'-') => match self.byte(1) {
                Some(b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'_' | b'\0') => true,
                Some(b'\\') => self.escape_at(1),
                Some(b) => !b.is_ascii(),
                None => false,
            },
            Some(b'\\') => self.escape_at(0),
            Some(b) => !b.is_ascii(),
            None => false,
        }
    }

    /// Whether a number starts at the `+` or `-` here.
    fn signed_number(&self) -> bool {
        self.digit(1) || (self.byte(1) == Some(b'.') && self.digit(2))
    }

    /// Reads tokens up to the byte `close` (or the end of the text). Each
    /// block's opening token is followed by the tokens inside it and a
    /// [`Tok::Close`]; only a block's own closing bracket ends it.
    fn read(&mut self, out: &mut Vec<Tok>, close: Option<u8>) {
        while let Some(b) = self.byte(0) {
            if Some(b) == close {
                self.at += 1;
                return;
            }
            self.read_one(b, out);
        }
    }

    /// Reads the token that starts with byte `b`, or `None` for a comment.
    #[inline(always)]
    fn next(&mut self, b: u8) -> Option<Tok> {
        // A token like `~=` if `=` follows, else the one-byte `one`.
        let pair = |lexer: &mut Self, two: Tok, one: Tok| {
            let both = lexer.byte(1) == Some(b'=');
            lexer.at += 1 + usize::from(both);
            if both { two } else { one }
        };
        Some(match b {
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0C' => {
                self.run(space);
                Tok::Space
            }
            b'"' | b'\'' => self.string(b),
            b'#' => {
                self.at += 1;
                if self.name_starts() {
                    Tok::Hash {
                        name: self.name(),
                        id: true,
                    }
                } else if matches!(self.byte(0), Some(b'0'..=b'9' | b'-')) {
                    Tok::Hash {
                        name: self.name(),
                        id: false,
                    }
                } else {
                    Tok::Delim('#')
                }
            }
            b'$' | b'*' | b'^' | b'|' | b'~' => {
                pair(self, Tok::Match(char::from(b)), Tok::Delim(char::from(b)))
            }
            b'(' | b'[' | b'{' => {
                self.at += 1;
                Tok::Open(char::from(b))
            }
            b',' | b':' | b';' | b')' | b']' | b'}' => {
                self.at += 1;
                match b {
                    b',' => Tok::Comma,
                    b':' => Tok::Colon,
                    b';' => Tok::Semicolon,
                    // A closing bracket with no block of its kind open.
                    _ => Tok::Bad,
                }
            }
            b'+' | b'-' if self.signed_number() => self.numeric(),
            b'.' if self.digit(1) => self.numeric(),
            b'0'..=b'9' => self.numeric(),
            // `-->` and `<!--` are left over from hiding CSS in old HTML.
            b'-' if self.starts_with(b"-->") => {
                self.at += 3;
                Tok::Bad
            }
            b'<' if self.starts_with(b"<!--") => {
                self.at += 4;
                Tok::Bad
            }
            b'-' if self.name_starts() => self.ident_like(),
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'\0' => self.ident_like(),
            b'\\' if self.escape_at(0) => self.ident_like(),
            _ if !b.is_ascii() => self.ident_like(),
            b'/' if self.starts_with(b"/*") => {
                self.at = match self.s[self.at + 2..].find("*/") {
                    Some(end) => self.at + end + 4,
                    None => self.b.len(),
                };
                return None;
            }
            b'@' => {
                self.at += 1;
                if self.name_starts() {
                    Tok::AtKeyword(self.name())
                } else {
                    Tok::Delim('@')
                }
            }
            _ => {
                self.at += 1;
                Tok::Delim(char::from(b))
            }
        })
    }

    /// Reads the escape after a `\` (already passed) into `out`: up to six
    /// hex digits and one space after them, or any other one character.
    fn escape(&mut self, out: &mut String) {
        let Some(b) = self.byte(0) else {
            out.push('\u{FFFD}');
            return;
        };
        if !b.is_ascii_hexdigit() {
            let ch = self.s[self.at..].chars().next().unwrap_or('\u{FFFD}');
            self.at += ch.len_utf8();
            out.push(if ch == '\0' { '\u{FFFD}' } else { ch });
            return;
        }
        let mut code = 0;
        let mut digits = 0;
        while digits < 6 {
            let Some(d) = self.byte(0).and_then(|b| char::from(b).to_digit(16)) else {
                break;
            };
            code = code * 16 + d;
            digits += 1;
            self.at += 1;
        }
        self.skip_newline_or_space();
        out.push(
            char::from_u32(code)
                .filter(|&c| c != '\0')
                .unwrap_or('\u{FFFD}'),
        );
    }

    /// Passes one space, tab or new line (`\r\n` counts as one).
    fn skip_newline_or_space(&mut self) {
        match self.byte(0) {
            Some(b'\r') if self.byte(1) == Some(b'\n') => self.at += 2,
            Some(b) if space(b) => self.at += 1,
            _ => {}
        }
    }

    /// Reads a name: letters, digits, `_`, `-`, non-ASCII and escapes.
    fn name(&mut self) -> Text {
        let start = self.at;
        let len = self.b[start..].iter().position(|&b| !name_byte(b));
        self.at = len.map_or(self.b.len(), |len| start + len);
        if matches!(self.byte(0), Some(b'\\' | b'\0')) {
            return self.escaped_name(start);
        }
        Text::from(&self.s[start..self.at])
    }

    /// Reads the rest of a name from its first escape or NUL, building it
    /// up from `start`.
    fn escaped_name(&mut self, start: usize) -> Text {
        let mut out = String::from(&self.s[start..self.at]);
        loop {
            match self.byte(0) {
                Some(b'\\') if self.escape_at(0) => {
                    self.at += 1;
                    self.escape(&mut out);
                }
                Some(b'\0') => {
                    self.at += 1;
                    out.push('\u{FFFD}');
                }
                Some(b) if name_byte(b) => out.push_str(self.run(name_byte)),
                _ => return Text::from(out.as_str()),
            }
        }
    }

    /// Passes bytes while `keep` holds and returns them. Callers only stop
    /// at ASCII bytes, so the text it cuts is whole characters.
    fn run(&mut self, keep: impl Fn(u8) -> bool) -> &'a str {
        let start = self.at;
        let len = self.b[start..].iter().position(|&b| !keep(b));
        self.at = len.map_or(self.b.len(), |len| start + len);
        &self.s[start..self.at]
    }

    /// Reads a name, then turns it into a function if `(` follows, or into
    /// a URL if that function is an unquoted `url(`.
    fn ident_like(&mut self) -> Tok {
        let name = self.name();
        if self.byte(0) != Some(b'(') {
            return Tok::Ident(name);
        }
        self.at += 1;
        if name.eq_ignore_ascii_case("url") {
            let gap = self.b[self.at..].iter().take_while(|&&b| space(b)).count();
            if !matches!(self.byte(gap), Some(b'"' | b'\'')) {
                self.at += gap;
                return self.url();
            }
        }
        Tok::Function(name)
    }

    /// Reads an unquoted URL, from just after `url(` and its spaces.
    fn url(&mut self) -> Tok {
        let mut out = String::new();
        while let Some(b) = self.byte(0) {
            match b {
                b')' => {
                    self.at += 1;
                    return Tok::Url(Text::from(out.as_str()));
                }
                _ if space(b) => {
                    while self.byte(0).is_some_and(space) {
                        self.at += 1;
                    }
                    return match self.byte(0) {
                        None => Tok::Url(Text::from(out.as_str())),
                        Some(b')') => {
                            self.at += 1;
                            Tok::Url(Text::from(out.as_str()))
                        }
                        Some(_) => {
                            self.at += 1;
                            self.bad_url()
                        }
                    };
                }
                b'\\' if self.escape_at(0) => {
                    self.at += 1;
                    self.escape(&mut out);
                }
                b'\0' => {
                    self.at += 1;
                    out.push('\u{FFFD}');
                }
                _ if b == b'\\' || bad_in_url(b) => {
                    self.at += 1;
                    return self.bad_url();
                }
                _ => out.push_str(
                    self.run(|b| !matches!(b, b')' | b'\\' | b'\0') && !space(b) && !bad_in_url(b)),
                ),
            }
        }
        Tok::Url(Text::from(out.as_str()))
    }

    /// Passes the rest of a broken URL, up to its `)`.
    fn bad_url(&mut self) -> Tok {
        while let Some(b) = self.byte(0) {
            self.at += 1;
            match b {
                b')' => break,
                b'\\' if matches!(self.byte(0), Some(b')' | b'\\')) => self.at += 1,
                _ => {}
            }
        }
        Tok::Bad
    }

    /// Reads a string that starts with the quote `quote`. A new line that
    /// isn't escaped breaks it, and is left to be read as a space.
    fn string(&mut self, quote: u8) -> Tok {
        self.at += 1;
        let (s, start) = (self.s, self.at);
        // Built up only once an escape or NUL turns up.
        let mut out: Option<String> = None;
        let end = loop {
            let run = self.run(|c| c != quote && c != b'\\' && c != b'\0' && !newline(c));
            if let Some(text) = &mut out {
                text.push_str(run);
            }
            let end = self.at;
            match self.byte(0) {
                None => break end,
                Some(b) if b == quote => {
                    self.at += 1;
                    break end;
                }
                Some(b) if newline(b) => return Tok::Bad,
                Some(b) => {
                    let text = out.get_or_insert_with(|| String::from(&s[start..end]));
                    self.at += 1;
                    match self.byte(0) {
                        _ if b == b'\0' => text.push('\u{FFFD}'),
                        None => {}
                        Some(n) if newline(n) => self.skip_newline_or_space(),
                        Some(_) => self.escape(text),
                    }
                }
            }
        };
        Tok::Str(match out {
            Some(text) => Text::from(text.as_str()),
            None => Text::from(&s[start..end]),
        })
    }

    /// Reads a number, and then a `%` or a unit name if one follows.
    fn numeric(&mut self) -> Tok {
        let sign = match self.byte(0) {
            Some(b'-') => {
                self.at += 1;
                -1.0
            }
            Some(b'+') => {
                self.at += 1;
                1.0
            }
            _ => 1.0,
        };
        let mut whole = 0.0f64;
        while let Some(d) = self.byte(0).filter(u8::is_ascii_digit) {
            whole = whole * 10.0 + f64::from(d - b'0');
            self.at += 1;
        }
        let mut int = true;
        let mut part = 0.0f64;
        if self.byte(0) == Some(b'.') && self.digit(1) {
            int = false;
            self.at += 1;
            let mut factor = 0.1;
            while let Some(d) = self.byte(0).filter(u8::is_ascii_digit) {
                part += f64::from(d - b'0') * factor;
                factor *= 0.1;
                self.at += 1;
            }
        }
        let mut value = sign * (whole + part);
        let exp_digit =
            self.digit(1) || (matches!(self.byte(1), Some(b'+' | b'-')) && self.digit(2));
        if matches!(self.byte(0), Some(b'e' | b'E')) && exp_digit {
            int = false;
            self.at += 1;
            let exp_sign = match self.byte(0) {
                Some(b'-') => {
                    self.at += 1;
                    -1.0
                }
                Some(b'+') => {
                    self.at += 1;
                    1.0
                }
                _ => 1.0,
            };
            let mut exp = 0.0f64;
            while let Some(d) = self.byte(0).filter(u8::is_ascii_digit) {
                exp = exp * 10.0 + f64::from(d - b'0');
                self.at += 1;
            }
            value *= 10f64.powf(exp_sign * exp);
        }
        if self.byte(0) == Some(b'%') {
            self.at += 1;
            return Tok::Percent(value as f32);
        }
        let value = value as f32;
        if self.name_starts() {
            Tok::Dimension {
                value,
                unit: self.name(),
            }
        } else {
            Tok::Number { value, int }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{End, Lexer, tokenize};
    use crate::tokens::Tok::{self, *};

    fn t(s: &str) -> Text {
        Text::from(s)
    }
    use crate::tokens::Text;

    fn num(value: f32, int: bool) -> Tok {
        Number { value, int }
    }

    #[test]
    fn spaces_join_and_comments_go() {
        assert_eq!(
            tokenize("a  \n\tb/* x */c /**/ d/* open"),
            [
                Ident(t("a")),
                Space,
                Ident(t("b")),
                Ident(t("c")),
                Space,
                Space,
                Ident(t("d"))
            ]
        );
    }

    #[test]
    fn blocks_are_flat_and_close_only_on_their_own_bracket() {
        assert_eq!(
            tokenize("f(a]){[b"),
            [
                Function(t("f")),
                Ident(t("a")),
                Bad,
                Close,
                Open('{'),
                Open('['),
                Ident(t("b")),
                Close,
                Close
            ]
        );
        assert_eq!(tokenize(")"), [Bad]);
    }

    #[test]
    fn numbers_percents_and_units() {
        assert_eq!(tokenize("12"), [num(12.0, true)]);
        assert_eq!(tokenize("-.5"), [num(-0.5, false)]);
        assert_eq!(tokenize("+1e2"), [num(100.0, false)]);
        assert_eq!(
            tokenize("1e"),
            [Dimension {
                value: 1.0,
                unit: t("e")
            }]
        );
        assert_eq!(tokenize("50%"), [Percent(50.0)]);
        assert_eq!(tokenize("0.001%"), [Percent(0.001)]);
        assert_eq!(
            tokenize("2.5px"),
            [Dimension {
                value: 2.5,
                unit: t("px")
            }]
        );
        assert_eq!(tokenize("1."), [num(1.0, true), Delim('.')]);
        assert_eq!(tokenize("-x"), [Ident(t("-x"))]);
        assert_eq!(tokenize("- 1"), [Delim('-'), Space, num(1.0, true)]);
    }

    #[test]
    fn hashes_at_keywords_and_matches() {
        assert_eq!(
            tokenize("#a1"),
            [Hash {
                name: t("a1"),
                id: true
            }]
        );
        assert_eq!(
            tokenize("#1a"),
            [Hash {
                name: t("1a"),
                id: false
            }]
        );
        assert_eq!(
            tokenize("# @media @"),
            [Delim('#'), Space, AtKeyword(t("media")), Space, Delim('@')]
        );
        assert_eq!(
            tokenize("~=|=^=$=*=|"),
            [
                Match('~'),
                Match('|'),
                Match('^'),
                Match('$'),
                Match('*'),
                Delim('|')
            ]
        );
    }

    #[test]
    fn escapes_in_names() {
        assert_eq!(tokenize("\\66 oo"), [Ident(t("foo"))]);
        assert_eq!(tokenize("a\\:b"), [Ident(t("a:b"))]);
        assert_eq!(tokenize("\\0 x"), [Ident(t("\u{FFFD}x"))]);
        assert_eq!(tokenize("\\D800"), [Ident(t("\u{FFFD}"))]);
        assert_eq!(tokenize("a\0"), [Ident(t("a\u{FFFD}"))]);
        assert_eq!(tokenize("\\\n"), [Delim('\\'), Space]);
        assert_eq!(tokenize("--\u{e9}t\u{e9}"), [Ident(t("--\u{e9}t\u{e9}"))]);
    }

    #[test]
    fn strings() {
        assert_eq!(tokenize("'a\"b'"), [Str(t("a\"b"))]);
        assert_eq!(tokenize("\"a\\\nb\\41 \""), [Str(t("abA"))]);
        assert_eq!(tokenize("\"open"), [Str(t("open"))]);
        assert_eq!(tokenize("\"a\nb"), [Bad, Space, Ident(t("b"))]);
    }

    #[test]
    fn urls() {
        assert_eq!(tokenize("url( a.png )"), [Url(t("a.png"))]);
        assert_eq!(tokenize("URL()"), [Url(t(""))]);
        assert_eq!(
            tokenize("url( 'a')"),
            [Function(t("url")), Space, Str(t("a")), Close]
        );
        assert_eq!(tokenize("url(a b) c"), [Bad, Space, Ident(t("c"))]);
        assert_eq!(tokenize("url(a\"\\)b) c"), [Bad, Space, Ident(t("c"))]);
        assert_eq!(tokenize("url(\\61)"), [Url(t("a"))]);
        // After a space, the byte that breaks the URL is passed before
        // looking for its end, even a `\`.
        assert_eq!(tokenize("url(a \\) b)"), [Bad, Space, Ident(t("b")), Bad]);
    }

    #[test]
    fn old_html_comment_marks_are_bad() {
        assert_eq!(tokenize("<!--a -->"), [Bad, Ident(t("a")), Space, Bad]);
        assert_eq!(tokenize("<!"), [Delim('<'), Delim('!')]);
    }

    #[test]
    fn long_names_stay_whole() {
        let long = "--a-name-longer-than-twenty-two-bytes";
        assert_eq!(tokenize(long), [Ident(t(long))]);
    }

    #[test]
    fn preludes_and_passed_blocks() {
        let css = " a b { c: (d}) url(e}) } @x y; @m { f{g:h} } } z";
        let mut lx = Lexer::new(css);
        let mut out = vec![];
        assert_eq!(lx.prelude(&mut out, false), End::Block);
        assert_eq!(
            out,
            [
                Tok::Ident(t("a")),
                Tok::Space,
                Tok::Ident(t("b")),
                Tok::Space
            ]
        );
        let start = lx.at();
        let end = lx.pass_block();
        assert_eq!(&css[start..end], " c: (d}) url(e}) ");
        let mut block = vec![];
        Lexer {
            at: start,
            ..Lexer::new(css)
        }
        .block(&mut block);
        assert_eq!(tokenize(&css[start..end]), block);

        out.clear();
        assert_eq!(lx.prelude(&mut out, false), End::Semicolon);
        assert_eq!(
            out,
            [Tok::AtKeyword(t("x")), Tok::Space, Tok::Ident(t("y"))]
        );
        out.clear();
        assert_eq!(lx.prelude(&mut out, false), End::Block);
        out.clear();
        assert_eq!(lx.prelude(&mut out, true), End::Block);
        assert_eq!(out, [Tok::Ident(t("f"))]);
        assert_eq!(&css[lx.at()..lx.pass_block()], "g:h");
        out.clear();
        assert_eq!(lx.prelude(&mut out, true), End::Close);
        assert!(out.is_empty());
        out.clear();
        assert_eq!(lx.prelude(&mut out, false), End::Eof);
        assert_eq!(out.last(), Some(&Tok::Ident(t("z"))));
    }

    /// Passes up to `close` by whole tokens, as reading does.
    fn pass_by_tokens(lx: &mut Lexer, close: u8) -> usize {
        while let Some(b) = lx.byte(0) {
            if b == close {
                lx.at += 1;
                return lx.at - 1;
            }
            if let Some(tok) = lx.next(b)
                && let Some(closer) = super::closer(&tok)
            {
                pass_by_tokens(lx, closer);
            }
        }
        lx.at
    }

    fn passes_alike(css: &str) {
        let (mut fast, mut slow) = (Lexer::new(css), Lexer::new(css));
        let ends = (fast.pass_block(), pass_by_tokens(&mut slow, b'}'));
        assert_eq!((ends.0, fast.at), (ends.1, slow.at), "passing {css:?}");
    }

    #[test]
    fn passing_cuts_where_reading_does() {
        for css in [
            "a:b} c",
            "a: url(x}) } c",
            "a: url( 'x}' ) } c",
            "a: URL(x\\)}) } c",
            "a: #url(x}) } c",
            "a: @url(x}) } c",
            "a: myurl(x}) } c",
            "a: 10url(x}) } c",
            "a: \\75 rl(x}) } c",
            "a: u\\72l(x}) } c",
            "a: #u\\72l(x}) } c",
            "a: \0url(x}) } c",
            "a: 'x\\\n}' } c",
            "a: 'x\\41\n}' } c",
            "a: 'x\\\r\n}' } c",
            "a: 'x\n} c",
            "a: \"x\\\"}\" } c",
            "a: /* } */ b } c",
            "a: [ } ] ( } ) } c",
            "a: ] ) } c",
            "a: \\\n} c",
            "a: x\\",
            "a: 'x\\",
            "a: url(x\\",
            "a: \\75 rl(x\\",
            "a: url(a\\\nb}) } c",
            "a: url(a b}) } c",
            "a: url(a\"}) } c",
            "a: f\\(x}) } c",
        ] {
            passes_alike(css);
        }
        // Short random texts made of what decides where blocks end.
        let bytes = b"u r l ( ) { } [ ] \" ' \\ / * # @ 7 5 \n \r \0 a - : ;";
        let parts: Vec<u8> = bytes.iter().copied().filter(|&b| b != b' ').collect();
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut css = String::new();
        for _ in 0..200_000 {
            css.clear();
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut r = seed;
            for _ in 0..(r % 16) + 1 {
                r = r.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                css.push(char::from(parts[(r >> 33) as usize % parts.len()]));
            }
            passes_alike(&css);
        }
    }
}
