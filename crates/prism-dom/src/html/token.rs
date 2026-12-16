// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The tokenizer: splits a page into start tags, end tags, text,
//! comments and doctypes, following the HTML spec's tokenizer states.
//!
//! The spec describes about 80 states, one character at a time. Most of
//! them only decide where a token ends, so this reads a whole token at
//! once: a run of text up to the next `<`, a tag up to its `>`. Text and
//! names borrow from the page whenever nothing in them needs changing.

use crate::refs::decode;
use std::borrow::Cow;

/// A tag's attributes, in order, the first of any repeated name kept.
pub type Attrs<'a> = Vec<(Cow<'a, str>, Cow<'a, str>)>;

#[derive(Debug)]
pub enum Token<'a> {
    Start {
        name: Cow<'a, str>,
        attrs: Attrs<'a>,
        /// Ends in `/>`.
        closed: bool,
    },
    End(Cow<'a, str>),
    Text(Cow<'a, str>),
    /// A U+0000 in ordinary text, which the tree builder drops or
    /// replaces depending on where it is.
    Null,
    Comment(Cow<'a, str>),
    /// `<?target data>`.
    Pi(&'a str, Cow<'a, str>),
    Doctype(Doctype),
    Eof,
}

#[derive(Debug, Default)]
pub struct Doctype {
    pub name: Option<String>,
    pub public: Option<String>,
    pub system: Option<String>,
    /// The doctype is broken enough that the page is read in quirks mode.
    pub quirks: bool,
}

/// How text is read: set by the tree builder after tags like `<title>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Data,
    /// `<title>`, `<textarea>`: text with character references.
    RcData,
    /// `<style>`, `<xmp>`, `<iframe>`, `<noembed>`, `<noframes>`.
    RawText,
    Script,
    /// `<plaintext>`: everything after is text.
    PlainText,
}

pub struct Tokenizer<'a> {
    input: &'a str,
    pos: usize,
    pub state: State,
    /// The tag whose end tag ends `RcData`, `RawText` or `Script` text, or
    /// `""` for none.
    pub end_tag: &'static str,
    /// The current node is SVG or MathML, where `<![CDATA[` is text.
    pub cdata: bool,
}

const fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0c' | b' ')
}

impl<'a> Tokenizer<'a> {
    pub fn new(input: &'a str) -> Self {
        Self {
            input,
            pos: 0,
            state: State::Data,
            end_tag: "",
            cdata: false,
        }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    pub fn next(&mut self) -> Token<'a> {
        let rest = self.rest();
        if rest.is_empty() {
            return Token::Eof;
        }
        match self.state {
            State::Data => self.data(rest),
            State::PlainText => {
                self.pos = self.input.len();
                Token::Text(nulls(Cow::Borrowed(rest)))
            }
            State::RcData | State::RawText | State::Script => {
                let end = match self.state {
                    // A fragment read as a `<script>`'s or `<textarea>`'s
                    // contents has no end tag to look for.
                    _ if self.end_tag.is_empty() => rest.len(),
                    State::Script => script_end(rest),
                    _ => end_tag_at(rest, 0, self.end_tag).unwrap_or(rest.len()),
                };
                if end == 0 {
                    self.state = State::Data;
                    return self.data(rest);
                }
                self.pos += end;
                let text = &rest[..end];
                let text = match self.state {
                    State::RcData => decode(text, false),
                    _ => Cow::Borrowed(text),
                };
                Token::Text(nulls(text))
            }
        }
    }

    fn data(&mut self, rest: &'a str) -> Token<'a> {
        let b = rest.as_bytes();
        match b[0] {
            b'<' => self.markup(rest),
            0 => {
                self.pos += 1;
                Token::Null
            }
            _ => {
                let mut end = rest.find('<').unwrap_or(rest.len());
                if b[..end].contains(&0) {
                    end = b.iter().position(|&c| c == 0).unwrap_or(end);
                }
                self.pos += end;
                Token::Text(decode(&rest[..end], false))
            }
        }
    }

    /// A `<` and whatever it starts.
    fn markup(&mut self, rest: &'a str) -> Token<'a> {
        let b = rest.as_bytes();
        match b.get(1) {
            Some(c) if c.is_ascii_alphabetic() => self.tag(rest, false),
            Some(b'/') => match b.get(2) {
                Some(c) if c.is_ascii_alphabetic() => self.tag(rest, true),
                Some(b'>') => {
                    self.pos += 3;
                    self.next()
                }
                None => {
                    self.pos += 2;
                    Token::Text(Cow::Borrowed("</"))
                }
                Some(_) => self.bogus_comment(&rest[2..], 2),
            },
            Some(b'!') => self.declaration(rest),
            Some(b'?') => self.question(rest),
            _ => {
                self.pos += 1;
                Token::Text(Cow::Borrowed("<"))
            }
        }
    }

    /// `<?`: a processing instruction if a plain name follows (letters,
    /// digits, `_` and `-`, not starting with a digit, `-` or `xml`), or
    /// else a comment. A processing instruction cut off by the end of the
    /// page is dropped.
    fn question(&mut self, rest: &'a str) -> Token<'a> {
        let b = rest.as_bytes();
        let end = 2 + b[2..]
            .iter()
            .position(|&c| !(c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
            .unwrap_or(b.len() - 2);
        let target = &rest[2..end];
        let plain = target.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && !target
                .get(..3)
                .is_some_and(|x| x.eq_ignore_ascii_case("xml"));
        match b.get(end) {
            _ if b.len() == 2 => self.drop_rest(),
            None if plain => self.drop_rest(),
            Some(b'>') if plain => {
                self.pos += end + 1;
                Token::Pi(target, Cow::Borrowed(""))
            }
            Some(&c) if plain && (c == b'?' || is_space(c)) => {
                let from = end + b[end..].iter().take_while(|&&c| is_space(c)).count();
                let Some(gt) = rest[from..].find('>') else {
                    return self.drop_rest();
                };
                self.pos += from + gt + 1;
                let data = &rest[from..from + gt];
                let data = data.strip_suffix('?').unwrap_or(data);
                Token::Pi(target, nulls(Cow::Borrowed(data)))
            }
            _ => self.bogus_comment(&rest[1..], 1),
        }
    }

    fn drop_rest(&mut self) -> Token<'a> {
        self.pos = self.input.len();
        Token::Eof
    }

    /// A comment from a broken tag, up to the next `>`.
    fn bogus_comment(&mut self, text: &'a str, skip: usize) -> Token<'a> {
        let end = text.find('>').unwrap_or(text.len());
        self.pos += skip + (end + 1).min(text.len());
        Token::Comment(nulls(Cow::Borrowed(&text[..end])))
    }

    /// `<!--`, `<!DOCTYPE`, `<![CDATA[`, or a bogus comment.
    fn declaration(&mut self, rest: &'a str) -> Token<'a> {
        if let Some(r) = rest.strip_prefix("<!--") {
            let (text, used) = comment(r);
            self.pos += 4 + used;
            return Token::Comment(nulls(Cow::Borrowed(text)));
        }
        let word = rest.get(2..9);
        if word.is_some_and(|w| w.eq_ignore_ascii_case("doctype")) {
            let (doctype, used) = doctype(&rest.as_bytes()[9..]);
            self.pos += 9 + used;
            return Token::Doctype(doctype);
        }
        if word == Some("[CDATA[") && self.cdata {
            let r = &rest[9..];
            let end = r.find("]]>");
            self.pos += 9 + end.map_or(r.len(), |e| e + 3);
            let text = &r[..end.unwrap_or(r.len())];
            if text.is_empty() {
                return self.next();
            }
            return Token::Text(Cow::Borrowed(text));
        }
        self.bogus_comment(&rest[2..], 2)
    }

    /// A start or end tag; `rest` starts at its `<`.
    fn tag(&mut self, rest: &'a str, end: bool) -> Token<'a> {
        let b = rest.as_bytes();
        let start = if end { 2 } else { 1 };
        let name_end = start
            + b[start..]
                .iter()
                .position(|&c| is_space(c) || c == b'/' || c == b'>')
                .unwrap_or(b.len() - start);
        let name = lower(&rest[start..name_end]);
        let mut at = name_end;
        let mut attrs = Attrs::new();
        let mut closed = false;
        loop {
            while at < b.len() && is_space(b[at]) {
                at += 1;
            }
            let Some(&c) = b.get(at) else {
                // The page ended inside the tag: it is dropped.
                self.pos = self.input.len();
                return Token::Eof;
            };
            match c {
                b'>' => {
                    at += 1;
                    break;
                }
                b'/' => {
                    at += 1;
                    if b.get(at) == Some(&b'>') {
                        closed = true;
                        at += 1;
                        break;
                    }
                }
                _ => {
                    let Some(next) = attribute(rest, at, &mut attrs) else {
                        self.pos = self.input.len();
                        return Token::Eof;
                    };
                    at = next;
                }
            }
        }
        self.pos += at;
        match end {
            true => Token::End(name),
            false => Token::Start {
                name,
                attrs,
                closed,
            },
        }
    }
}

/// Reads one attribute starting at `at`, adds it unless its name was
/// seen already, and returns where the tag goes on, or `None` if the
/// page ends first.
fn attribute<'a>(s: &'a str, at: usize, attrs: &mut Attrs<'a>) -> Option<usize> {
    let b = s.as_bytes();
    // A name can start with `=`, and holds anything up to a space, `/`,
    // `>` or `=`.
    let name_end = at
        + 1
        + b[at + 1..]
            .iter()
            .position(|&c| is_space(c) || matches!(c, b'/' | b'>' | b'='))
            .unwrap_or(b.len() - at - 1);
    let name = lower(&s[at..name_end]);
    let mut i = name_end;
    while i < b.len() && is_space(b[i]) {
        i += 1;
    }
    let mut value = Cow::Borrowed("");
    if b.get(i) == Some(&b'=') {
        i += 1;
        while i < b.len() && is_space(b[i]) {
            i += 1;
        }
        match b.get(i) {
            Some(&q @ (b'"' | b'\'')) => {
                let close = i + 1 + b[i + 1..].iter().position(|&c| c == q)?;
                value = nulls(decode(&s[i + 1..close], true));
                i = close + 1;
            }
            Some(b'>') | None => {}
            Some(_) => {
                let end = i + b[i..]
                    .iter()
                    .position(|&c| is_space(c) || c == b'>')
                    .unwrap_or(b.len() - i);
                value = nulls(decode(&s[i..end], true));
                i = end;
            }
        }
    }
    if i >= b.len() {
        return None;
    }
    if attrs.iter().all(|(n, _)| *n != name) {
        attrs.push((name, value));
    }
    Some(i)
}

/// Reads a comment after its `<!--`: its text and the bytes used.
fn comment(s: &str) -> (&str, usize) {
    for start in ["->", ">"] {
        if s.starts_with(start) {
            return ("", start.len());
        }
    }
    let mut from = 0;
    while let Some(at) = s[from..].find("--").map(|at| at + from) {
        for end in [">", "!>"] {
            if s[at + 2..].starts_with(end) {
                return (&s[..at], at + 2 + end.len());
            }
        }
        from = at + 1;
    }
    // The page ended inside the comment.
    let text = ["--!", "--", "-"].iter().find_map(|t| s.strip_suffix(t));
    (text.unwrap_or(s), s.len())
}

/// Reads a doctype after `<!DOCTYPE`, following the spec's doctype
/// states: its parts and the bytes used.
fn doctype(b: &[u8]) -> (Doctype, usize) {
    let mut d = Doctype::default();
    let end = b.iter().position(|&c| c == b'>');
    let used = end.map_or(b.len(), |e| e + 1);
    // Every doctype state ends at `>`, and at the end of the page with
    // quirks on.
    let s = &b[..end.unwrap_or(b.len())];
    let eof = end.is_none();
    let mut i = 0;
    let skip = |i: &mut usize| {
        while *i < s.len() && is_space(s[*i]) {
            *i += 1;
        }
    };
    skip(&mut i);
    if i == s.len() {
        d.quirks = true;
        return (d, used);
    }
    let start = i;
    while i < s.len() && !is_space(s[i]) {
        i += 1;
    }
    d.name = Some(text(&s[start..i]).to_ascii_lowercase());
    skip(&mut i);
    if i == s.len() {
        d.quirks = eof;
        return (d, used);
    }
    let keyword = s.get(i..i + 6).map(<[u8]>::to_ascii_lowercase);
    let public = match keyword.as_deref() {
        Some(b"public") => true,
        Some(b"system") => false,
        _ => {
            d.quirks = true;
            return (d, used);
        }
    };
    i += 6;
    // A quoted id; `None` if the next thing is not a quote.
    let quoted = |i: &mut usize| -> Option<(String, bool)> {
        let q = *s.get(*i).filter(|&&q| q == b'"' || q == b'\'')?;
        let close = s[*i + 1..].iter().position(|&c| c == q);
        let id = text(&s[*i + 1..close.map_or(s.len(), |c| *i + 1 + c)]);
        *i = close.map_or(s.len(), |c| *i + 2 + c);
        Some((id, close.is_some()))
    };
    skip(&mut i);
    let Some((id, ok)) = quoted(&mut i) else {
        d.quirks = true;
        return (d, used);
    };
    let ok = ok && !eof;
    if public {
        d.public = Some(id);
        if !ok {
            d.quirks = true;
            return (d, used);
        }
        skip(&mut i);
        match quoted(&mut i) {
            Some((id, ok)) => {
                d.system = Some(id);
                d.quirks = !ok || eof;
            }
            None => d.quirks = i < s.len() || eof,
        }
    } else {
        d.system = Some(id);
        d.quirks = !ok;
    }
    (d, used)
}

/// Bytes from a doctype as text, a U+0000 made U+FFFD.
fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace('\0', "\u{fffd}")
}

/// Where the end tag `</tag` (any case, then a space, `/` or `>`) is
/// first found at or after `from`.
fn end_tag_at(s: &str, mut from: usize, tag: &str) -> Option<usize> {
    let (b, n) = (s.as_bytes(), tag.len());
    loop {
        let at = from + s[from..].find("</")?;
        let name = b.get(at + 2..at + 2 + n);
        let next = b.get(at + 2 + n).copied();
        if name.is_some_and(|t| t.eq_ignore_ascii_case(tag.as_bytes()))
            && next.is_some_and(|c| is_space(c) || c == b'/' || c == b'>')
        {
            return Some(at);
        }
        from = at + 1;
    }
}

/// Where a script's text ends: its `</script>`, minding the spec's
/// "escaped" states, where `<!--<script>` hides a `</script>` until `-->`.
fn script_end(s: &str) -> usize {
    let b = s.as_bytes();
    let is_tag = |at: usize, close: bool| {
        let n = at + 1 + usize::from(close);
        b.get(n..n + 6)
            .is_some_and(|t| t.eq_ignore_ascii_case(b"script"))
            && b.get(n + 6)
                .is_some_and(|&c| is_space(c) || c == b'/' || c == b'>')
    };
    // 0: plain script; 1: after `<!--`; 2: after `<!--<script>`.
    let (mut mode, mut i, mut dashes) = (0, 0, 0);
    while i < b.len() {
        if mode == 0 {
            // Plain script: only a `<` can change anything.
            match s[i..].find('<') {
                Some(at) => i += at,
                None => break,
            }
        }
        let c = b[i];
        match (mode, c) {
            (0, b'<') if b[i + 1..].starts_with(b"!--") => {
                (mode, dashes) = (1, 2);
                i += 4;
                continue;
            }
            (0 | 1, b'<') if b.get(i + 1) == Some(&b'/') && is_tag(i, true) => return i,
            (1, b'<') if is_tag(i, false) => {
                mode = 2;
                i += 8;
                dashes = 0;
                continue;
            }
            (2, b'<') if b.get(i + 1) == Some(&b'/') && is_tag(i, true) => {
                mode = 1;
                i += 9;
                dashes = 0;
                continue;
            }
            (1 | 2, b'-') => dashes += 1,
            (1 | 2, b'>') if dashes >= 2 => (mode, dashes) = (0, 0),
            (1 | 2, _) => dashes = 0,
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// `s` lowercased, borrowed if it already is, with U+0000 made U+FFFD.
fn lower(s: &str) -> Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase() || b == 0) {
        Cow::Owned(s.to_ascii_lowercase().replace('\0', "\u{fffd}"))
    } else {
        Cow::Borrowed(s)
    }
}

/// `s` with each U+0000 made U+FFFD.
fn nulls(s: Cow<'_, str>) -> Cow<'_, str> {
    if s.as_bytes().contains(&0) {
        Cow::Owned(s.replace('\0', "\u{fffd}"))
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(page: &str) -> Vec<String> {
        let mut t = Tokenizer::new(page);
        let mut out = Vec::new();
        loop {
            match t.next() {
                Token::Eof => return out,
                tok => out.push(format!("{tok:?}")),
            }
        }
    }

    #[test]
    fn tags_and_attributes() {
        assert_eq!(
            tokens("<A HREF='x&amp;y' b=c d/><br/></P x>"),
            [
                r#"Start { name: "a", attrs: [("href", "x&y"), ("b", "c"), ("d", "")], closed: true }"#,
                r#"Start { name: "br", attrs: [], closed: true }"#,
                r#"End("p")"#,
            ]
        );
        assert_eq!(
            tokens("<a b"),
            Vec::<String>::new(),
            "a tag cut off is dropped"
        );
    }

    #[test]
    fn comments_and_doctypes() {
        assert_eq!(
            tokens("<!--a--!><!--->"),
            [r#"Comment("a")"#, r#"Comment("")"#]
        );
        assert_eq!(tokens("<?php x?>"), [r#"Pi("php", "x")"#]);
        assert_eq!(tokens("<?xml x?>"), [r#"Comment("?xml x?")"#]);
        assert_eq!(tokens("<?1 x>"), [r#"Comment("?1 x")"#]);
        let d = |s: &str| doctype(s.as_bytes()).0;
        let html = d(" html>");
        assert_eq!((html.name.as_deref(), html.quirks), (Some("html"), false));
        let old = d(" HTML PUBLIC \"-//W3C//DTD HTML 4.01//EN\" 'x'>");
        assert_eq!(old.public.as_deref(), Some("-//W3C//DTD HTML 4.01//EN"));
        assert_eq!((old.system.as_deref(), old.quirks), (Some("x"), false));
        assert!(d(" html bogus>").quirks);
        assert!(d(">").quirks);
    }

    #[test]
    fn script_ends() {
        assert_eq!(script_end("a</script>"), 1);
        assert_eq!(script_end("<!--<script></script>--></script>"), 24);
        assert_eq!(script_end("<!--</script>"), 4);
        assert_eq!(script_end("</scripts></script\t"), 10);
        assert_eq!(script_end("<!-->x</script>"), 6);
    }
}
