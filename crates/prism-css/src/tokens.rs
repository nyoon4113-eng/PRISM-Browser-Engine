// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Splits CSS text into tokens. This is the only place PRISM uses the
//! `cssparser` crate: it turns its tokens into PRISM's own flat list.
//!
//! Blocks are kept flat. A function like `rgb(` or an opening `(`, `[` or
//! `{` is followed by the tokens inside it and then one [`Tok::Close`], so
//! the rest of PRISM never has to deal with `cssparser`'s types.

use cssparser::{ParseError, Parser, ParserInput, Token};
use std::fmt;
use std::ops::Deref;

/// A token's text. Names in CSS are almost always short, so text of up to
/// [`SHORT`] bytes is kept inside the token and only longer text goes on
/// the heap: a page's sheets then need one allocation per long word
/// instead of one per word, and allocating was a third of reading them.
#[derive(Clone)]
pub(crate) enum Text {
    Short(u8, [u8; SHORT]),
    Long(Box<str>),
}

/// The most bytes [`Text`] keeps inline: as many as fit beside its tag and
/// length in the 24 bytes a `Box<str>` and its tag take anyway.
const SHORT: usize = 22;

impl Deref for Text {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            // SAFETY: `Short` is only made by `From<&str>` below, from the
            // whole of a `&str`'s bytes, so its first `n` bytes are valid
            // UTF-8.
            Text::Short(n, bytes) => unsafe {
                std::str::from_utf8_unchecked(&bytes[..*n as usize])
            },
            Text::Long(s) => s,
        }
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Text {
        if s.len() > SHORT {
            return Text::Long(s.into());
        }
        let mut bytes = [0; SHORT];
        bytes[..s.len()].copy_from_slice(s.as_bytes());
        Text::Short(s.len() as u8, bytes)
    }
}

impl Text {
    /// The text on the heap, for keeping after the tokens are gone.
    pub(crate) fn boxed(&self) -> Box<str> {
        Box::from(&**self)
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self)
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Text) -> bool {
        **self == **other
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

/// One CSS token.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tok {
    Ident(Text),
    /// A function name, like `rgb` in `rgb(`. Its arguments and a
    /// [`Tok::Close`] follow.
    Function(Text),
    AtKeyword(Text),
    /// `#name`. `id` says whether it could be an id selector.
    Hash {
        name: Text,
        id: bool,
    },
    Str(Text),
    /// `url(...)` written without quotes.
    Url(Text),
    Number {
        value: f32,
        int: bool,
    },
    /// A percentage, like `50` in `50%`.
    Percent(f32),
    Dimension {
        value: f32,
        unit: Text,
    },
    Delim(char),
    Colon,
    Semicolon,
    Comma,
    /// `~=`, `|=`, `^=`, `$=` or `*=`, by its first character.
    Match(char),
    Space,
    /// `(`, `[` or `{`. The tokens inside and a [`Tok::Close`] follow.
    Open(char),
    Close,
    /// Something broken, like a string that ends at a new line.
    Bad,
}

/// Splits `css` into tokens. Comments are dropped.
pub(crate) fn tokenize(css: &str) -> Vec<Tok> {
    let mut input = ParserInput::new(css);
    let mut parser = Parser::new(&mut input);
    let mut out = Vec::new();
    read(&mut parser, &mut out);
    out
}

fn read(parser: &mut Parser<'_, '_>, out: &mut Vec<Tok>) {
    while let Ok(token) = parser.next_including_whitespace() {
        let tok = convert(token);
        let block = matches!(tok, Tok::Function(_) | Tok::Open(_));
        out.push(tok);
        if block {
            let _ = parser.parse_nested_block(|inner| {
                read(inner, out);
                Ok::<(), ParseError<'_, ()>>(())
            });
            out.push(Tok::Close);
        }
    }
}

fn convert(token: &Token<'_>) -> Tok {
    let text = |s: &str| Text::from(s);
    match token {
        Token::Ident(s) => Tok::Ident(text(s)),
        Token::Function(s) => Tok::Function(text(s)),
        Token::AtKeyword(s) => Tok::AtKeyword(text(s)),
        Token::Hash(s) => Tok::Hash {
            name: text(s),
            id: false,
        },
        Token::IDHash(s) => Tok::Hash {
            name: text(s),
            id: true,
        },
        Token::QuotedString(s) => Tok::Str(text(s)),
        Token::UnquotedUrl(s) => Tok::Url(text(s)),
        Token::Number {
            value, int_value, ..
        } => Tok::Number {
            value: *value,
            int: int_value.is_some(),
        },
        Token::Percentage { unit_value, .. } => Tok::Percent(unit_value * 100.0),
        Token::Dimension { value, unit, .. } => Tok::Dimension {
            value: *value,
            unit: text(unit),
        },
        Token::Delim(c) => Tok::Delim(*c),
        Token::Colon => Tok::Colon,
        Token::Semicolon => Tok::Semicolon,
        Token::Comma => Tok::Comma,
        Token::IncludeMatch => Tok::Match('~'),
        Token::DashMatch => Tok::Match('|'),
        Token::PrefixMatch => Tok::Match('^'),
        Token::SuffixMatch => Tok::Match('$'),
        Token::SubstringMatch => Tok::Match('*'),
        Token::WhiteSpace(_) => Tok::Space,
        Token::ParenthesisBlock => Tok::Open('('),
        Token::SquareBracketBlock => Tok::Open('['),
        Token::CurlyBracketBlock => Tok::Open('{'),
        _ => Tok::Bad,
    }
}
