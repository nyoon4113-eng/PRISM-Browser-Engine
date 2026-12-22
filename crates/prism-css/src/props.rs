// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The property table. The build script writes most of this module from
//! `properties.txt`: the [`Prop`] names, one [`Info`] row per longhand, the
//! shorthands, the name lookup, a getter per property on `ComputedStyle`,
//! and the keyword numbers in [`kw`].

use crate::style::ComputedStyle;
use crate::values::{Type, Value};
use std::sync::LazyLock;

/// The facts about one longhand, from its row in the table.
pub(crate) struct Info {
    pub name: &'static str,
    /// Whether children take this value from their parent by default.
    pub inherited: bool,
    /// The value an element has when nothing sets it, as CSS text.
    pub initial: &'static str,
    pub ty: Type,
}

/// How a shorthand splits its value among its longhands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Split {
    /// One to four values for top, right, bottom and left, like `margin`.
    Box4,
    /// One or two values, like `overflow`.
    Pair,
    /// A width, a style and a color, in any order, like `border-top`.
    Side,
    /// [`Split::Side`] for all four sides at once.
    Border,
    /// [`Split::Side`] for two sides facing each other: `border-block`.
    Sides,
    /// One value for each longhand, in any order, like `flex-flow`.
    Any,
    /// `flex`: a grow factor, a shrink factor and a basis.
    Flex,
    /// A start and an end with a `/` between them, like `grid-row`.
    Slash,
    /// `container`: a name, then maybe `/` and a type.
    Container,
    /// `list-style`: a position, a marker type and an image, in any order;
    /// a `none` is the type's or the image's, whichever is not given.
    ListStyle,
    /// `white-space`: one word for what becomes of spaces and whether
    /// lines wrap, or the two longhands' words in either order.
    WhiteSpace,
    /// `text-box`: which ends to trim and to what, in either order;
    /// both ends when only the second is given.
    TextBox,
    /// `font`: a style and a weight in either order, a size, maybe `/` and
    /// a line height, then the family.
    Font,
    /// `background`: layers of images, positions and the like, and a
    /// color in the last layer. Only the color has a longhand so far.
    Background,
    /// `animation`: animations separated by commas, each a name, times,
    /// an easing and keywords in any order.
    Animation,
    /// `place-items` and friends: an `align-` value, then maybe a
    /// `justify-` one (else the same word again).
    Place,
    /// `grid-area`: up to four grid lines with `/` between them.
    Area,
    /// `grid-template`: rows, columns and areas.
    Template,
    /// `grid`: a `grid-template`, or rows and columns with `auto-flow`.
    Grid,
}

pub(crate) struct Shorthand {
    pub split: Split,
    pub longhands: &'static [Prop],
}

/// What a property name in CSS refers to.
pub(crate) enum Name {
    Long(Prop),
    Short(&'static Shorthand),
}

include!(concat!(env!("OUT_DIR"), "/properties.rs"));

impl Prop {
    pub fn name(self) -> &'static str {
        self.info().name
    }

    /// Whether children take this value from their parent by default.
    pub fn inherited(self) -> bool {
        self.info().inherited
    }

    pub(crate) fn info(self) -> &'static Info {
        &INFO[self as usize]
    }

    /// Finds a longhand by its name, in any case.
    pub fn from_name(name: &str) -> Option<Prop> {
        match lookup(&name.to_ascii_lowercase())? {
            Name::Long(prop) => Some(prop),
            Name::Short(_) => None,
        }
    }

    /// The initial value, read once from the table.
    pub(crate) fn initial(self) -> &'static Value {
        &INITIAL[self as usize]
    }
}

/// Every longhand's initial value, read from the table's text.
static INITIAL: LazyLock<Vec<Value>> = LazyLock::new(|| {
    INFO.iter()
        .map(|info| {
            let toks = crate::tokens::tokenize(info.initial);
            let mut input = crate::values::Input::new(&toks);
            info.ty
                .parse(&mut input)
                .filter(|_| input.at_end())
                .unwrap_or_else(|| panic!("bad initial value for {}", info.name))
        })
        .collect()
});
