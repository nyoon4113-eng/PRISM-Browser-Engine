// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests for the style stage: the property table, values, selectors,
//! the cascade, inheritance, style sharing and restyling.

use prism_css::{AFTER, BEFORE, COUNT, Declarations, Prop, Styler};
use prism_dom::{Dom, NodeId, NodeKind};
use std::sync::Arc;

fn page(html: &str) -> (Dom, Styler) {
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    (dom, styler)
}

fn by_id(dom: &Dom, id: &str) -> NodeId {
    dom.descendants(Dom::ROOT)
        .find(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id") == Some(id))
        .unwrap_or_else(|| panic!("no #{id}"))
}

/// A computed value of the element with this id, as CSS text.
fn get(dom: &Dom, styler: &Styler, id: &str, prop: &str) -> String {
    let style = styler.style_of(dom, by_id(dom, id)).expect("styled");
    style.value(prop).expect("known property")
}

/// A declared value read back, like `element.style.getPropertyValue`.
fn declared(css: &str, prop: &str) -> String {
    Declarations::parse(css).value(prop)
}

#[test]
fn the_table_has_one_row_per_longhand() {
    assert_eq!(Prop::ALL.len(), COUNT);
    for prop in Prop::ALL {
        assert_eq!(Prop::from_name(prop.name()), Some(prop));
    }
    assert_eq!(Prop::from_name("COLOR"), Some(Prop::Color));
    assert!(Prop::Color.inherited() && Prop::FontSize.inherited());
    assert!(!Prop::MarginTop.inherited() && !Prop::Display.inherited());
    // Shorthands are not longhands.
    assert_eq!(Prop::from_name("margin"), None);
    assert_eq!(Prop::from_name("flex"), None);
}

#[test]
fn initial_values_come_from_the_table() {
    let (dom, styler) = page("<p id=p>hi</p>");
    let cases = [
        ("position", "static"),
        ("width", "auto"),
        ("max-width", "none"),
        ("margin-left", "0px"),
        ("border-top-style", "none"),
        ("border-top-width", "0px"),
        ("border-top-color", "rgb(0, 0, 0)"),
        ("box-sizing", "content-box"),
        ("background-color", "rgba(0, 0, 0, 0)"),
        ("font-family", "serif"),
        ("font-weight", "400"),
        ("line-height", "normal"),
        ("text-align", "start"),
        ("overflow-x", "visible"),
    ];
    for (prop, want) in cases {
        assert_eq!(get(&dom, &styler, "p", prop), want, "{prop}");
    }
}

#[test]
fn values_are_read_and_written_back() {
    let cases = [
        ("width: 10px", "width", "10px"),
        ("width: 50%", "width", "50%"),
        ("width: 0", "width", "0px"),
        ("width: -1px", "width", ""),
        ("width: 10", "width", ""),
        ("margin-top: -1.5em", "margin-top", "-1.5em"),
        ("min-width: max-content", "min-width", "max-content"),
        ("width: calc(10px + 2em)", "width", "calc(2em + 10px)"),
        ("width: calc(10px + 2)", "width", ""),
        ("color: #f00", "color", "rgb(255, 0, 0)"),
        ("color: rgba(0, 0, 0, .5)", "color", "rgba(0, 0, 0, 0.5)"),
        (
            "color: rgb(0 128 0 / 25%)",
            "color",
            "rgba(0, 128, 0, 0.25)",
        ),
        ("color: hsl(120, 100%, 25%)", "color", "rgb(0, 128, 0)"),
        ("color: teal", "color", "teal"),
        ("color: currentcolor", "color", "currentcolor"),
        ("color: nonsense", "color", ""),
        ("font-weight: bold", "font-weight", "bold"),
        ("font-weight: 1001", "font-weight", ""),
        ("font-size: larger", "font-size", "larger"),
        ("line-height: 1.5", "line-height", "1.5"),
        ("line-height: -1", "line-height", ""),
        ("display: inline-block", "display", "inline-block"),
        ("display: blocky", "display", ""),
        (
            "font-family: 'Times New Roman', serif",
            "font-family",
            "Times New Roman, serif",
        ),
        (
            "font-family: '1st', 'serif'",
            "font-family",
            "\"1st\", \"serif\"",
        ),
        ("font-family: cursive serif", "font-family", ""),
        ("display: inline flow-root", "display", "inline-block"),
        ("display: list-item inline", "display", "inline list-item"),
        ("display: flex block", "display", "flex"),
        ("display: table list-item", "display", ""),
        ("color: hwb(120 0% 50%)", "color", "rgb(0, 128, 0)"),
        ("color: rgb(10%, 20, 30%)", "color", ""),
        (
            "color: color(display-p3 100% 0.5 none / 50%)",
            "color",
            "color(display-p3 1 0.5 none / 0.5)",
        ),
        ("color: lab(120 -20 30)", "color", "lab(100 -20 30)"),
        ("color: oklch(50% 0.2 1turn)", "color", "oklch(0.5 0.2 360)"),
        ("color: Canvas", "color", "canvas"),
        ("font-style: oblique 10grad", "font-style", "oblique 10grad"),
        ("font-style: oblique 0deg", "font-style", "normal"),
        ("font-style: oblique 91deg", "font-style", ""),
        (
            "font-family: Open   Sans, sans-serif",
            "font-family",
            "Open Sans, sans-serif",
        ),
        ("font-family: serif, inherit", "font-family", ""),
        ("color: inherit", "color", "inherit"),
        ("margin-top: unset", "margin-top", "unset"),
    ];
    for (css, prop, want) in cases {
        assert_eq!(declared(css, prop), want, "{css}");
    }
}

#[test]
fn shorthands_split_and_join() {
    assert_eq!(declared("margin: 1px 2px", "margin-left"), "2px");
    assert_eq!(declared("margin: 1px 2px", "margin"), "1px 2px");
    assert_eq!(declared("margin: 1px 2px 1px 2px", "margin"), "1px 2px");
    assert_eq!(declared("margin: 1px 2px 3px", "margin-left"), "2px");
    assert_eq!(
        declared("padding: 1px 2px 3px 4px", "padding"),
        "1px 2px 3px 4px"
    );
    assert_eq!(declared("padding: 1px 2px 3px 4px 5px", "padding"), "");
    assert_eq!(declared("overflow: hidden scroll", "overflow-y"), "scroll");
    assert_eq!(declared("overflow: hidden", "overflow"), "hidden");
    assert_eq!(
        declared("border: 1px solid red", "border-left-style"),
        "solid"
    );
    assert_eq!(declared("border: 1px solid red", "border"), "1px solid red");
    assert_eq!(declared("border-top: red 2px", "border-top"), "2px red");
    assert_eq!(declared("border-top: red 2px", "border-top-style"), "none");
    assert_eq!(declared("border-top: red blue", "border-top"), "");
    assert_eq!(declared("border: 1px; border-top-width: 2px", "border"), "");
    assert_eq!(declared("margin: inherit", "margin-top"), "inherit");
    assert_eq!(declared("margin: inherit", "margin"), "inherit");
    assert_eq!(declared("font: 10px/1 Ahem", "line-height"), "1");
    assert_eq!(declared("font: 10px/1 Ahem", "font-weight"), "normal");
    assert_eq!(
        declared("font: bold italic 12px serif", "font"),
        "italic bold 12px serif"
    );
    assert_eq!(declared("font: 12px", "font"), "");
    let bg = "background: url(a.png) no-repeat 0 0 / 10px #f8f9fa";
    assert_eq!(declared(bg, "background-color"), "rgb(248, 249, 250)");
    assert_eq!(declared(bg, "background-repeat"), "no-repeat");
    assert_eq!(declared(bg, "background-position"), "0px 0px");
    assert_eq!(declared(bg, "background-size"), "10px auto");
    assert_eq!(
        declared("background: none", "background-color"),
        "transparent"
    );
    assert_eq!(
        declared("background: red, url(a.png)", "background-color"),
        ""
    );
    assert_eq!(declared("background: red blue", "background-color"), "");
}

#[test]
fn block_direction_names_set_the_physical_properties() {
    // Text runs in horizontal lines, so inline sizes are widths and the
    // block direction is top to bottom.
    let css = "inline-size:50px; max-block-size:9px; margin-block:3px 4px; inset-block-end:2px";
    assert_eq!(declared(css, "width"), "50px");
    assert_eq!(declared(css, "max-height"), "9px");
    assert_eq!(declared(css, "margin-top"), "3px");
    assert_eq!(declared(css, "margin-bottom"), "4px");
    assert_eq!(declared(css, "bottom"), "2px");
    assert_eq!(declared("padding-block:5px", "padding-bottom"), "5px");
}

#[test]
fn grid_shorthands_split_and_join() {
    let d = declared;
    assert_eq!(d("place-items: center", "justify-items"), "center");
    assert_eq!(d("place-items: end start", "justify-items"), "start");
    assert_eq!(d("place-items: center", "place-items"), "center");
    assert_eq!(d("place-content: end start", "place-content"), "end start");
    assert_eq!(d("grid-area: a", "grid-column-end"), "a");
    assert_eq!(d("grid-area: 2 / 3", "grid-row-end"), "auto");
    assert_eq!(d("grid-area: 1 / 2 / 3 / 4", "grid-area"), "1 / 2 / 3 / 4");
    let areas = "grid-template-areas: 'a a' '. b'";
    assert_eq!(d(areas, "grid-template-areas"), "\"a a\" \". b\"");
    assert_eq!(
        d("grid-template-areas: 'a b' 'b a'", "grid-template-areas"),
        ""
    );
    assert_eq!(
        d("grid-template-areas: 'a' 'b b'", "grid-template-areas"),
        ""
    );
    let t = "grid-template: 'a a' 10px 'b c' / 1fr 2fr";
    assert_eq!(d(t, "grid-template-rows"), "10px auto");
    assert_eq!(d(t, "grid-template-columns"), "1fr 2fr");
    assert_eq!(
        d("grid-template: 10px / 20px", "grid-template"),
        "10px / 20px"
    );
    assert_eq!(d("grid: auto-flow / 10px 20px", "grid-auto-flow"), "row");
    assert_eq!(
        d("grid: auto-flow / 10px 20px", "grid-template-columns"),
        "10px 20px"
    );
    assert_eq!(
        d("grid: 10px / auto-flow dense 5px", "grid-auto-flow"),
        "column dense"
    );
    assert_eq!(
        d("grid: 10px / auto-flow dense 5px", "grid-auto-columns"),
        "5px"
    );
    assert_eq!(d("grid: 10px / 20px", "grid-auto-flow"), "row");
}

#[test]
fn important_and_bad_declarations() {
    let d = Declarations::parse("color: red !important; width: ; bogus: 1; height: 5px");
    assert_eq!(d.value("color"), "red");
    assert_eq!(d.value("width"), "");
    assert_eq!(d.value("height"), "5px");
}

/// Each element's color says which rule matched it.
const MATCHING: &str = r#"
<style>
  * { color: black }
  span { color: rgb(1, 0, 0) }
  .c { color: rgb(2, 0, 0) }
  #i { color: rgb(3, 0, 0) }
  [data-x] { color: rgb(4, 0, 0) }
  [data-y="b"] { color: rgb(5, 0, 0) }
  [data-z~="two"] { color: rgb(6, 0, 0) }
  [lang|=en] { color: rgb(7, 0, 0) }
  [href^="https"] { color: rgb(8, 0, 0) }
  [href$=".pdf"] { color: rgb(9, 0, 0) }
  [title*=mid] { color: rgb(10, 0, 0) }
  section em { color: rgb(11, 0, 0) }
  ul > li { color: rgb(12, 0, 0) }
  h2 + p { color: rgb(13, 0, 0) }
  h3 ~ p { color: rgb(14, 0, 0) }
  ol li:first-child { color: rgb(15, 0, 0) }
  ol li:last-child { color: rgb(16, 0, 0) }
  b:not(.skip) { color: rgb(17, 0, 0) }
  dl dd:nth-child(2n) { color: rgb(18, 0, 0) }
  .w > div > span ~ em { color: rgb(19, 0, 0) }
  i::before, i:hover { color: rgb(99, 0, 0) }
  q:unknown, q { color: rgb(98, 0, 0) }
</style>
<span id=t1>t</span>
<p id=t2 class="a c">c</p>
<p id=i>i</p>
<p id=t4 data-x>x</p>
<p id=t5 data-y=b>y</p>
<p id=t6 data-z="one two">z</p>
<p id=t7 lang=en-US>l</p>
<a id=t8 href="https://x">h</a>
<a id=t9 href="/f.pdf">h</a>
<p id=t10 title="a mid b">m</p>
<section><div><em id=t11>e</em></div></section>
<ul><li id=t12>li</li></ul>
<div><ul><li><ol><li id=nested>n</li></ol></li></ul></div>
<h2>h</h2><p id=t13>after h2</p><p id=not13>later</p>
<h3>h</h3><div></div><p id=t14>later</p>
<ol><li id=t15>a</li><li id=mid>b</li><li id=t16>c</li></ol>
<b id=t17>b</b><b id=no17 class=skip>b</b>
<dl><dt>t</dt><dd id=t18>d</dd><dd id=no18>d</dd></dl>
<div class=w><div><span>s</span><em id=t19>e</em></div></div>
<div><div><span>s</span><em id=no19>e</em></div></div>
<i id=never>i</i>
<q id=dropped>q</q>
"#;

#[test]
fn selectors_match_right_to_left() {
    let (dom, styler) = page(MATCHING);
    let red = |n: u8| format!("rgb({n}, 0, 0)");
    for n in 1..=19 {
        if n == 3 {
            continue;
        }
        assert_eq!(
            get(&dom, &styler, &format!("t{n}"), "color"),
            red(n),
            "t{n}"
        );
    }
    assert_eq!(get(&dom, &styler, "i", "color"), red(3));
    // `ol li:first-child` also matches the li inside `ul li ol`.
    assert_eq!(get(&dom, &styler, "nested", "color"), red(16));
    assert_eq!(get(&dom, &styler, "not13", "color"), "rgb(0, 0, 0)");
    assert_eq!(get(&dom, &styler, "mid", "color"), "rgb(0, 0, 0)");
    assert_eq!(get(&dom, &styler, "no17", "color"), "rgb(0, 0, 0)");
    assert_eq!(get(&dom, &styler, "no18", "color"), "rgb(0, 0, 0)");
    // `ul > li ~ p` needs `ul` above, though it is reached past a sibling.
    assert_eq!(get(&dom, &styler, "no19", "color"), "rgb(0, 0, 0)");
    // Pseudo-elements and states never match; a list with an unknown
    // pseudo-class is dropped whole.
    assert_eq!(get(&dom, &styler, "never", "color"), "rgb(0, 0, 0)");
    assert_eq!(get(&dom, &styler, "dropped", "color"), "rgb(0, 0, 0)");
}

#[test]
fn rules_filed_by_attribute_root_and_is_still_match() {
    let (dom, styler) = page(
        r#"<style>
            [data-x] { width: 1px }
            [DATA-Y="b"] { height: 2px }
            :root { color: red }
            :is(.a, .b) { margin-top: 3px }
            :where(.a, #z) { margin-left: 4px }
            p:hover, :is(:focus) { width: 9px }
            :not(:hover) > i { margin-bottom: 5px }
            svg[viewbox] { margin-right: 6px }
          </style>
          <p id=p data-x data-y=b class="a b">x <i id=i>i</i></p>
          <div id=z><svg id=s viewBox="0 0 1 1"></svg></div>"#,
    );
    assert_eq!(
        get(&dom, &styler, "p", "width"),
        "1px",
        ":hover never matches"
    );
    assert_eq!(get(&dom, &styler, "p", "height"), "2px");
    assert_eq!(get(&dom, &styler, "p", "color"), "rgb(255, 0, 0)");
    assert_eq!(get(&dom, &styler, "p", "margin-top"), "3px");
    assert_eq!(get(&dom, &styler, "p", "margin-left"), "4px");
    assert_eq!(get(&dom, &styler, "z", "margin-left"), "4px");
    assert_eq!(get(&dom, &styler, "i", "margin-bottom"), "5px");
    assert_eq!(get(&dom, &styler, "s", "margin-right"), "6px");
}

#[test]
fn more_specific_selectors_win() {
    let (dom, styler) = page(
        r#"<style>
          #a { width: 1px }
          .b.c { width: 2px }
          p.b { width: 3px }
          p { width: 4px }
          .b { height: 1px }
          .c { height: 2px }
          p:not(#z) { min-width: 1px }
          .b.c { min-width: 2px }
        </style>
        <p id=a class="b c">a</p><p id=bc class="b c">b</p><p id=p>p</p>"#,
    );
    assert_eq!(get(&dom, &styler, "a", "width"), "1px");
    assert_eq!(get(&dom, &styler, "bc", "width"), "2px");
    assert_eq!(get(&dom, &styler, "p", "width"), "4px");
    // Equal specificity: the later rule wins.
    assert_eq!(get(&dom, &styler, "bc", "height"), "2px");
    // `:not(#z)` counts as an id.
    assert_eq!(get(&dom, &styler, "bc", "min-width"), "1px");
}

#[test]
fn cascade_order() {
    let (dom, styler) = page(
        r#"<style>
          div { width: 1px; height: 1px !important; min-width: 1px !important }
          #x { width: 2px }
          body { margin-top: 3px }
          ul { padding-left: 7px }
        </style>
        <div id=x style="width: 9px; height: 9px; min-width: 9px !important"></div>
        <ul id=u></ul>"#,
    );
    // style="" beats every author rule, however specific.
    assert_eq!(get(&dom, &styler, "x", "width"), "9px");
    // Author !important beats normal style="".
    assert_eq!(get(&dom, &styler, "x", "height"), "1px");
    // style="" !important beats author !important.
    assert_eq!(get(&dom, &styler, "x", "min-width"), "9px");
    // Author rules beat the user-agent sheet (which gives ul 40px).
    assert_eq!(get(&dom, &styler, "u", "padding-left"), "7px");
}

#[test]
fn the_user_agent_sheet_applies() {
    let (dom, styler) = page(
        "<h1 id=h>h</h1><p id=p>p</p><span id=s>s</span><ul><li id=l>l</li></ul>\
         <pre id=pre>x</pre><b id=b>b</b><script id=js></script>",
    );
    assert_eq!(get(&dom, &styler, "h", "display"), "block");
    assert_eq!(get(&dom, &styler, "h", "font-size"), "32px");
    assert_eq!(get(&dom, &styler, "h", "margin-top"), "21.44px");
    assert_eq!(get(&dom, &styler, "h", "font-weight"), "700");
    assert_eq!(get(&dom, &styler, "p", "margin-bottom"), "16px");
    assert_eq!(get(&dom, &styler, "s", "display"), "inline");
    assert_eq!(get(&dom, &styler, "l", "display"), "list-item");
    assert_eq!(get(&dom, &styler, "pre", "white-space"), "pre");
    assert_eq!(get(&dom, &styler, "pre", "font-family"), "monospace");
    assert_eq!(get(&dom, &styler, "b", "font-weight"), "700");
    assert_eq!(get(&dom, &styler, "js", "display"), "none");
    let body = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.name(n) == "body")
        .unwrap();
    let body = styler.style_of(&dom, body).unwrap();
    assert_eq!(body.value("margin").unwrap(), "8px");
}

#[test]
fn values_inherit_and_compute() {
    let (dom, styler) = page(
        r#"<style>
          #outer { color: green; font-size: 20px; border: 2px solid; margin-left: 10px; line-height: 150% }
          #mid { font-size: 1.5em; margin-left: inherit; border-color: initial }
          #inner { font-size: 50%; width: 2em; color: initial; height: 10rem }
          #none { border: 7px none red }
          #thin { border: 0.5px solid; width: calc(10% + 1em) }
          #abs { position: absolute; display: inline }
          #fix { position: fixed; display: inline list-item; text-align: match-parent }
          #odd { width: calc(10px - 2em); font-weight: calc(2000); font-style: oblique 10grad; line-height: 2 }
        </style>
        <div id=outer><div id=mid><span id=inner>x</span><p id=thin>t</p></div></div>
        <p id=none>n</p><span id=abs>a</span><b id=fix>f</b><i id=odd>o</i>"#,
    );
    assert_eq!(get(&dom, &styler, "mid", "color"), "rgb(0, 128, 0)");
    assert_eq!(get(&dom, &styler, "mid", "font-size"), "30px");
    // Line heights inherit as computed pixels, not percentages.
    assert_eq!(get(&dom, &styler, "mid", "line-height"), "30px");
    // Borders are not inherited; `inherit` asks for the parent's value.
    assert_eq!(get(&dom, &styler, "mid", "border-top-style"), "none");
    assert_eq!(get(&dom, &styler, "mid", "margin-left"), "10px");
    assert_eq!(get(&dom, &styler, "inner", "font-size"), "15px");
    assert_eq!(get(&dom, &styler, "inner", "width"), "30px");
    assert_eq!(get(&dom, &styler, "inner", "height"), "160px");
    assert_eq!(get(&dom, &styler, "inner", "color"), "rgb(0, 0, 0)");
    // A border with style none has no width.
    assert_eq!(get(&dom, &styler, "none", "border-left-width"), "0px");
    assert_eq!(
        get(&dom, &styler, "none", "border-left-color"),
        "rgb(255, 0, 0)"
    );
    assert_eq!(get(&dom, &styler, "thin", "border-top-width"), "1px");
    assert_eq!(get(&dom, &styler, "thin", "width"), "calc(10% + 30px)");
    // Boxes taken out of the flow become blocks.
    assert_eq!(get(&dom, &styler, "abs", "display"), "block");
    assert_eq!(get(&dom, &styler, "fix", "display"), "list-item");
    // `match-parent` turns the parent's `start` into a side.
    assert_eq!(get(&dom, &styler, "fix", "text-align"), "left");
    // A calc() below zero stops at zero where negative values are not allowed.
    assert_eq!(get(&dom, &styler, "odd", "width"), "0px");
    assert_eq!(get(&dom, &styler, "odd", "font-weight"), "1000");
    assert_eq!(get(&dom, &styler, "odd", "font-style"), "oblique 9deg");
    // Like browsers, a line height that is a number reads back as pixels.
    assert_eq!(get(&dom, &styler, "odd", "line-height"), "32px");
}

#[test]
fn media_and_style_elements() {
    let (dom, styler) = page(
        r#"<style media=print> p { width: 1px } </style>
        <style>
          @media print { p { height: 1px } }
          @media screen and (min-width: 800px) { p { min-width: 2px } }
          @media (max-width: 100px) { p { max-width: 3px } }
          @import "other.css";
          @font-face { font-family: x }
          p { margin-top: 4px }
        </style>
        <p id=p>p</p>"#,
    );
    assert_eq!(get(&dom, &styler, "p", "width"), "auto");
    assert_eq!(get(&dom, &styler, "p", "height"), "auto");
    assert_eq!(get(&dom, &styler, "p", "min-width"), "2px");
    assert_eq!(get(&dom, &styler, "p", "max-width"), "none");
    assert_eq!(get(&dom, &styler, "p", "margin-top"), "4px");
}

#[test]
fn supports_layers_and_media_features() {
    let (dom, styler) = page(
        r#"<style>
          @supports (display: grid) and (not (display: nonsense)) { p { width: 1px } }
          @supports (colour: red) { p { height: 9px } }
          @supports selector(:is(a)) or (x: y) { p { min-width: 2px } }
          @layer base { p { max-width: 3px } }
          @media (prefers-color-scheme: dark) { p { margin-top: 9px } }
          @media (prefers-reduced-motion: no-preference) and (hover) { p { margin-left: 4px } }
          @media (width >= 600px) { p { padding-top: 5px } }
          @media (100px < width <= 200px) { p { padding-left: 9px } }
          @media (width < calc(1rem * 2 + 15rem)) { p { padding-right: 9px } }
          @media (width <= 100px) or (width > calc(10rem * 2)) { p { padding-bottom: 7px } }
        </style>
        <p id=p>p</p>"#,
    );
    assert_eq!(get(&dom, &styler, "p", "width"), "1px");
    assert_eq!(get(&dom, &styler, "p", "height"), "auto");
    assert_eq!(get(&dom, &styler, "p", "min-width"), "2px");
    assert_eq!(get(&dom, &styler, "p", "max-width"), "3px");
    assert_eq!(get(&dom, &styler, "p", "margin-top"), "16px");
    assert_eq!(get(&dom, &styler, "p", "margin-left"), "4px");
    assert_eq!(get(&dom, &styler, "p", "padding-top"), "5px");
    assert_eq!(get(&dom, &styler, "p", "padding-left"), "0px");
    assert_eq!(get(&dom, &styler, "p", "padding-right"), "0px");
    assert_eq!(get(&dom, &styler, "p", "padding-bottom"), "7px");
}

#[test]
fn logical_properties_map_to_sides() {
    let (dom, styler) = page(
        r#"<style>
          p { margin-inline: 1px 2px; padding-block: 3px; inline-size: 50px;
              margin-block-start: 4px; border-inline-start-width: 5px;
              max-block-size: 6px }
        </style>
        <p id=p>p</p>"#,
    );
    assert_eq!(get(&dom, &styler, "p", "margin-left"), "1px");
    assert_eq!(get(&dom, &styler, "p", "margin-right"), "2px");
    assert_eq!(get(&dom, &styler, "p", "padding-top"), "3px");
    assert_eq!(get(&dom, &styler, "p", "padding-bottom"), "3px");
    assert_eq!(get(&dom, &styler, "p", "width"), "50px");
    assert_eq!(get(&dom, &styler, "p", "margin-top"), "4px");
    assert_eq!(get(&dom, &styler, "p", "max-height"), "6px");
}

#[test]
fn shadows_and_gradients() {
    let (dom, styler) = page(
        r#"<style>
          #a { color: blue; font-size: 10px;
               box-shadow: 0 1px 2em rgba(0, 0, 0, 0.5), inset 2px 3px red;
               background: #fff linear-gradient(to right, red, blue 80%) no-repeat }
          #b { background-image: repeating-radial-gradient(circle at center, red 0 10px, blue 10px 20px),
                 url("x.png");
               box-shadow: 1px 1px currentcolor }
          #c { box-shadow: 1px; background-image: linear-gradient(red) }
        </style>
        <p id=a></p><p id=b></p><p id=c></p>"#,
    );
    assert_eq!(
        get(&dom, &styler, "a", "box-shadow"),
        "0px 1px 20px 0px rgba(0, 0, 0, 0.5), inset 2px 3px 0px 0px rgb(255, 0, 0)"
    );
    assert_eq!(
        get(&dom, &styler, "a", "background-image"),
        "linear-gradient(to right, rgb(255, 0, 0), rgb(0, 0, 255) 80%)"
    );
    assert_eq!(
        get(&dom, &styler, "a", "background-color"),
        "rgb(255, 255, 255)"
    );
    assert_eq!(
        get(&dom, &styler, "b", "background-image"),
        "repeating-radial-gradient(circle, rgb(255, 0, 0) 0px, rgb(255, 0, 0) 10px, \
         rgb(0, 0, 255) 10px, rgb(0, 0, 255) 20px), url(\"x.png\")"
    );
    // currentcolor is the element's color, worked out.
    assert_eq!(
        get(&dom, &styler, "b", "box-shadow"),
        "1px 1px 0px 0px rgb(0, 0, 0)"
    );
    // One length is not a shadow, but one color is a gradient of one color.
    assert_eq!(get(&dom, &styler, "c", "box-shadow"), "none");
    assert_eq!(
        get(&dom, &styler, "c", "background-image"),
        "linear-gradient(rgb(255, 0, 0))"
    );
}

#[test]
fn gradients_read_back_the_shortest_way() {
    let image = |css: &str| declared(&format!("background-image: {css}"), "background-image");
    let same = [
        "linear-gradient(to top, red, blue)",
        "linear-gradient(10deg, red 0%, 25%, blue)",
        "radial-gradient(closest-side at 10px 20%, red, blue)",
        "radial-gradient(circle closest-side, red, blue)",
        "radial-gradient(10px 20px, red, blue)",
        "conic-gradient(from 45deg at 10px 10px, red 0deg, blue 90deg)",
        "repeating-conic-gradient(red, blue 25%)",
    ];
    for css in same {
        assert_eq!(image(css), css);
    }
    // Defaults are left out, and corners say across first.
    let shorter = [
        (
            "linear-gradient(to top left, red, blue)",
            "linear-gradient(to left top, red, blue)",
        ),
        (
            "radial-gradient(ellipse farthest-corner at center, red, blue)",
            "radial-gradient(red, blue)",
        ),
        (
            "radial-gradient(circle 10px, red, blue)",
            "radial-gradient(10px, red, blue)",
        ),
        (
            "conic-gradient(from 0deg at 50% 50%, red, blue)",
            "conic-gradient(red, blue)",
        ),
    ];
    for (css, short) in shorter {
        assert_eq!(image(css), short);
    }
    let wrong = [
        "linear-gradient(to left left, red, blue)",
        "linear-gradient(red, 10%)",
        "linear-gradient(red, 10%, 20%, blue)",
        "radial-gradient(circle 10%, red, blue)",
        "radial-gradient(circle 10px 10px, red, blue)",
        "radial-gradient(ellipse 10px, red, blue)",
        "radial-gradient(20px -30px, red, blue)",
        "conic-gradient(from 10px, red, blue)",
    ];
    for css in wrong {
        assert_eq!(image(css), "", "{css}");
    }
}

#[test]
fn a_counter_needs_a_real_counter_style() {
    let content = |css: &str| declared(&format!("content: {css}"), "content");
    assert_ne!(content("counter(item, upper-roman) \".\""), "");
    assert_ne!(content("counters(item, \".\", symbols(\"*\")) \"x\""), "");
    for bad in [
        "counter(item, none)",
        "counter(item, inherit)",
        "counters(item)",
    ] {
        assert_eq!(content(bad), "", "{bad}");
    }
}

#[test]
fn look_alike_siblings_share_one_record() {
    // Titles differ, but no rule tests them, so they do not stop sharing.
    let items: String = (0..20)
        .map(|i| format!("<li class=item title=t{i}>x</li>"))
        .collect();
    let html = format!(
        "<style>.item {{ color: red }} li:first-child {{ color: blue }}</style><ul>{items}</ul>"
    );
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    let report = styler.style_page(&mut dom);
    assert!(report.shared >= 15, "{report:?}");
    let li: Vec<NodeId> = dom
        .descendants(Dom::ROOT)
        .filter(|&n| dom.name(n) == "li")
        .collect();
    let color = |n: NodeId| styler.style_of(&dom, n).unwrap().value("color").unwrap();
    // Sharing never hides a rule that depends on siblings.
    assert_eq!(color(li[0]), "rgb(0, 0, 255)");
    assert_eq!(color(li[1]), "rgb(255, 0, 0)");
    assert_eq!(color(li[19]), "rgb(255, 0, 0)");
    assert_eq!(dom.style(li[1]), dom.style(li[19]));
    // Text nodes take their element's record.
    let text = dom.first_child(li[5]).unwrap();
    assert_eq!(dom.style(text), dom.style(li[5]));
}

#[test]
fn cousins_reuse_a_style_only_when_it_fits() {
    let html = r#"<style>
        .big { font-size: 20px }
        .k { color: red; margin-top: 1em }
    </style>
    <div><p class=k id=a>a</p></div>
    <div><p class=k id=b>b</p></div>
    <div><p class=k id=c style="color: blue">c</p></div>
    <div><p class=k id=d>d</p></div>
    <div class=big><p class=k id=e>e</p></div>"#;
    let (dom, styler) = page(html);
    assert_eq!(dom.style(by_id(&dom, "a")), dom.style(by_id(&dom, "b")));
    assert_eq!(dom.style(by_id(&dom, "a")), dom.style(by_id(&dom, "d")));
    // A style attribute is the element's own.
    assert_eq!(get(&dom, &styler, "c", "color"), "rgb(0, 0, 255)");
    assert_eq!(get(&dom, &styler, "d", "color"), "rgb(255, 0, 0)");
    // The same rules under a different parent give a different style.
    assert_eq!(get(&dom, &styler, "a", "margin-top"), "16px");
    assert_eq!(get(&dom, &styler, "e", "margin-top"), "20px");
}

#[test]
fn beams_give_the_same_styles_as_one_thread() {
    let rows: String = (0..400)
        .map(|i| format!("<div class=r{}><p>row <b>{i}</b></p></div>", i % 7))
        .collect();
    let html = format!(
        "<style>.r3 p {{ color: red }} div > p {{ margin: 2px }} b {{ font-size: 2em }}</style>{rows}"
    );
    let mut one = Dom::from_html(&html);
    let mut many = Dom::from_html(&html);
    let (mut s1, mut s2) = (Styler::new(false), Styler::new(true));
    let a = s1.style_page(&mut one);
    let b = s2.style_page(&mut many);
    assert_eq!(a.styled, b.styled);
    for n in one.descendants(Dom::ROOT) {
        let (x, y) = (s1.style_of(&one, n), s2.style_of(&many, n));
        assert_eq!(x, y, "node {n:?}");
    }
}

#[test]
fn lengths_stay_within_what_layout_can_hold() {
    let (dom, styler) = page("<p id=a style='width:1e38px;margin-top:-1e30px'>a</p>");
    assert_eq!(get(&dom, &styler, "a", "width"), "33554428px");
    assert_eq!(get(&dom, &styler, "a", "margin-top"), "-33554428px");
}

#[test]
fn sheets_read_on_many_threads_keep_their_order() {
    // Over 64 KB of CSS in twelve sheets, each giving #t its own width:
    // the last sheet wins, however the sheets are shared out.
    let filler: String = (0..300)
        .map(|i| format!(".f{i} {{ color: red }}\n"))
        .collect();
    let sheets: String = (0..12)
        .map(|i| format!("<style>{filler}#t {{ width: {i}px }}</style>"))
        .collect();
    let html = format!("{sheets}<p id=t>t</p>");
    for beams in [false, true] {
        let mut dom = Dom::from_html(&html);
        let mut styler = Styler::new(beams);
        styler.style_page(&mut dom);
        assert_eq!(get(&dom, &styler, "t", "width"), "11px", "beams {beams}");
    }
}

#[test]
fn cached_styles_never_carry_over_to_a_new_pass() {
    // Both pages match the same rules under the same parents, so only the
    // sheets differ. The second must not reuse the first one's styles.
    let html = |color| format!("<style>p {{ color: {color} }}</style><div><p id=a>a</p></div>");
    let (red, styler) = page(&html("red"));
    assert_eq!(get(&red, &styler, "a", "color"), "rgb(255, 0, 0)");
    let (blue, styler) = page(&html("blue"));
    assert_eq!(get(&blue, &styler, "a", "color"), "rgb(0, 0, 255)");
}

#[test]
fn restyle_touches_only_what_changed() {
    let html = r#"<style>
        .big { font-size: 30px }
        .wide { width: 100px }
        .hot { color: red }
        .hot > b { color: blue }
        b:first-child { margin-top: 1px }
      </style>
      <div id=a><p id=p1>one <b id=b1>bold</b></p><p id=p2>two</p></div>"#;
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    dom.take_changes();

    // Nothing changed: nothing restyled.
    assert_eq!(styler.restyle(&mut dom).styled, 0);

    // A not-inherited change: only that element. Its child is left alone
    // too: `:first-child` rules need children again only when the list of
    // children changes.
    dom.set_attr(by_id(&dom, "p1"), "class", "wide");
    let r = styler.restyle(&mut dom);
    assert_eq!((r.styled, r.changed), (1, 1), "{r:?}");
    assert_eq!(get(&dom, &styler, "p1", "width"), "100px");
    dom.take_changes();

    // An inherited change: the element and the children it reaches.
    dom.set_attr(by_id(&dom, "p2"), "class", "big");
    let r = styler.restyle(&mut dom);
    assert_eq!(r.styled, 1, "p2 has only text inside: {r:?}");
    dom.set_attr(by_id(&dom, "a"), "class", "big");
    let r = styler.restyle(&mut dom);
    assert_eq!(r.styled, 4, "div, both p and the b: {r:?}");
    assert_eq!(get(&dom, &styler, "b1", "font-size"), "30px");
    dom.take_changes();

    // A class some rule tests on ancestors restyles the subtree, even
    // where nothing inherited changes.
    dom.set_attr(by_id(&dom, "p1"), "class", "hot");
    styler.restyle(&mut dom);
    assert_eq!(get(&dom, &styler, "b1", "color"), "rgb(0, 0, 255)");
    dom.take_changes();

    // The restyled page matches a page styled from scratch.
    let mut fresh = Styler::new(false);
    let mut copy = Dom::from_html(html);
    copy.set_attr(by_id(&copy, "p1"), "class", "hot");
    copy.set_attr(by_id(&copy, "p2"), "class", "big");
    copy.set_attr(by_id(&copy, "a"), "class", "big");
    fresh.style_page(&mut copy);
    for id in ["a", "p1", "p2", "b1"] {
        assert_eq!(
            styler.style_of(&dom, by_id(&dom, id)),
            fresh.style_of(&copy, by_id(&copy, id)),
            "{id}"
        );
    }
}

#[test]
fn restyle_reaches_children_through_custom_properties_and_flex() {
    let html = r#"<style>
        .theme { --gap: 7px }
        p { margin-top: var(--gap, 1px) }
        .row { display: flex }
      </style>
      <div id=a class=theme><p id=p>text</p></div>
      <div id=r class=row><span id=s>item</span></div>"#;
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    dom.take_changes();
    assert_eq!(get(&dom, &styler, "p", "margin-top"), "7px");
    assert_eq!(get(&dom, &styler, "s", "display"), "block");

    // Only a custom property changes on the div, yet the p uses it.
    dom.set_attr(by_id(&dom, "a"), "class", "");
    styler.restyle(&mut dom);
    assert_eq!(get(&dom, &styler, "p", "margin-top"), "1px");

    // A flex container's items are block-level; once it stops being
    // one, the span is inline again.
    dom.set_attr(by_id(&dom, "r"), "class", "");
    styler.restyle(&mut dom);
    assert_eq!(get(&dom, &styler, "s", "display"), "inline");
}

#[test]
fn class_edits_on_outer_elements_reach_only_matching_elements() {
    let html = r#"<style>
        .night em { color: white }
        .open ~ section i { color: red }
        .x .a ~ .b { width: 3px }
        p:not(.quiet p) { margin-top: 2px }
      </style>
      <body id=body><div id=d class=a><p id=p1><em id=e1>e</em> <span>s</span></p>
      <p id=p2><span>t</span></p></div><div id=d2 class=b></div>
      <section id=s><i id=i1>i</i><span>u</span></section></body>"#;
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    dom.take_changes();

    // `.night` is tested on ancestors of `em`: only the body and the em.
    dom.set_attr(by_id(&dom, "body"), "class", "night");
    let r = styler.restyle(&mut dom);
    assert_eq!((r.styled, r.changed), (2, 1), "{r:?}");
    assert_eq!(get(&dom, &styler, "e1", "color"), "rgb(255, 255, 255)");
    dom.take_changes();

    // `.open` is tested on earlier siblings: the div and the i after it.
    dom.set_attr(by_id(&dom, "d"), "class", "a open");
    let r = styler.restyle(&mut dom);
    assert_eq!((r.styled, r.changed), (2, 1), "{r:?}");
    assert_eq!(get(&dom, &styler, "i1", "color"), "rgb(255, 0, 0)");
    dom.take_changes();

    // `.x` sits before a sibling step, but `.b` is below the body.
    dom.set_attr(by_id(&dom, "body"), "class", "night x");
    let r = styler.restyle(&mut dom);
    assert_eq!((r.styled, r.changed), (2, 1), "{r:?}");
    assert_eq!(get(&dom, &styler, "d2", "width"), "3px");
    dom.take_changes();

    // `:not(.quiet p)` tests ancestors too: the div and both p.
    dom.set_attr(by_id(&dom, "d"), "class", "a open quiet");
    let r = styler.restyle(&mut dom);
    assert_eq!((r.styled, r.changed), (3, 2), "{r:?}");
    assert_eq!(get(&dom, &styler, "p2", "margin-top"), "16px");

    // The restyled page matches a page styled from scratch.
    let mut fresh = Styler::new(false);
    let mut copy = Dom::from_html(html);
    copy.set_attr(by_id(&copy, "body"), "class", "night x");
    copy.set_attr(by_id(&copy, "d"), "class", "a open quiet");
    fresh.style_page(&mut copy);
    let all = |dom: &Dom| dom.descendants(Dom::ROOT).collect::<Vec<_>>();
    for (n, m) in all(&dom).into_iter().zip(all(&copy)) {
        assert_eq!(styler.style_of(&dom, n), fresh.style_of(&copy, m));
    }
}

#[test]
fn restyle_handles_new_and_moved_elements() {
    let mut dom = Dom::from_html(
        "<style>.box em { color: red } li:last-child { width: 5px }</style>\
         <div id=box class=box></div><ul id=u><li id=l1>a</li></ul><span id=s><em id=e>e</em></span>",
    );
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    dom.take_changes();
    // Move the span (and its em) into the box.
    let span = by_id(&dom, "s");
    dom.append(by_id(&dom, "box"), span);
    // Add a list item after the first.
    let li = dom.create_element("li");
    let text = dom.create_text("b");
    dom.append(li, text);
    dom.append(by_id(&dom, "u"), li);
    styler.restyle(&mut dom);
    assert_eq!(get(&dom, &styler, "e", "color"), "rgb(255, 0, 0)");
    assert_eq!(get(&dom, &styler, "l1", "width"), "auto");
    assert_eq!(
        styler.style_of(&dom, li).unwrap().value("width").unwrap(),
        "5px"
    );
    assert!(dom.style(text).is_some());
    // Take it out again: the first item is the last one once more.
    dom.take_changes();
    dom.remove(li);
    styler.restyle(&mut dom);
    assert_eq!(get(&dom, &styler, "l1", "width"), "5px");
}

#[test]
fn editing_a_style_element_restyles_the_page() {
    let mut dom = Dom::from_html("<style id=css>p { width: 1px }</style><p id=p>p</p>");
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    dom.take_changes();
    let text = dom.first_child(by_id(&dom, "css")).unwrap();
    dom.set_text(text, "p { width: 2px }");
    styler.restyle(&mut dom);
    assert_eq!(get(&dom, &styler, "p", "width"), "2px");
    dom.take_changes();

    // A class on the `<style>` element leaves its sheet as it was.
    dom.set_attr(by_id(&dom, "css"), "class", "x");
    assert_eq!(styler.restyle(&mut dom).styled, 1);
    // A sheet for print only takes its rules away.
    dom.set_attr(by_id(&dom, "css"), "media", "print");
    styler.restyle(&mut dom);
    assert_eq!(get(&dom, &styler, "p", "width"), "auto");
}

#[test]
fn grid_areas_and_their_shorthands() {
    let (dom, styler) = page(
        r#"<style>
          #a { grid-template-areas: "head head" ". main" }
          #b { grid-template-areas: "a b" "b a" }
          #c { grid-area: main }
          #d { grid-area: 2 / side / span 3 }
          #e { grid-template: [top] "a a" 20px [mid] "b c" [end] / 1fr 2fr }
          #f { grid-template: 10px auto / repeat(2, 1fr) }
        </style>
        <p id=a></p><p id=b></p><p id=c></p><p id=d></p><p id=e></p><p id=f></p>"#,
    );
    assert_eq!(
        get(&dom, &styler, "a", "grid-template-areas"),
        "\"head head\" \". main\""
    );
    // An area that is not a rectangle makes the whole value wrong.
    assert_eq!(get(&dom, &styler, "b", "grid-template-areas"), "none");
    for prop in [
        "grid-row-start",
        "grid-column-start",
        "grid-row-end",
        "grid-column-end",
    ] {
        assert_eq!(get(&dom, &styler, "c", prop), "main");
    }
    assert_eq!(get(&dom, &styler, "d", "grid-row-start"), "2");
    assert_eq!(get(&dom, &styler, "d", "grid-column-start"), "side");
    assert_eq!(get(&dom, &styler, "d", "grid-row-end"), "span 3");
    assert_eq!(get(&dom, &styler, "d", "grid-column-end"), "side");
    assert_eq!(
        get(&dom, &styler, "e", "grid-template-rows"),
        "[top] 20px [mid] auto [end]"
    );
    assert_eq!(get(&dom, &styler, "e", "grid-template-columns"), "1fr 2fr");
    assert_eq!(
        get(&dom, &styler, "e", "grid-template-areas"),
        "\"a a\" \"b c\""
    );
    assert_eq!(get(&dom, &styler, "f", "grid-template-rows"), "10px auto");
    assert_eq!(
        get(&dom, &styler, "f", "grid-template-columns"),
        "repeat(2, 1fr)"
    );
    assert_eq!(get(&dom, &styler, "f", "grid-template-areas"), "none");
}

#[test]
fn old_attributes_style_their_elements() {
    let (dom, styler) = page(
        r#"<style>.mine { text-align: left }</style>
        <center><table id=t bgcolor=#ff6600 width=85% cellpadding=3 border=0>
          <tr><td id=a align=right valign=top nowrap>x</td>
              <td id=b class=mine align=right bgcolor="red; color: blue">y</td></tr>
        </table></center>
        <font id=f color=green size=+1 face="Verdana, sans-serif">z</font>"#,
    );
    assert_eq!(
        get(&dom, &styler, "t", "background-color"),
        "rgb(255, 102, 0)"
    );
    assert_eq!(get(&dom, &styler, "t", "width"), "85%");
    // With no doctype, tables do not take `<center>`'s text-align.
    assert_eq!(get(&dom, &styler, "t", "text-align"), "start");
    assert_eq!(get(&dom, &styler, "a", "text-align"), "right");
    assert_eq!(get(&dom, &styler, "a", "vertical-align"), "top");
    assert_eq!(get(&dom, &styler, "a", "white-space"), "nowrap");
    assert_eq!(get(&dom, &styler, "a", "padding-top"), "3px");
    assert_eq!(get(&dom, &styler, "a", "border-top-style"), "none");
    // The page's own rules beat hints, and a bad color is dropped whole.
    assert_eq!(get(&dom, &styler, "b", "text-align"), "left");
    assert_eq!(
        get(&dom, &styler, "b", "background-color"),
        "rgba(0, 0, 0, 0)"
    );
    assert_eq!(get(&dom, &styler, "f", "color"), "rgb(0, 128, 0)");
    assert_eq!(get(&dom, &styler, "f", "font-size"), "18px");
    assert_eq!(
        get(&dom, &styler, "f", "font-family"),
        "Verdana, sans-serif"
    );
}

#[test]
fn a_pseudo_element_needs_a_rule_that_sets_content() {
    let (dom, styler) = page(
        r#"<style>
          *::before { padding-left: 2px }
          #a::before { --t: "v"; content: var(--t) }
        </style>
        <p id=a>a</p><p id=b>b</p>"#,
    );
    let (before, text) = styler.pseudo(&dom, by_id(&dom, "a"), BEFORE).unwrap();
    assert_eq!(text, "v");
    assert_eq!(before.value("padding-left").as_deref(), Some("2px"));
    assert!(styler.pseudo(&dom, by_id(&dom, "b"), BEFORE).is_none());
}

#[test]
fn look_alike_pseudo_elements_share_a_style_until_the_next_restyle() {
    let html = r#"<style>
          .n::after { content: "[" attr(title) "]"; color: red }
        </style>
        <p id=a class=n title=1>a</p><p id=b class=n title=2>b</p>"#;
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    let (a, b) = (by_id(&dom, "a"), by_id(&dom, "b"));
    let (sa, ta) = styler.pseudo(&dom, a, AFTER).unwrap();
    let (sb, tb) = styler.pseudo(&dom, b, AFTER).unwrap();
    assert!(Arc::ptr_eq(&sa, &sb), "one style for both");
    assert_eq!((ta.as_str(), tb.as_str()), ("[1]", "[2]"));
    // Asked again, as a second layout does: the same answer.
    assert!(Arc::ptr_eq(&styler.pseudo(&dom, a, AFTER).unwrap().0, &sa));
    assert!(styler.pseudo(&dom, a, BEFORE).is_none());
    // A restyle forgets them, so new attributes and classes show.
    dom.set_attr(a, "title", "x");
    dom.set_attr(b, "class", "");
    styler.restyle(&mut dom);
    assert_eq!(styler.pseudo(&dom, a, AFTER).unwrap().1, "[x]");
    assert!(styler.pseudo(&dom, b, AFTER).is_none());
}

#[test]
fn only_elements_that_a_content_rule_matches_get_before_or_after() {
    let (dom, styler) = page(
        r#"<style>
          *::before { box-sizing: border-box }
          .n::before { content: "x" }
          p::before { color: red }
        </style>
        <p id=a class=n>a</p><p id=b>b</p>"#,
    );
    // Rules without `content` still apply once a content rule matches.
    let (style, text) = styler.pseudo(&dom, by_id(&dom, "a"), BEFORE).unwrap();
    assert_eq!(text, "x");
    assert_eq!(style.value("color").as_deref(), Some("rgb(255, 0, 0)"));
    assert!(styler.pseudo(&dom, by_id(&dom, "b"), BEFORE).is_none());
}

#[test]
fn before_and_after_get_their_own_style_and_text() {
    let (dom, styler) = page(
        r#"<style>
          p { color: rgb(1, 2, 3) }
          #a::before { content: "[" attr(title) "] "; font-weight: bold }
          #a:after { content: open-quote "x" close-quote; color: red }
          #b::before { content: none }
          #c::before { color: blue }
          .row::after { content: ""; display: table; clear: both }
          #d::before::after, #d::first-line { content: "never" }
          :is(#d::before) { color: red }
        </style>
        <p id=a title="Hi">text</p><p id=b>b</p><p id=c>c</p>
        <div id=e class=row></div><p id=d>d</p>"#,
    );
    let (before, text) = styler.pseudo(&dom, by_id(&dom, "a"), BEFORE).unwrap();
    assert_eq!(text, "[Hi] ");
    assert_eq!(before.value("font-weight").as_deref(), Some("700"));
    // Inherited from the element.
    assert_eq!(before.value("color").as_deref(), Some("rgb(1, 2, 3)"));
    let (after, text) = styler.pseudo(&dom, by_id(&dom, "a"), AFTER).unwrap();
    assert_eq!(text, "\u{201c}x\u{201d}");
    assert_eq!(after.value("color").as_deref(), Some("rgb(255, 0, 0)"));
    // `none`, and no `content` at all, make no box.
    assert!(styler.pseudo(&dom, by_id(&dom, "b"), BEFORE).is_none());
    assert!(styler.pseudo(&dom, by_id(&dom, "c"), BEFORE).is_none());
    let (row, text) = styler.pseudo(&dom, by_id(&dom, "e"), AFTER).unwrap();
    assert_eq!(
        (text.as_str(), row.value("clear").as_deref()),
        ("", Some("both"))
    );
    assert!(styler.pseudo(&dom, by_id(&dom, "d"), BEFORE).is_none());
    assert!(styler.pseudo(&dom, by_id(&dom, "d"), AFTER).is_none());
    // Pseudo-element rules leave the element itself alone.
    let d = styler.style_of(&dom, by_id(&dom, "d")).unwrap();
    assert_eq!(d.value("color").as_deref(), Some("rgb(1, 2, 3)"));
    assert!(prism_css::select(&dom, "p::before").is_empty());
}

#[test]
fn list_style_and_details() {
    let (dom, styler) = page(
        r#"<style>
          #a { list-style: none }
          #b { list-style: inside square }
        </style>
        <ul id=a><li>x</li></ul><ul id=b></ul>
        <details id=d><summary id=s>more</summary><p id=hidden>x</p></details>
        <details open><summary id=o>more</summary><p id=shown>x</p></details>"#,
    );
    assert_eq!(get(&dom, &styler, "a", "list-style-type"), "none");
    assert_eq!(get(&dom, &styler, "b", "list-style-type"), "square");
    assert_eq!(get(&dom, &styler, "b", "list-style-position"), "inside");
    assert_eq!(get(&dom, &styler, "hidden", "display"), "none");
    assert_eq!(get(&dom, &styler, "shown", "display"), "block");
    assert_eq!(
        get(&dom, &styler, "s", "list-style-type"),
        "disclosure-closed"
    );
    assert_eq!(
        get(&dom, &styler, "o", "list-style-type"),
        "disclosure-open"
    );
}

#[test]
fn noscript_is_hidden() {
    let (dom, styler) = page("<p>Hello</p><noscript id=n><p>Turn on JavaScript</p></noscript>");
    assert_eq!(get(&dom, &styler, "n", "display"), "none");
}

#[test]
fn siblings_with_different_hints_keep_their_own_style() {
    let (dom, styler) = page(
        "<table><tr><td id=r class=t align=right>1.</td><td id=l class=t>title</td></tr></table>",
    );
    assert_eq!(get(&dom, &styler, "r", "text-align"), "right");
    assert_eq!(get(&dom, &styler, "l", "text-align"), "start");
}

#[test]
fn rules_in_no_layer_beat_layered_rules_and_later_layers_beat_earlier_ones() {
    let (dom, s) = page(
        "<style>@layer base, theme;
         @layer theme { #a.x.y { padding-top: 1px } #b { padding-top: 7px !important } }
         @layer base { #a.x.y.z { padding-top: 2px; padding-left: 3px }
                       #b { padding-top: 6px !important } }
         div { padding-top: 4px }
         @layer base.inner { #a { padding-left: 5px } }
         @layer { #c { padding-top: 8px } }
         #c { padding-top: 9px }</style>
         <div id=a class='x y z'></div><div id=b></div><div id=c></div>",
    );
    // An unlayered rule wins over any layered one, however specific.
    assert_eq!(get(&dom, &s, "a", "padding-top"), "4px");
    // A layer's own rules beat the layers nested in it.
    assert_eq!(get(&dom, &s, "a", "padding-left"), "3px");
    // For !important, the earlier layer wins.
    assert_eq!(get(&dom, &s, "b", "padding-top"), "6px");
    assert_eq!(get(&dom, &s, "c", "padding-top"), "9px");
}

#[test]
fn a_shadow_tree_keeps_its_rules_and_the_page_keeps_its_own() {
    let (dom, s) = page(
        "<style>p { padding-top: 1px } .x { padding-left: 2px }</style>
         <div id=h class=x><template shadowrootmode=open>
           <style>:host { padding-top: 5px; padding-left: 6px }
                  :host(.x) { margin-top: 7px } p { padding-left: 3px }</style>
           <p id=s>inside</p><slot></slot><slot name=b>fallback</slot>
         </template><p id=l>light</p><span id=b slot=b>named</span></div>",
    );
    // :host styles the host, but the page's own rules win over it.
    assert_eq!(get(&dom, &s, "h", "padding-top"), "5px");
    assert_eq!(get(&dom, &s, "h", "padding-left"), "2px");
    assert_eq!(get(&dom, &s, "h", "margin-top"), "7px");
    // The page's `p` rule stays out of the shadow tree, and its `p` rule
    // stays out of the page.
    assert_eq!(get(&dom, &s, "s", "padding-top"), "0px");
    assert_eq!(get(&dom, &s, "s", "padding-left"), "3px");
    assert_eq!(get(&dom, &s, "l", "padding-top"), "1px");
    assert_eq!(get(&dom, &s, "l", "padding-left"), "0px");
    // Light children sit in their slots, in place of the fallback.
    let slot = |id| dom.parent(by_id(&dom, id)).map(|p| dom.name(p).to_owned());
    assert_eq!(slot("l").as_deref(), Some("slot"));
    assert_eq!(slot("b").as_deref(), Some("slot"));
    let named = dom.parent(by_id(&dom, "b")).unwrap();
    assert_eq!(dom.children(named).count(), 1);
}

#[test]
fn form_controls_match_their_state() {
    let (dom, s) = page(
        "<style>:enabled { padding-top: 1px } :disabled { padding-top: 2px }
         :checked { padding-left: 3px } :placeholder-shown { padding-left: 4px }</style>
         <input id=a placeholder=Find><input id=b disabled value=x placeholder=Find>
         <input id=c type=checkbox checked><select><option id=d selected>one</select>
         <div id=e disabled></div>",
    );
    assert_eq!(get(&dom, &s, "a", "padding-top"), "1px");
    assert_eq!(get(&dom, &s, "a", "padding-left"), "4px");
    assert_eq!(get(&dom, &s, "b", "padding-top"), "2px");
    assert_eq!(get(&dom, &s, "b", "padding-left"), "0px");
    assert_eq!(get(&dom, &s, "c", "padding-left"), "3px");
    assert_eq!(get(&dom, &s, "d", "padding-left"), "3px");
    // Only form controls are enabled or disabled.
    assert_eq!(get(&dom, &s, "e", "padding-top"), "0px");
}

#[test]
fn positions_sizes_and_repeats_read_back_as_browsers_write_them() {
    let read = |prop: &str, value: &str| declared(&format!("{prop}: {value}"), prop);
    for (value, want) in [
        ("1px", "1px center"),
        ("center left", "left center"),
        ("bottom", "center bottom"),
        ("right 11% bottom", "right 11% bottom"),
        ("bottom 16% left", "left bottom 16%"),
        ("top 17px right 18px", "right 18px top 17px"),
        ("top left", "left top"),
        (
            "left 12px top 13px, center",
            "left 12px top 13px, center center",
        ),
    ] {
        assert_eq!(read("background-position", value), want, "{value}");
    }
    for bad in [
        "left right",
        "top bottom",
        "1% center 2px",
        "50% top 8px",
        "right 7% 50%",
    ] {
        assert_eq!(read("background-position", bad), "", "{bad}");
    }
    // Masks take no three-piece positions.
    assert_eq!(read("mask-position", "left 10px center"), "");
    assert_eq!(
        read("mask-position", "right 30% top 60px"),
        "right 30% top 60px"
    );
    assert_eq!(read("background-size", "1px"), "1px auto");
    assert_eq!(read("background-size", "auto auto"), "auto");
    assert_eq!(
        read("background-size", "auto 1px, 2% 3%, contain"),
        "auto 1px, 2% 3%, contain"
    );
    assert_eq!(read("background-size", "-1px"), "");
    assert_eq!(read("background-repeat", "repeat no-repeat"), "repeat-x");
    assert_eq!(read("background-repeat", "round round"), "round");
    assert_eq!(read("background-repeat", "space repeat"), "space repeat");
    assert_eq!(read("background-repeat", "repeat repeat-x"), "");
    let (dom, styler) = page(
        "<p id=p style='font-size: 40px; background-position: right 7% bottom, top 17px right -18px, \
         calc(10px + 0.5em) center; background-size: calc(10px - 0.5em) 3%'>hi</p>",
    );
    assert_eq!(
        get(&dom, &styler, "p", "background-position"),
        "93% 100%, calc(100% + 18px) 17px, 30px 50%"
    );
    assert_eq!(get(&dom, &styler, "p", "background-size"), "0px 3%");
}

#[test]
fn the_mask_shorthand_sets_each_layer() {
    let mask = "-webkit-mask: url(a.svg) 0 0/contain no-repeat, url(b.svg) center";
    assert_eq!(declared(mask, "mask-size"), "contain, auto");
    assert_eq!(declared(mask, "mask-repeat"), "no-repeat, repeat");
    assert_eq!(declared(mask, "mask-position"), "0px 0px, center center");
    assert_eq!(declared("mask: url(a.svg) red", "mask-image"), "");
    let bg = "background: rgba(0,0,0,0.8) url(a.svg) center no-repeat";
    assert_eq!(declared(bg, "background-position"), "center center");
    assert_eq!(declared(bg, "background-repeat"), "no-repeat");
}

#[test]
fn old_html_attributes_give_hints_that_rules_beat() {
    let (dom, styler) = page(
        "<style>#b { width: 30px }</style>\
         <table id=t cellspacing=0 cellpadding=4 border=2 width=50%>\
         <tr valign=top><td id=a width=40 nowrap bgcolor=ff0000>x</td>\
         <td id=b width=40 align=center>y</td></tr></table>\
         <div id=d align=right>z</div>",
    );
    let cases = [
        ("t", "border-spacing", "0px"),
        ("t", "width", "50%"),
        ("t", "border-top-width", "2px"),
        ("t", "border-top-style", "outset"),
        ("a", "padding-left", "4px"),
        ("a", "border-top-style", "inset"),
        ("a", "width", "40px"),
        ("a", "white-space", "nowrap"),
        ("a", "background-color", "rgb(255, 0, 0)"),
        ("a", "vertical-align", "top"),
        ("b", "width", "30px"),
        ("b", "text-align", "center"),
        ("d", "text-align", "right"),
    ];
    for (id, prop, want) in cases {
        assert_eq!(get(&dom, &styler, id, prop), want, "#{id} {prop}");
    }
}

#[test]
fn custom_properties_feed_var() {
    let (dom, styler) = page(
        "<style>body { --gap: 7px; --fam: monospace } p { margin-top: var(--gap); \
         padding: var(--gap) 2px; } #b { margin-top: var(--none, 3px) } \
         #c { margin-top: var(--none) }</style><p id=a></p><p id=b></p><p id=c></p>",
    );
    assert_eq!(get(&dom, &styler, "a", "margin-top"), "7px");
    assert_eq!(get(&dom, &styler, "a", "padding-top"), "7px");
    assert_eq!(get(&dom, &styler, "a", "padding-left"), "2px");
    assert_eq!(get(&dom, &styler, "b", "margin-top"), "3px");
    // A var() with nothing to read acts as `unset`.
    assert_eq!(get(&dom, &styler, "c", "margin-top"), "0px");
}

#[test]
fn monospace_text_is_smaller_at_the_size_words() {
    let (dom, styler) = page(
        "<style>.m { font-family: monospace } #c { font-size: 2em }</style>\
         <p id=a class=m></p><p id=b class=m style='font-size: large'></p>\
         <p id=c class=m></p><p id=d class=m style='font-size: 16px'></p>",
    );
    assert_eq!(get(&dom, &styler, "a", "font-size"), "13px");
    assert_eq!(get(&dom, &styler, "b", "font-size"), "16px");
    assert_eq!(get(&dom, &styler, "c", "font-size"), "26px");
    // A size in pixels stays as written.
    assert_eq!(get(&dom, &styler, "d", "font-size"), "16px");
}

#[test]
fn flex_and_grid_items_are_block_level() {
    let (dom, styler) = page(
        "<div style='display: flex'><span id=a></span></div>\
         <div style='display: grid'><em id=b style='display: inline-flex'></em></div>\
         <div><span id=c></span></div>",
    );
    assert_eq!(get(&dom, &styler, "a", "display"), "block");
    assert_eq!(get(&dom, &styler, "b", "display"), "flex");
    assert_eq!(get(&dom, &styler, "c", "display"), "inline");
}

#[test]
fn values_compute_the_way_the_specs_say() {
    let (dom, styler) = page(
        "<ul id=a style='align-items: flex-end; word-spacing: normal; letter-spacing: 0'>\
         <li id=b><ul id=c></ul></li></ul>",
    );
    assert_eq!(get(&dom, &styler, "a", "list-style-type"), "disc");
    assert_eq!(get(&dom, &styler, "c", "list-style-type"), "circle");
    assert_eq!(get(&dom, &styler, "a", "align-items"), "flow-end");
    assert_eq!(get(&dom, &styler, "a", "word-spacing"), "0px");
    assert_eq!(get(&dom, &styler, "a", "letter-spacing"), "normal");
    assert_eq!(
        declared("font: oblique 4px/20px serif", "font-style"),
        "oblique"
    );
}

#[test]
fn check_boxes_and_radio_buttons_get_chromes_margins() {
    let (dom, styler) = page("<input type=checkbox id=c><input type=RADIO id=r><input id=t>");
    assert_eq!(get(&dom, &styler, "c", "margin-left"), "4px");
    assert_eq!(get(&dom, &styler, "c", "margin-bottom"), "3px");
    assert_eq!(get(&dom, &styler, "r", "margin-left"), "5px");
    assert_eq!(get(&dom, &styler, "r", "margin-bottom"), "0px");
    assert_eq!(get(&dom, &styler, "t", "margin-left"), "0px");
}

#[test]
fn hidden_inputs_stay_hidden() {
    let (dom, styler) =
        page("<style>input { display: block }</style><input type=Hidden id=h><input id=t>");
    assert_eq!(get(&dom, &styler, "h", "display"), "none");
    assert_eq!(get(&dom, &styler, "t", "display"), "block");
}
