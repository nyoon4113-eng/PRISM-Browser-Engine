// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! CSS tokens: what [`crate::lexer`] cuts CSS text into.
//!
//! Blocks are kept flat. A function like `rgb(` or an opening `(`, `[` or
//! `{` is followed by the tokens inside it and then one [`Tok::Close`].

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

pub(crate) use crate::lexer::tokenize;
