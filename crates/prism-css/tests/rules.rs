// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests for the rules around style rules: `@media`, `@supports`,
//! `@layer`, and the `:is()` and `:where()` selectors. Nearly every big
//! site wraps its styles in these.

use prism_css::Styler;
use prism_dom::{Dom, NodeKind};

/// The computed `margin-top` of `#x` on a page with this style sheet, in
/// a window 1280 by 800 pixels.
fn margin(css: &str) -> String {
    let mut dom = Dom::from_html(&format!("<style>{css}</style><div id=x class=c></div>"));
    let mut styler = Styler::new(false);
    styler.set_viewport(1280.0, 800.0);
    styler.style_page(&mut dom);
    let x = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id") == Some("x"))
        .expect("#x");
    styler
        .style_of(&dom, x)
        .expect("styled")
        .value("margin-top")
        .expect("known")
}

#[test]
fn media_queries_test_the_window() {
    let cases = [
        ("@media (min-width: 40em) { #x { margin-top: 1px } }", "1px"),
        (
            "@media (max-width: 600px) { #x { margin-top: 1px } }",
            "0px",
        ),
        ("@media (width >= 1000px) { #x { margin-top: 1px } }", "1px"),
        ("@media (width < 1000px) { #x { margin-top: 1px } }", "0px"),
        (
            "@media (1000px <= width <= 1300px) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@media (300px < width < 900px) { #x { margin-top: 1px } }",
            "0px",
        ),
        (
            "@media (height >= 800px) and (orientation: landscape) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@media screen and (hover: hover) and (pointer: fine) { #x { margin-top: 1px } }",
            "1px",
        ),
        ("@media print { #x { margin-top: 1px } }", "0px"),
        ("@media not print { #x { margin-top: 1px } }", "1px"),
        (
            "@media (prefers-color-scheme: dark) { #x { margin-top: 1px } }",
            "0px",
        ),
        (
            "@media (prefers-reduced-motion: no-preference) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@media (min-aspect-ratio: 16/10) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@media (-webkit-min-device-pixel-ratio: 2) { #x { margin-top: 1px } }",
            "0px",
        ),
        (
            "@media (max-width: 500px) or (min-width: 1200px) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@media not (max-width: 500px) { #x { margin-top: 1px } }",
            "1px",
        ),
        ("@media (unknown-feature) { #x { margin-top: 1px } }", "0px"),
    ];
    for (css, want) in cases {
        assert_eq!(margin(css), want, "{css}");
    }
}

#[test]
fn supports_asks_whether_prism_reads_the_declaration() {
    let cases = [
        (
            "@supports (display: grid) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@supports (display: frobnicate) { #x { margin-top: 1px } }",
            "0px",
        ),
        (
            "@supports not (display: grid) { #x { margin-top: 1px } }",
            "0px",
        ),
        (
            "@supports (display: grid) and (not (color: nope)) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@supports (frob: 1) or (--x: y) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@supports selector(:is(a, b)) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@supports selector(::before) { #x { margin-top: 1px } }",
            "1px",
        ),
        (
            "@supports selector(::frobnicate) { #x { margin-top: 1px } }",
            "0px",
        ),
    ];
    for (css, want) in cases {
        assert_eq!(margin(css), want, "{css}");
    }
}

#[test]
fn layers_rank_below_unlayered_rules_whatever_their_specificity() {
    let cases = [
        // Rules outside layers beat layered ones, even less specific ones.
        (
            "@layer base { #x { margin-top: 1px } } div { margin-top: 2px }",
            "2px",
        ),
        // A later layer beats an earlier one; `@layer a, b;` sets the order.
        (
            "@layer b, a; @layer a { div { margin-top: 1px } } @layer b { #x { margin-top: 2px } }",
            "1px",
        ),
        // A layer's own rules beat the layers inside it.
        (
            "@layer a { div { margin-top: 1px } @layer inner { #x { margin-top: 2px } } }",
            "1px",
        ),
        // Dotted names reach into a layer, and keep its order.
        (
            "@layer a.one { div { margin-top: 1px } } @layer a.two { div { margin-top: 2px } }",
            "2px",
        ),
        // `!important` turns the order around: the earlier layer wins.
        (
            "@layer a { div { margin-top: 1px !important } } @layer b { div { margin-top: 2px !important } }",
            "1px",
        ),
        (
            "@layer a { div { margin-top: 1px !important } } div { margin-top: 2px !important }",
            "1px",
        ),
        // Each `@layer { }` with no name is a layer of its own.
        (
            "@layer { div { margin-top: 1px } } @layer { div { margin-top: 2px } }",
            "2px",
        ),
    ];
    for (css, want) in cases {
        assert_eq!(margin(css), want, "{css}");
    }
}

#[test]
fn is_and_where_match_any_of_their_selectors() {
    let cases = [
        (":is(p, .c) { margin-top: 1px }", "1px"),
        (":where(.c) { margin-top: 1px }", "1px"),
        // `:where()` counts for nothing, so a plain `div` beats it.
        (
            ":where(#x) { margin-top: 1px } div { margin-top: 2px }",
            "2px",
        ),
        // `:is()` counts as its most specific selector.
        (
            ":is(#x, p) { margin-top: 1px } div.c { margin-top: 2px }",
            "1px",
        ),
        // A selector PRISM cannot read drops out of the list, not the rule.
        (":is(.c, ::-moz-thing, :frob) { margin-top: 1px }", "1px"),
        ("div:not(:is(p)) { margin-top: 1px }", "1px"),
        ("div:defined { margin-top: 1px }", "1px"),
    ];
    for (css, want) in cases {
        assert_eq!(margin(css), want, "{css}");
    }
}

#[test]
fn host_and_passing_states_never_match_but_keep_the_list() {
    let cases = [
        // Tailwind writes its variables for `:root, :host`.
        (
            ":root, :host { --m: 1px } div { margin-top: var(--m) }",
            "1px",
        ),
        (":host(.c), div { margin-top: 1px }", "1px"),
        ("div:host { margin-top: 1px }", "0px"),
        (
            "div:popover-open, div:fullscreen { margin-top: 1px }",
            "0px",
        ),
        ("div:not(:modal) { margin-top: 1px }", "1px"),
    ];
    for (css, want) in cases {
        assert_eq!(margin(css), want, "{css}");
    }
}

#[test]
fn pseudo_element_rules_style_their_boxes_not_the_element() {
    let cases = [
        ("#x::before { margin-top: 1px }", "0px"),
        ("#x:after { margin-top: 1px }", "0px"),
        ("#x::first-line { margin-top: 1px }", "0px"),
        // A pseudo-element in `:is()` or `:not()` matches nothing.
        ("div:is(#x::before) { margin-top: 1px }", "0px"),
        ("div:not(::before) { margin-top: 1px }", "0px"),
        // Rules for both keep each other's order.
        ("#x::before, #x { margin-top: 1px }", "1px"),
    ];
    for (css, want) in cases {
        assert_eq!(margin(css), want, "{css}");
    }
}

#[test]
fn before_and_after_get_styles_only_when_content_makes_a_box() {
    let page = |css: &str| {
        let mut dom = Dom::from_html(&format!("<style>{css}</style><p id=x class=c></p>"));
        let mut styler = Styler::new(false);
        styler.style_page(&mut dom);
        let x = dom
            .descendants(Dom::ROOT)
            .find(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id") == Some("x"))
            .expect("#x");
        let shown = |i: usize| {
            styler.pseudos_of(x).and_then(|p| p[i].clone()).map(|s| {
                (
                    s.value("content").expect("known"),
                    s.value("color").expect("known"),
                )
            })
        };
        (shown(0), shown(1))
    };
    let some = |content: &str, color: &str| Some((content.to_owned(), color.to_owned()));
    // No `content`, `normal` or `none`: no box.
    assert_eq!(page("p::before { color: red }"), (None, None));
    assert_eq!(page("p::after { content: none }"), (None, None));
    // The later rule wins, and the box inherits from its element.
    assert_eq!(
        page(
            "p { color: blue } p::after { content: 'a' } p::after { content: open-quote attr(Data-X) }"
        ),
        (None, some("open-quote attr(data-x)", "rgb(0, 0, 255)"))
    );
    assert_eq!(
        page("p::before { content: '' } #x::before { color: red }"),
        (some("\"\"", "rgb(255, 0, 0)"), None)
    );
    // A pseudo-class after the pseudo-element matches nothing yet.
    assert_eq!(page("p::before:hover { content: 'a' }"), (None, None));
}

/// The computed `margin-top` of `#x` on this page.
fn margin_in(css: &str, body: &str) -> String {
    let mut dom = Dom::from_html(&format!("<style>{css}</style>{body}"));
    let mut styler = Styler::new(false);
    styler.set_viewport(1280.0, 800.0);
    styler.style_page(&mut dom);
    let x = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id") == Some("x"))
        .expect("#x");
    styler
        .style_of(&dom, x)
        .expect("styled")
        .value("margin-top")
        .expect("known")
}

#[test]
fn has_looks_inside_and_after_the_element() {
    let page = "<div id=x><p class=a><span class=b></span></p></div><div class=after></div>";
    let cases = [
        ("#x:has(.b) { margin-top: 1px }", "1px"),
        ("#x:has(> .a) { margin-top: 1px }", "1px"),
        ("#x:has(> .b) { margin-top: 1px }", "0px"),
        ("#x:has(.a > .b) { margin-top: 1px }", "1px"),
        ("#x:has(+ .after) { margin-top: 1px }", "1px"),
        ("#x:has(~ .a) { margin-top: 1px }", "0px"),
        ("#x:has(.c, .b) { margin-top: 1px }", "1px"),
        // Vimeo pads its root unless it holds a blog.
        ("#x:not(:has(.blog)) { margin-top: 1px }", "1px"),
        // `:has()` counts as its most specific selector, matched or not.
        (
            "div:has(#nope, .a) { margin-top: 1px } #x { margin-top: 2px }",
            "1px",
        ),
        (
            "div:has(.a) { margin-top: 1px } #x { margin-top: 2px }",
            "2px",
        ),
        (
            "div:has(.a) { margin-top: 1px } div { margin-top: 2px }",
            "1px",
        ),
    ];
    for (css, want) in cases {
        assert_eq!(margin_in(css, page), want, "{css}");
    }
}
