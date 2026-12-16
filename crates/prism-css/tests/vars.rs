// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests for custom properties (`--name`) and `var()`.

use prism_css::{Declarations, Styler};
use prism_dom::{Dom, NodeKind};

fn styled(html: &str) -> (Dom, Styler) {
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    (dom, styler)
}

/// The computed value of `prop` on the element with id `id`, as CSS text.
fn value(dom: &Dom, styler: &Styler, id: &str, prop: &str) -> String {
    let el = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id") == Some(id))
        .expect("element");
    let style = styler.style_of(dom, el).expect("styled");
    style.value(prop).unwrap_or_default()
}

#[test]
fn var_takes_the_inherited_value() {
    let (dom, s) = styled(
        "<style>:root { --main: #ff0000; --gap: 4px }
         #a { color: var(--main); margin-left: calc(var(--gap) * 2) }
         #b { --main: blue }</style>
         <div id=a></div><div id=b><p id=c style='color: var(--main)'></p></div>",
    );
    assert_eq!(value(&dom, &s, "a", "color"), "rgb(255, 0, 0)");
    assert_eq!(value(&dom, &s, "a", "margin-left"), "8px");
    // A child sees its parent's value of the custom property.
    assert_eq!(value(&dom, &s, "c", "color"), "rgb(0, 0, 255)");
    assert_eq!(value(&dom, &s, "b", "--gap"), "4px");
}

#[test]
fn fallbacks_and_missing_values() {
    let (dom, s) = styled(
        "<style>#a { color: green; color: var(--none, rgb(0, 0, 255)) }
         #b { width: 10px; width: var(--none) }
         #c { color: red } #c span { color: var(--none) }</style>
         <div id=a></div><div id=b></div><div id=c><span id=d></span></div>",
    );
    assert_eq!(value(&dom, &s, "a", "color"), "rgb(0, 0, 255)");
    // No value and no fallback: as if unset, so the initial width.
    assert_eq!(value(&dom, &s, "b", "width"), "auto");
    // Unset on an inherited property inherits.
    assert_eq!(value(&dom, &s, "d", "color"), "rgb(255, 0, 0)");
}

#[test]
fn custom_properties_use_each_other() {
    let (dom, s) = styled(
        "<style>#a { --b: var(--a); --a: 3px; padding-top: var(--b) }
         #x { --p: var(--q); --q: var(--p); padding-top: var(--p, 5px) }</style>
         <div id=a></div><div id=x></div>",
    );
    assert_eq!(value(&dom, &s, "a", "padding-top"), "3px");
    // A loop makes both invalid, so the fallback is used.
    assert_eq!(value(&dom, &s, "x", "padding-top"), "5px");
}

#[test]
fn initial_leaves_a_custom_property_with_no_value() {
    // The switch some pages use for light and dark colors: in the light
    // part the switch is `initial`, so the `var()` falls back.
    let (dom, s) = styled(
        "<style>:root { --light: initial; --pad: 1px }
         .dark { --light: ; --pad: inherit }
         div { --pick: var(--light) 9px; padding-top: var(--pick, 3px); padding-left: var(--pad) }</style>
         <div id=a></div><div class=dark><div id=b></div></div>",
    );
    assert_eq!(value(&dom, &s, "a", "padding-top"), "3px");
    assert_eq!(value(&dom, &s, "b", "padding-top"), "9px");
    assert_eq!(value(&dom, &s, "b", "padding-left"), "1px");
}

#[test]
fn shorthands_with_var() {
    let (dom, s) =
        styled("<style>:root { --s: 1px 2px } #a { margin: var(--s) 3px }</style><div id=a></div>");
    assert_eq!(value(&dom, &s, "a", "margin-top"), "1px");
    assert_eq!(value(&dom, &s, "a", "margin-right"), "2px");
    assert_eq!(value(&dom, &s, "a", "margin-bottom"), "3px");
    assert_eq!(value(&dom, &s, "a", "margin-left"), "2px");
}

#[test]
fn declarations_read_back_as_written() {
    let d = Declarations::parse("--x: 1px  2px; color: var(--c, red); margin: var(--m)");
    assert_eq!(d.value("--x"), "1px 2px");
    assert_eq!(d.value("color"), "var(--c, red)");
    assert_eq!(d.value("margin"), "var(--m)");
    assert_eq!(d.value("--y"), "");
}

#[test]
fn deep_pages_keep_every_level_of_custom_properties() {
    // Thirty nested boxes, each setting its own property: more levels
    // than a list keeps before it copies them into one.
    let mut html = String::from("<style>:root { --top: 1px }</style>");
    for i in 0..30 {
        html += &format!("<div id=d{i} style='--l{i}: {i}px'>");
    }
    html += "<p id=p style='--l3: var(--nothing); --top: 7px'></p>";
    let (dom, s) = styled(&html);
    assert_eq!(value(&dom, &s, "d29", "--l0"), "0px");
    assert_eq!(value(&dom, &s, "d29", "--l29"), "29px");
    assert_eq!(value(&dom, &s, "d29", "--top"), "1px");
    assert_eq!(value(&dom, &s, "p", "--l5"), "5px");
    assert_eq!(value(&dom, &s, "p", "--top"), "7px");
    // Invalid: the property is not there at all, not the parent's.
    assert_eq!(value(&dom, &s, "p", "--l3"), "");
}

#[test]
fn min_max_and_clamp_pick_a_length() {
    let mut dom = Dom::from_html(
        "<style>:root { --side: 1rem }
         #a { padding-left: max(var(--side), calc(50vw - 720px + 1rem));
              width: min(0.5 * 200px, 5rem); margin-left: clamp(10px, 50vw, 30px);
              margin-right: max(1px, min(2px, 3px)) }
         #b { width: min(100%, 50px) }
         #c { --w: min(300px, 80vw); margin-left: calc(0px - var(--w) - 8px) }</style>
         <div id=a></div><div id=b></div><div id=c></div>",
    );
    let mut s = Styler::new(false);
    s.set_viewport(1280.0, 800.0);
    s.style_page(&mut dom);
    assert_eq!(value(&dom, &s, "a", "padding-left"), "16px");
    assert_eq!(value(&dom, &s, "a", "width"), "80px");
    assert_eq!(value(&dom, &s, "a", "margin-left"), "30px");
    assert_eq!(value(&dom, &s, "a", "margin-right"), "2px");
    // calc() with min() inside, as mdBook moves its sidebar away.
    assert_eq!(value(&dom, &s, "c", "margin-left"), "-308px");
    // Percentages need layout, which these do not read yet.
    assert_eq!(value(&dom, &s, "b", "width"), "auto");
}
