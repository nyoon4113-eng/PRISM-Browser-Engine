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

/// One CSS token.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tok {
    Ident(Box<str>),
    /// A function name, like `rgb` in `rgb(`. Its arguments and a
    /// [`Tok::Close`] follow.
    Function(Box<str>),
    AtKeyword(Box<str>),
    /// `#name`. `id` says whether it could be an id selector.
    Hash {
        name: Box<str>,
        id: bool,
    },
    Str(Box<str>),
    /// `url(...)` written without quotes.
    Url(Box<str>),
    Number {
        value: f32,
        int: bool,
    },
    /// A percentage, like `50` in `50%`.
    Percent(f32),
    Dimension {
        value: f32,
        unit: Box<str>,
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
    let text = |s: &str| Box::from(s);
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
