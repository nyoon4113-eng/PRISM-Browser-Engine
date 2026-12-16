// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's style stage. It reads CSS and works out the style of every
//! element in a Tiny DOM page.
//!
//! The parts, in the order the work flows:
//!
//! - `lexer` and `tokens`: split CSS text into tokens, as the CSS Syntax
//!   spec says to.
//! - `props`: the property table, written by `build.rs` from
//!   `properties.txt`. Adding a property is one row there.
//! - `values`, `color`, `grid`, `decor` (shadows and gradients) and
//!   `content` (the text of `::before` and `::after`): reading values,
//!   and working out computed ones.
//! - `sheet` and `shorthand`: rules, declarations, `@media` and
//!   `@keyframes`.
//! - `selector` and `bloom`: matching selectors right to left, with a
//!   Bloom filter of ancestors to skip most rules at once.
//! - `anim`: `@keyframes`, easing, `transform` functions, and each
//!   element's animations.
//! - `vars`: custom properties (`--name`) and `var()`, swapped in when
//!   an element's style is worked out.
//! - `hints`: old HTML attributes that set style, like `cellspacing`.
//! - `cascade`: picking the winning declaration for each property.
//! - `style`: computed styles, inheritance and initial values.
//! - `styler`: styling a page level by level on prism-core beams, with
//!   style sharing and restyling only what changed. `::before` and
//!   `::after` are styled when layout asks for them.

mod anim;
mod bloom;
mod cascade;
mod color;
mod content;
mod decor;
mod grid;
mod hints;
mod layers;
mod lexer;
mod props;
mod selector;
mod shadow;
mod sheet;
mod shorthand;
mod style;
mod styler;
mod tokens;
mod values;
mod vars;

pub use anim::{Animation, Easing, Frames, Func, Jump, Keyframe};
pub use color::Color;
pub use decor::{Extent, Gradient, Image, REACH, Shadow, Shape, Stop};
pub use grid::{Areas, Breadth, Grid, Line, Repeat, Size, Track};
pub use props::{COUNT, Prop, kw};
pub use selector::{AFTER, BEFORE};
pub use sheet::{Declarations, Sheet};
pub use style::ComputedStyle;
pub use styler::{Report, Styler};
pub use values::{Family, SAFE, UNSAFE, Unit, Value, Wide};
pub use vars::Pending;

use prism_dom::{Dom, NodeId, NodeKind};

/// Every element in `dom` that matches the selector list `selectors`, in
/// page order, like `querySelectorAll`. A list that does not parse
/// matches nothing.
pub fn select(dom: &Dom, selectors: &str) -> Vec<NodeId> {
    let Some(list) = selector::parse_list(&tokens::tokenize(selectors)) else {
        return Vec::new();
    };
    dom.descendants(Dom::ROOT)
        .filter(|&n| {
            dom.kind(n) == NodeKind::Element
                && list
                    .iter()
                    .any(|s| s.pseudo == selector::ELEMENT && s.matches(n, dom))
        })
        .collect()
}
