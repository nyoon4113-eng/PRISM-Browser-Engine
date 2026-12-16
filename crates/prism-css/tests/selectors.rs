// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests for selector features real pages lean on: `:is()`, `:where()`
//! and pseudo-classes PRISM can parse but not match yet.

use prism_css::Styler;
use prism_dom::{Dom, NodeKind};

fn color(html: &str, id: &str) -> String {
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    let el = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id") == Some(id))
        .expect("element");
    let style = styler.style_of(&dom, el).expect("styled");
    style.value("color").unwrap_or_default()
}

const RED: &str = "rgb(255, 0, 0)";
const BLUE: &str = "rgb(0, 0, 255)";

#[test]
fn is_matches_any_of_its_list() {
    let page = "<style>:is(h1, .x) span { color: red }</style>
                <h1><span id=a></span></h1><p class=x><span id=b></span></p>
                <p><span id=c></span></p>";
    assert_eq!(color(page, "a"), RED);
    assert_eq!(color(page, "b"), RED);
    assert_ne!(color(page, "c"), RED);
}

#[test]
fn is_forgives_bad_selectors() {
    // `!!` is not a selector, but `:is()` drops it and keeps `p`.
    let page = "<style>:is(!!, p) { color: red }</style><p id=a></p>";
    assert_eq!(color(page, "a"), RED);
}

#[test]
fn where_adds_no_specificity() {
    // `:where(#a)` counts as nothing, so the later `p` rule wins; `:is(#b)`
    // counts as an id, so it beats the later `p` rule.
    let page = "<style>:where(#a) { color: red } :is(#b) { color: red }
                p { color: blue }</style><p id=a></p><p id=b></p>";
    assert_eq!(color(page, "a"), BLUE);
    assert_eq!(color(page, "b"), RED);
}

#[test]
fn unknown_states_keep_the_rest_of_the_list() {
    // `:has()` never matches yet, but `p` in the same list still does.
    let page = "<style>div:has(p), p { color: red }</style><div id=a><p id=b></p></div>";
    assert_eq!(color(page, "b"), RED);
    assert_ne!(color(page, "a"), RED);
}
