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
//! - `values`, `color` and `grid`: reading values, and working out
//!   computed ones.
//! - `sheet` and `shorthand`: rules, declarations, `@media` and
//!   `@keyframes`.
//! - `selector` and `bloom`: matching selectors right to left, with a
//!   Bloom filter of ancestors to skip most rules at once.
//! - `anim`: `@keyframes`, easing, `transform` functions, and each
//!   element's animations.
//! - `hints`: old HTML attributes that set style, like `cellspacing`.
//! - `cascade`: picking the winning declaration for each property.
//! - `style`: computed styles, inheritance and initial values.
//! - `styler`: styling a page level by level on prism-core beams, with
//!   style sharing and restyling only what changed.

mod anim;
mod bloom;
mod cascade;
mod color;
mod decor;
mod grid;
mod hints;
mod inline;
mod layers;
mod lexer;
mod media;
mod props;
mod selector;
mod shapes;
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
pub use inline::{inline_value, is_property, with_inline_value};
pub use props::{COUNT, Prop, kw};
pub use shapes::clip_inset;
pub use sheet::{Declarations, Sheet};
pub use style::ComputedStyle;
pub use styler::{Container, Pseudos, Report, Styler};
pub use values::{
    Family, FontSizes, Fonts, GENERIC_FAMILIES, SAFE, UNSAFE, Unit, Value, Wide, intrinsic_sides,
};
pub use vars::Customs;

use prism_dom::{Dom, NodeId, NodeKind};

/// Every element in `dom` that matches the selector list `selectors`, in
/// page order, like `querySelectorAll`. A list that does not parse
/// matches nothing.
pub fn select(dom: &Dom, selectors: &str) -> Vec<NodeId> {
    select_in(dom, Dom::ROOT, selectors).unwrap_or_default()
}

/// Every element inside `root` that matches, or `None` for a selector list
/// that does not parse.
pub fn select_in(dom: &Dom, root: NodeId, selectors: &str) -> Option<Vec<NodeId>> {
    let list = selector::parse_list(&lexer::tokenize(selectors))?;
    let found = dom.descendants(root).filter(|&n| fits(dom, n, &list));
    Some(found.collect())
}

/// Whether `node` matches the selector list, or `None` for one that does
/// not parse.
pub fn matches(dom: &Dom, node: NodeId, selectors: &str) -> Option<bool> {
    let list = selector::parse_list(&lexer::tokenize(selectors))?;
    Some(fits(dom, node, &list))
}

fn fits(dom: &Dom, node: NodeId, list: &[selector::Selector]) -> bool {
    dom.kind(node) == NodeKind::Element && list.iter().any(|s| s.matches(node, dom))
}

/// Whether a `@supports` condition holds: `(display: grid)`, or a plain
/// declaration.
pub fn supports_holds(text: &str) -> bool {
    let tokens = lexer::tokenize(text);
    media::supports(&tokens) || {
        let tokens = lexer::tokenize(&format!("({text})"));
        media::supports(&tokens)
    }
}

/// Whether a media query list, like a `<source>`'s `media`, holds for a
/// window `width` by `height` pixels.
pub fn media_query_holds(text: &str, [width, height]: [f32; 2]) -> bool {
    media::media_holds(text, media::Window { width, height })
}
