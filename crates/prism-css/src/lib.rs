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
mod face;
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
pub mod shelf;
mod shorthand;
mod style;
mod styler;
mod tokens;
mod values;
mod vars;

pub use anim::{Animation, Easing, Frames, Func, Jump, Keyframe};
pub use color::Color;
pub use decor::{Extent, Gradient, Image, REACH, Shadow, Shape, Stop};
pub use face::{FontFace, FontSource};
pub use grid::{Areas, Breadth, Grid, Line, Repeat, Size, Track};
pub use inline::{inline_value, is_property, with_inline_value};
pub use props::{COUNT, Prop, kw};
pub use selector::state;
pub use shapes::clip_inset;
pub use sheet::{Declarations, Sheet};
pub use style::ComputedStyle;
pub use styler::{Container, Pseudos, Report, Styler};
pub use values::{
    Family, FontSizes, Fonts, GENERIC_FAMILIES, SAFE, UNSAFE, Unit, Value, Wide, intrinsic_sides,
};
pub use vars::Customs;

use prism_dom::{Atom, Dom, NodeId, NodeKind};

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
    Some(selector::in_scope(dom, root, || {
        found(dom, root, &list).collect()
    }))
}

/// The first of them in the page's order. The outer `None` is for a selector
/// list that does not parse.
pub fn select_first(dom: &Dom, root: NodeId, selectors: &str) -> Option<Option<NodeId>> {
    let list = selector::parse_list(&lexer::tokenize(selectors))?;
    Some(selector::in_scope(dom, root, || {
        found(dom, root, &list).next()
    }))
}

/// The names an element must have to match, as the page keeps them: they are
/// compared at once, before all else a selector asks for.
struct Names {
    tag: Option<Atom>,
    id: Option<Atom>,
    classes: Vec<Atom>,
}

impl Names {
    /// `None` if nothing on the page has one of them.
    fn of(selector: &selector::Selector, dom: &Dom) -> Option<Names> {
        let last = &selector.compounds[0];
        let atom = |name: &Option<Box<str>>| match name {
            Some(name) => dom.words().find(name).map(Some),
            None => Some(None),
        };
        Some(Names {
            tag: atom(&last.tag)?,
            id: atom(&last.id)?,
            classes: (last.classes.iter())
                .map(|c| dom.words().find(c))
                .collect::<Option<_>>()?,
        })
    }

    fn fit(&self, dom: &Dom, node: NodeId) -> bool {
        self.tag.is_none_or(|t| dom.name_atom(node) == t)
            && self.id.is_none_or(|i| dom.id_atom(node) == Some(i))
            && (self.classes.iter()).all(|c| dom.class_atoms(node).contains(c))
    }
}

fn found<'a>(
    dom: &'a Dom,
    root: NodeId,
    list: &'a [selector::Selector],
) -> impl Iterator<Item = NodeId> + 'a {
    let list: Vec<(Names, &selector::Selector)> = (list.iter())
        .filter_map(|s| Some((Names::of(s, dom)?, s)))
        .collect();
    // With nothing to look for there is no need to look.
    let nodes = (!list.is_empty()).then(|| dom.descendants(root));
    nodes.into_iter().flatten().filter(move |&n| {
        dom.kind(n) == NodeKind::Element
            && list
                .iter()
                .any(|(names, s)| names.fit(dom, n) && s.matches(n, dom))
    })
}

/// Whether `node` matches the selector list, or `None` for one that does
/// not parse.
pub fn matches(dom: &Dom, node: NodeId, selectors: &str) -> Option<bool> {
    let list = selector::parse_list(&lexer::tokenize(selectors))?;
    Some(selector::in_scope(dom, node, || fits(dom, node, &list)))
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
