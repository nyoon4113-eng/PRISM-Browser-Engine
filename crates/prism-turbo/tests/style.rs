// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::sync::Arc;

use prism_turbo::style::Style;
use prism_turbo::{Dom, NodeId, html};

const PAGE: &str = "<style>p { color: red } .on { color: blue } div p { margin: 3px }</style>\
    <div><p>a</p><p>b</p><p>c</p></div><span>d</span>";

fn nth(dom: &Dom, tag: &str, n: usize) -> NodeId {
    dom.descendants(Dom::ROOT)
        .filter(|&e| dom.name(e) == tag)
        .nth(n)
        .unwrap()
}

fn color(style: &Style, dom: &Dom, node: NodeId) -> String {
    style.of(dom, node).unwrap().value("color").unwrap()
}

#[test]
fn styles_every_element_and_shares_records() {
    for mut style in [Style::one_thread(), Style::new()] {
        let mut dom = html::read(PAGE);
        let report = style.style(&mut dom);
        assert!(report.styled >= 7, "{report:?}");
        let (a, b) = (nth(&dom, "p", 0), nth(&dom, "p", 1));
        assert_eq!(color(&style, &dom, a), "rgb(255, 0, 0)");
        // Look-alike siblings point at one record: handed over, not copied.
        assert!(Arc::ptr_eq(
            &style.of(&dom, a).unwrap(),
            &style.of(&dom, b).unwrap()
        ));
        assert_ne!(color(&style, &dom, nth(&dom, "span", 0)), "rgb(255, 0, 0)");
    }
}

#[test]
fn restyle_redoes_only_what_changed() {
    let mut style = Style::one_thread();
    let mut dom = html::read(PAGE);
    let full = style.style(&mut dom);
    dom.take_changes();

    let unchanged = style.restyle(&mut dom);
    assert_eq!(unchanged.styled, 0);

    let b = nth(&dom, "p", 1);
    dom.set_attr(b, "class", "on");
    let one = style.restyle(&mut dom);
    assert!(one.styled < full.styled, "{one:?} vs {full:?}");
    assert_eq!(one.changed, 1);
    assert_eq!(color(&style, &dom, b), "rgb(0, 0, 255)");
    assert_eq!(color(&style, &dom, nth(&dom, "p", 0)), "rgb(255, 0, 0)");
}

#[test]
fn a_second_page_with_the_same_sheet_styles_the_same() {
    let mut style = Style::one_thread();
    let mut first = html::read(PAGE);
    style.style(&mut first);
    let mut second = html::read(&PAGE.replace("<span>d</span>", "<p class=on>e</p>"));
    style.style(&mut second);
    assert_eq!(
        color(&style, &second, nth(&second, "p", 0)),
        "rgb(255, 0, 0)"
    );
    assert_eq!(
        color(&style, &second, nth(&second, "p", 3)),
        "rgb(0, 0, 255)"
    );

    // A narrower window reads the sheet again, so `@media` is checked anew.
    let narrow =
        "<style>p { color: red } @media (max-width: 500px) { p { color: green } }</style><p>x";
    let mut wide = html::read(narrow);
    style.style(&mut wide);
    assert_eq!(color(&style, &wide, nth(&wide, "p", 0)), "rgb(255, 0, 0)");
    style.set_viewport(400.0, 800.0);
    let mut small = html::read(narrow);
    style.style(&mut small);
    assert_eq!(color(&style, &small, nth(&small, "p", 0)), "rgb(0, 128, 0)");
}
