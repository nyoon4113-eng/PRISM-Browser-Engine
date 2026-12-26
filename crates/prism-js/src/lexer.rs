// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The lexer: turns source text into tokens, one at a time.
//!
//! The parser asks for tokens as it needs them. That lets it ask for
//! "the rest of a template literal" after it parses a `${ ... }` part.

use std::fmt;

/// A syntax error, with the line and column where it was found.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntaxError {
    pub message: String,
    pub line: u32,
    pub col: u32,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SyntaxError: {} (line {}, column {})", self.message, self.line, self.col)
    }
}

/// One token.
#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Num(f64),
    /// A whole number with an `n` after it: its digits in base ten.
    Big(String),
    /// A regular expression: its pattern and flags. Only [`Lexer::regex`]
    /// gives these, as only the parser knows when a `/` starts one.
    Regex(String, String),
    /// `#name`, a private name of a class.
    Private(String),
    /// A string literal, already decoded to UTF-16.
    Str(Vec<u16>),
    /// An identifier or keyword. The flag says it was written with a
    /// `\u` escape, so it can never act as a keyword.
    Name(String, bool),
    Punct(&'static str),
    /// A piece of a template literal. `tail` is true for the last piece.
    /// `cooked` is missing when it holds an escape only tagged templates
    /// may have.
    Template {
        cooked: Option<Vec<u16>>,
        raw: Vec<u16>,
        tail: bool,
    },
    Eof,
}

/// Punctuators, longest first, so the lexer always takes the longest match.
const PUNCTS: &[&str] = &[
    ">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "=>", "==", "!=",
    "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
    "<<", ">>", "**", "{", "}", "(", ")", "[", "]", ";", ",", "<", ">", "+", "-", "*", "/", "%",
    "&", "|", "^", "!", "~", "?", ":", "=", ".", "@", "#",
];

/// The lexer's state.
#[derive(Clone)]
pub struct Lexer<'a> {
    src: &'a [char],
    pub pos: usize,
    /// Where the token just read starts.
    pub tok_at: usize,
    line: u32,
    line_start: usize,
    /// True when a line break came before the token just read (for
    /// automatic semicolon insertion).
    pub newline_before: bool,
    /// Line and column where the token just read starts.
    pub tok_line: u32,
    pub tok_col: u32,
}

fn is_line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}
fn is_id_start(c: char) -> bool {
    // Two marks the Unicode table for names leaves out and JavaScript has.
    matches!(c, 'a'..='z' | 'A'..='Z' | '$' | '_')
        || !c.is_ascii()
            && (unicode_ident::is_xid_start(c) || matches!(c, '\u{309B}' | '\u{309C}'))
}
fn is_id_part(c: char) -> bool {
    is_id_start(c)
        || c.is_ascii_digit()
        || !c.is_ascii()
            && (unicode_ident::is_xid_continue(c) || matches!(c, '\u{200C}' | '\u{200D}'))
}

/// A whole number in another base, in base ten.
fn big_text(digits: &str, radix: u32) -> String {
    let mut out = vec![0u8];
    for d in digits.chars() {
        let mut carry = d.to_digit(radix).unwrap_or(0);
        for place in &mut out {
            let n = u32::from(*place) * radix + carry;
            *place = (n % 10) as u8;
            carry = n / 10;
        }
        while carry > 0 {
            out.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    out.iter().rev().map(|d| char::from(b'0' + d)).collect()
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a [char]) -> Self {
        Lexer {
            src,
            pos: 0,
            tok_at: 0,
            line: 1,
            line_start: 0,
            newline_before: false,
            tok_line: 1,
            tok_col: 1,
        }
    }

    fn peek(&self, n: usize) -> char {
        self.src.get(self.pos + n).copied().unwrap_or('\0')
    }
    fn at_end(&self) -> bool {
        self.pos >= self.src.len()
    }
    fn bump(&mut self) -> char {
        let c = self.peek(0);
        self.pos += 1;
        if is_line_end(c) && !(c == '\r' && self.peek(0) == '\n') {
            self.line += 1;
            self.line_start = self.pos;
        }
        c
    }

    /// Makes an error at the current position.
    pub fn error(&self, message: impl Into<String>) -> SyntaxError {
        SyntaxError {
            message: message.into(),
            line: self.line,
            col: (self.pos - self.line_start) as u32 + 1,
        }
    }

    /// Makes an error at the start of the token being read.
    fn error_at_start(&self, message: &str) -> SyntaxError {
        SyntaxError { message: message.into(), line: self.tok_line, col: self.tok_col }
    }

    /// Skips spaces and comments. Notes any line break it crosses.
    fn skip_space(&mut self) -> Result<(), SyntaxError> {
        loop {
            let c = self.peek(0);
            if is_line_end(c) {
                self.newline_before = true;
                self.bump();
            } else if c.is_whitespace() || c == '\u{FEFF}' {
                self.bump();
            } else if c == '/' && self.peek(1) == '/' {
                while !self.at_end() && !is_line_end(self.peek(0)) {
                    self.bump();
                }
            } else if c == '/' && self.peek(1) == '*' {
                self.pos += 2;
                loop {
                    if self.at_end() {
                        return Err(self.error("unterminated comment"));
                    }
                    if self.peek(0) == '*' && self.peek(1) == '/' {
                        self.pos += 2;
                        break;
                    }
                    if is_line_end(self.bump()) {
                        self.newline_before = true;
                    }
                }
            } else if c == '#' && self.peek(1) == '!' && self.pos == 0 {
                while !self.at_end() && !is_line_end(self.peek(0)) {
                    self.bump();
                }
            } else {
                return Ok(());
            };
        }
    }

    /// Reads the next token.
    pub fn token(&mut self) -> Result<Tok, SyntaxError> {
        self.newline_before = false;
        self.skip_space()?;
        self.tok_line = self.line;
        self.tok_at = self.pos;
        self.tok_col = (self.pos - self.line_start) as u32 + 1;
        if self.at_end() {
            return Ok(Tok::Eof);
        }
        let c = self.peek(0);
        if c.is_ascii_digit() || (c == '.' && self.peek(1).is_ascii_digit()) {
            return self.number();
        }
        if c == '"' || c == '\'' {
            return self.string(c);
        }
        if c == '`' {
            self.bump();
            return self.template();
        }
        if is_id_start(c) || c == '\\' {
            return self.name();
        }
        if c == '#' && (is_id_start(self.peek(1)) || self.peek(1) == '\\') {
            self.bump();
            return Ok(match self.name()? {
                Tok::Name(n, _) => Tok::Private(n),
                other => other,
            });
        }
        for p in PUNCTS {
            if p.chars().enumerate().all(|(i, pc)| self.peek(i) == pc) {
                // `?.` followed by a digit is `?` then a number, as in `a?.5:1`.
                if *p == "?." && self.peek(2).is_ascii_digit() {
                    continue;
                }
                self.pos += p.len();
                return Ok(Tok::Punct(p));
            }
        }
        Err(self.error(format!("unexpected character '{c}'")))
    }

    /// Reads the rest of a regular expression, after its first `/`
    /// (`/=` was read as one piece when `eaten` starts with `=`).
    pub fn regex(&mut self, eaten: &str) -> Result<Tok, SyntaxError> {
        let (mut body, mut in_class) = (eaten.to_owned(), false);
        loop {
            let c = self.peek(0);
            if self.at_end() || is_line_end(c) {
                return Err(self.error_at_start("unterminated regular expression"));
            }
            self.bump();
            match c {
                '/' if !in_class => break,
                '[' => in_class = true,
                ']' => in_class = false,
                '\\' if !self.at_end() && !is_line_end(self.peek(0)) => {
                    body.push(c);
                    body.push(self.bump());
                    continue;
                }
                _ => {}
            }
            body.push(c);
        }
        let mut flags = String::new();
        while is_id_part(self.peek(0)) {
            flags.push(self.bump());
        }
        Ok(Tok::Regex(body, flags))
    }

    fn number(&mut self) -> Result<Tok, SyntaxError> {
        let radix = match (self.peek(0), self.peek(1).to_ascii_lowercase()) {
            ('0', 'x') => 16,
            ('0', 'o') => 8,
            ('0', 'b') => 2,
            _ => 10,
        };
        let mut text = String::new();
        let n = if radix != 10 {
            self.pos += 2;
            self.digits(radix, &mut text, true)?;
            if text.is_empty() {
                return Err(self.error("missing digits after number prefix"));
            }
            text.chars()
                .fold(0.0, |acc, d| acc * radix as f64 + d.to_digit(radix).unwrap_or(0) as f64)
        } else if self.peek(0) == '0' && self.peek(1).is_ascii_digit() {
            // An old-style octal like 017, or a decimal like 019 (no `_` in either).
            self.digits(10, &mut text, false)?;
            if text.chars().all(|c| c < '8') {
                text.chars().fold(0.0, |acc, d| acc * 8.0 + (d as u8 - b'0') as f64)
            } else {
                text.parse().unwrap_or(f64::NAN)
            }
        } else {
            // A `_` may not follow a leading 0, as in `0_1`.
            self.digits(10, &mut text, self.peek(0) != '0')?;
            if self.peek(0) == '.' {
                text.push(self.bump());
                self.digits(10, &mut text, true)?;
            }
            if matches!(self.peek(0), 'e' | 'E') {
                text.push(self.bump());
                if matches!(self.peek(0), '+' | '-') {
                    text.push(self.bump());
                }
                let before = text.len();
                self.digits(10, &mut text, true)?;
                if text.len() == before {
                    return Err(self.error("missing exponent"));
                }
            }
            text.parse().map_err(|_| self.error("bad number"))?
        };
        if self.peek(0) == 'n' && !text.contains(['.', 'e', 'E']) {
            self.bump();
            let digits = if radix == 10 { text } else { big_text(&text, radix) };
            return Ok(Tok::Big(digits));
        }
        if is_id_start(self.peek(0)) || self.peek(0).is_ascii_digit() {
            return Err(self.error("identifier starts right after a number"));
        }
        Ok(Tok::Num(n))
    }

    /// Reads digits in a radix. With `seps`, a `_` may stand between two digits.
    fn digits(&mut self, radix: u32, out: &mut String, seps: bool) -> Result<(), SyntaxError> {
        let mut after_digit = false;
        loop {
            let c = self.peek(0);
            after_digit = if c.is_digit(radix) {
                out.push(self.bump());
                true
            } else if c == '_' && seps && after_digit && self.peek(1).is_digit(radix) {
                self.bump();
                false
            } else if c == '_' {
                return Err(self.error("misplaced numeric separator"));
            } else {
                return Ok(());
            }
        }
    }

    fn hex(&mut self, count: usize) -> Result<u32, SyntaxError> {
        let mut v = 0;
        for _ in 0..count {
            let d = self.peek(0).to_digit(16).ok_or_else(|| self.error("bad escape"))?;
            self.bump();
            v = v * 16 + d;
        }
        Ok(v)
    }

    /// Reads the part after a `\` in a string or template: pushes the
    /// UTF-16 units it stands for.
    fn escape(&mut self, out: &mut Vec<u16>, template: bool) -> Result<(), SyntaxError> {
        let c = self.bump();
        let simple = match c {
            'n' => Some('\n'),
            't' => Some('\t'),
            'r' => Some('\r'),
            'b' => Some('\u{8}'),
            'f' => Some('\u{c}'),
            'v' => Some('\u{b}'),
            _ => None,
        };
        if let Some(s) = simple {
            out.push(s as u16);
        } else if c == 'x' {
            out.push(self.hex(2)? as u16);
        } else if c == 'u' {
            let cp = self.unicode_escape()?;
            let mut buf = [0; 2];
            match char::from_u32(cp) {
                Some(ch) => out.extend_from_slice(ch.encode_utf16(&mut buf)),
                None => out.push(cp as u16), // a lone surrogate
            }
        } else if c == '\r' {
            if self.peek(0) == '\n' {
                self.bump();
            }
        } else if is_line_end(c) {
            // A line continuation adds nothing.
        } else if c.is_digit(8) {
            if c == '0' && !self.peek(0).is_ascii_digit() {
                out.push(0);
            } else if template {
                return Err(self.error("octal escapes are not allowed in templates"));
            } else {
                let mut v = c as u32 - '0' as u32;
                let max = if c <= '3' { 2 } else { 1 };
                for _ in 0..max {
                    match self.peek(0).to_digit(8) {
                        Some(d) => {
                            self.bump();
                            v = v * 8 + d;
                        }
                        None => break,
                    }
                }
                out.push(v as u16);
            }
        } else if (c == '8' || c == '9') && template {
            return Err(self.error("\\8 and \\9 are not allowed in templates"));
        } else {
            let mut buf = [0; 2];
            out.extend_from_slice(c.encode_utf16(&mut buf));
        }
        Ok(())
    }

    /// Reads `XXXX` or `{X...}` after `\u`.
    fn unicode_escape(&mut self) -> Result<u32, SyntaxError> {
        if self.peek(0) == '{' {
            self.bump();
            let mut v: u32 = 0;
            let mut any = false;
            while self.peek(0) != '}' {
                let d = self.peek(0).to_digit(16).ok_or_else(|| self.error("bad \\u{} escape"))?;
                self.bump();
                v = v.saturating_mul(16).saturating_add(d);
                any = true;
            }
            self.bump();
            if !any || v > 0x10FFFF {
                return Err(self.error("bad \\u{} escape"));
            }
            Ok(v)
        } else {
            self.hex(4)
        }
    }

    fn string(&mut self, quote: char) -> Result<Tok, SyntaxError> {
        self.bump();
        let mut out = Vec::new();
        loop {
            if self.at_end() {
                return Err(self.error_at_start("unterminated string"));
            }
            let c = self.bump();
            if c == quote {
                return Ok(Tok::Str(out));
            }
            match c {
                '\\' => self.escape(&mut out, false)?,
                '\n' | '\r' => return Err(self.error("line break inside a string")),
                _ => {
                    let mut buf = [0; 2];
                    out.extend_from_slice(c.encode_utf16(&mut buf));
                }
            }
        }
    }

    /// Reads template text up to the next `${` or the closing backtick.
    /// Called after the opening backtick, or after the `}` of a `${...}`.
    pub fn template(&mut self) -> Result<Tok, SyntaxError> {
        let (mut cooked, mut raw) = (Some(Vec::new()), Vec::new());
        loop {
            if self.at_end() {
                return Err(self.error_at_start("unterminated template"));
            }
            let c = self.bump();
            let mut buf = [0; 2];
            match c {
                '`' => return Ok(Tok::Template { cooked, raw, tail: true }),
                '$' if self.peek(0) == '{' => {
                    self.bump();
                    return Ok(Tok::Template { cooked, raw, tail: false });
                }
                '\\' => {
                    let from = self.pos;
                    let mut out = cooked.take().unwrap_or_default();
                    // One bad escape leaves the whole piece without a value.
                    cooked = self.escape(&mut out, true).is_ok().then_some(out);
                    if self.pos == from {
                        self.bump();
                    }
                    raw.push(c as u16);
                    for &c in &self.src[from..self.pos.min(self.src.len())] {
                        raw.extend_from_slice(c.encode_utf16(&mut buf));
                    }
                    if cooked.is_none() {
                        self.skip_raw(&mut raw);
                        let tail = self.src.get(self.pos - 1) == Some(&'`');
                        return Ok(Tok::Template { cooked, raw, tail });
                    }
                }
                '\r' => {
                    // Line breaks in templates always become "\n".
                    if self.peek(0) == '\n' {
                        self.bump();
                    }
                    raw.push(10);
                    cooked.as_mut().expect("read so far").push(10);
                }
                _ => {
                    let units = c.encode_utf16(&mut buf);
                    raw.extend_from_slice(units);
                    cooked.as_mut().expect("read so far").extend_from_slice(units);
                }
            }
        }
    }

    /// The rest of a template piece whose escapes do not read.
    fn skip_raw(&mut self, raw: &mut Vec<u16>) {
        let mut buf = [0; 2];
        while !self.at_end() {
            let c = self.bump();
            if c == '`' {
                return;
            }
            if c == '$' && self.peek(0) == '{' {
                self.bump();
                return;
            }
            raw.extend_from_slice(c.encode_utf16(&mut buf));
            if c == '\\' && !self.at_end() {
                raw.extend_from_slice(self.bump().encode_utf16(&mut buf));
            }
        }
    }

    fn name(&mut self) -> Result<Tok, SyntaxError> {
        let mut s = String::new();
        let mut escaped = false;
        loop {
            let c = self.peek(0);
            if c == '\\' {
                self.bump();
                if self.bump() != 'u' {
                    return Err(self.error("bad escape in name"));
                }
                let cp = self.unicode_escape()?;
                let ch = char::from_u32(cp)
                    .filter(|&ch| if s.is_empty() { is_id_start(ch) } else { is_id_part(ch) });
                s.push(ch.ok_or_else(|| self.error("bad escape in name"))?);
                escaped = true;
            } else if if s.is_empty() { is_id_start(c) } else { is_id_part(c) } {
                s.push(self.bump());
            } else {
                return Ok(Tok::Name(s, escaped));
            }
        }
    }
}
