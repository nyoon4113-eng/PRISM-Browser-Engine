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
    let mut lexer = Lexer {
        s: css,
        b: css.as_bytes(),
        at: 0,
    };
    let mut out = Vec::with_capacity(css.len() / 5);
    lexer.read(&mut out, None);
    out
}

/// Where the reader is in the text.
struct Lexer<'a> {
    s: &'a str,
    b: &'a [u8],
    at: usize,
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

/// Whether byte `b` can't appear in an unquoted URL.
fn bad_in_url(b: u8) -> bool {
    matches!(b, b'\x01'..=b'\x08' | b'\x0B' | b'\x0E'..=b'\x1F' | b'\x7F' | b'"' | b'\'' | b'(')
}

impl<'a> Lexer<'a> {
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
            let Some(tok) = self.next(b) else { continue };
            let closer = match tok {
                Tok::Function(_) | Tok::Open('(') => Some(b')'),
                Tok::Open('[') => Some(b']'),
                Tok::Open(_) => Some(b'}'),
                _ => None,
            };
            out.push(tok);
            if closer.is_some() {
                self.read(out, closer);
                out.push(Tok::Close);
            }
        }
    }

    /// Reads the token that starts with byte `b`, or `None` for a comment.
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
    use super::tokenize;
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
}
