// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests for the style stage: the property table, values, selectors,
//! the cascade, inheritance, style sharing and restyling.

use prism_css::{COUNT, Declarations, Prop, Styler};
use prism_dom::{Dom, NodeId, NodeKind};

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
        (
            "font-family: BBC Reith Serif, serif",
            "font-family",
            "\"BBC Reith Serif\", serif",
        ),
        (
            "font-variation-settings: 'wdth' 25,\"ROND\" 0",
            "font-variation-settings",
            "\"wdth\" 25, \"ROND\" 0",
        ),
        (
            "font-variation-settings: wdth 25",
            "font-variation-settings",
            "",
        ),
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
        ("display: -webkit-flex", "display", "flex"),
        ("display: -webkit-inline-flex", "display", "inline-flex"),
        ("display: -ms-flexbox", "display", ""),
        ("-webkit-flex-direction: column", "flex-direction", "column"),
        ("-webkit-box-sizing: border-box", "box-sizing", "border-box"),
        (
            "container: card / inline-size",
            "container-type",
            "inline-size",
        ),
        ("container: card / inline-size", "container-name", "card"),
        ("container: card", "container-type", "normal"),
        ("display: -webkit-box", "display", "-webkit-box"),
        ("-webkit-line-clamp: 3", "-webkit-line-clamp", "3"),
        (
            "-webkit-box-orient: vertical",
            "-webkit-box-orient",
            "vertical",
        ),
        ("list-style: none", "list-style-type", "none"),
        ("list-style: none outside none", "list-style-type", "none"),
        (
            "list-style: inside url(a.png)",
            "list-style-position",
            "inside",
        ),
        ("list-style: square", "list-style-type", "square"),
        ("list-style: none none none", "list-style-type", ""),
        ("width: 10cqi", "width", "10cqi"),
        (
            "width: calc(100cqw - 2cqmin)",
            "width",
            "calc(-2cqmin + 100cqw)",
        ),
        (
            "padding-left: calc(clamp(24px, 4vw, 96px) - 8px)",
            "padding-left",
            "calc(clamp(24px, 4vw, 96px) + -8px)",
        ),
        (
            "transform: rotate(calc(2 * 45deg))",
            "transform",
            "rotate(90deg)",
        ),
        (
            "contain-intrinsic-size: 10px 500px",
            "contain-intrinsic-size",
            "10px 500px",
        ),
        (
            "contain-intrinsic-size: auto 1px",
            "contain-intrinsic-size",
            "auto 1px",
        ),
        (
            "contain-intrinsic-size: 2px 2px",
            "contain-intrinsic-size",
            "2px",
        ),
        (
            "contain-intrinsic-size: none auto 1em",
            "contain-intrinsic-size",
            "none auto 1em",
        ),
        ("margin-inline: 1px 2px", "margin-left", "1px"),
        ("margin-inline: 1px 2px", "margin-right", "2px"),
        ("padding-inline-end: 3px", "padding-right", "3px"),
        ("inset-inline: 4px", "right", "4px"),
        ("border-inline-start: 5px solid", "border-left-width", "5px"),
        ("columns: 3 120px", "column-count", "3"),
        ("columns: 3 120px", "column-width", "120px"),
        ("width: min(10px, 2em)", "width", "min(10px, 2em)"),
        (
            "width: clamp(1px, 50%, 3px)",
            "width",
            "clamp(1px, 50%, 3px)",
        ),
        ("width: clamp(1px, 50%)", "width", ""),
        (
            "width: round(up, 10vw, 1px)",
            "width",
            "round(up, 10vw, 1px)",
        ),
        ("width: round(1px)", "width", ""),
        ("width: 2lh", "width", "2lh"),
        (
            "width: min(151px, max(calc(27vh - 123px), 78px))",
            "width",
            "min(151px, max(-123px + 27vh, 78px))",
        ),
        ("width: max(10px, 2)", "width", ""),
        ("width: calc(2 * max(1px, 3px))", "width", "calc(6px)"),
        ("color: hwb(120 0% 50%)", "color", "rgb(0, 128, 0)"),
        (
            "color: color-mix(in srgb, #181817 50%, transparent)",
            "color",
            "rgba(24, 24, 23, 0.5)",
        ),
        (
            "color: color-mix(in oklab, red, blue)",
            "color",
            "rgb(128, 0, 128)",
        ),
        (
            "border: 2px solid color-mix(in oklch longer hue, red 25%, white)",
            "border-top-width",
            "2px",
        ),
        ("color: color-mix(red, blue)", "color", ""),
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
    // A variant and a stretch may come with the style and the weight,
    // and any of the four may be `normal`.
    let font = "font: normal normal 400 1rem/1.5rem arial";
    assert_eq!(declared(font, "line-height"), "1.5rem");
    let font = "font: italic small-caps bold condensed 12px/2 serif";
    assert_eq!(declared(font, "font-weight"), "bold");
    assert_eq!(
        declared("font: small-caps small-caps 12px serif", "font"),
        ""
    );
    // Only the color of `background` is kept so far.
    let bg = "background: url(a.png) no-repeat 0 0 / 10px #f8f9fa";
    assert_eq!(declared(bg, "background-color"), "rgb(248, 249, 250)");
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

    // A class on the `<style>` element leaves its sheet as it was, and
    // the element is inside `<head>`, which is `display: none`, so
    // nothing is styled at all.
    dom.set_attr(by_id(&dom, "css"), "class", "x");
    assert_eq!(styler.restyle(&mut dom).styled, 0);
    // A sheet for print only takes its rules away.
    dom.set_attr(by_id(&dom, "css"), "media", "print");
    styler.restyle(&mut dom);
    assert_eq!(get(&dom, &styler, "p", "width"), "auto");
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
fn rules_in_layers_beat_hints_too() {
    // Hints come before every author rule, those in `@layer` blocks too,
    // so Tailwind's layered `h-auto` undoes an image's height attribute.
    let (dom, styler) = page(
        "<style>@layer utilities { .h-auto { height: auto } }</style>\
         <img id=a class=h-auto width=200 height=100>",
    );
    assert_eq!(get(&dom, &styler, "a", "height"), "auto");
    assert_eq!(get(&dom, &styler, "a", "width"), "200px");
}

#[test]
fn nested_rules_apply_to_the_rule_they_are_in() {
    // Fastly's sheets nest most rules (`._banner { ...; &[hidden] { display:
    // none } }`); PRISM dropped every nested rule.
    let (dom, styler) = page(
        "<style>.a { color: red; &.b { width: 1px } .c { height: 2px } > p { order: 3 }\
         @media (min-width: 1px) { margin-top: 4px; .d & { padding-top: 5px } } color: blue }\
         .a { &[hidden] { display: none } }</style>\
         <div class='a b' id=x><span class=c id=y></span><p id=z></p></div>\
         <div class=d><div class=a id=w></div></div><div class=a id=h hidden></div><p id=q></p>",
    );
    assert_eq!(get(&dom, &styler, "x", "width"), "1px");
    assert_eq!(get(&dom, &styler, "y", "height"), "2px");
    assert_eq!(get(&dom, &styler, "z", "order"), "3");
    assert_eq!(get(&dom, &styler, "q", "order"), "0");
    assert_eq!(get(&dom, &styler, "x", "margin-top"), "4px");
    assert_eq!(get(&dom, &styler, "w", "padding-top"), "5px");
    assert_eq!(get(&dom, &styler, "x", "padding-top"), "0px");
    assert_eq!(get(&dom, &styler, "x", "color"), "rgb(0, 0, 255)");
    assert_eq!(get(&dom, &styler, "h", "display"), "none");
    assert_eq!(get(&dom, &styler, "w", "width"), "auto");
}

#[test]
fn registered_custom_properties_have_initial_values() {
    // Tailwind 4 writes `border-style: var(--tw-border-style)` and gives
    // `--tw-border-style` its `solid` only in an `@property` rule, which
    // does not inherit: a parent's `dashed` stays with the parent.
    let (dom, styler) = page(
        "<style>@property --tw-border-style { syntax: '*'; inherits: false; initial-value: solid }\
         @property --gap { syntax: '<length>'; inherits: true; initial-value: 5px }\
         @property --broken { initial-value: 1px }\
         p { border-style: var(--tw-border-style); margin-top: var(--gap); margin-left: var(--broken, 3px) }\
         #a { --tw-border-style: dashed; --gap: 7px }</style>\
         <div id=a><p id=b></p></div><p id=c></p>",
    );
    assert_eq!(get(&dom, &styler, "b", "border-top-style"), "solid");
    assert_eq!(get(&dom, &styler, "b", "margin-top"), "7px");
    assert_eq!(get(&dom, &styler, "c", "border-top-style"), "solid");
    assert_eq!(get(&dom, &styler, "c", "margin-top"), "5px");
    assert_eq!(get(&dom, &styler, "c", "margin-left"), "3px");
}

#[test]
fn env_gives_zero_insets_and_otherwise_its_fallback() {
    // Intuit's hero is `calc(100svh + env(safe-area-inset-top, 0px) + ...)`
    // tall; a desktop window has no insets, and names it does not know
    // take the fallback.
    let (dom, styler) = page(
        "<style>#a { height: calc(100px + env(safe-area-inset-top, 9px)) }\
         #b { width: env(titlebar-area-width, 30px); --gap: env(keyboard-inset-height); margin-top: var(--gap) }\
         #c { width: env(nonsense) }</style><p id=a></p><p id=b></p><p id=c></p>",
    );
    assert_eq!(get(&dom, &styler, "a", "height"), "100px");
    assert_eq!(get(&dom, &styler, "b", "width"), "30px");
    assert_eq!(get(&dom, &styler, "b", "margin-top"), "0px");
    assert_eq!(get(&dom, &styler, "c", "width"), "auto");
}

#[test]
fn revert_takes_the_browser_sheets_value() {
    // Weather.com's footer rule `height: revert` undoes a 1px height, and
    // `revert` on a paragraph's margin brings back the browser's 1em.
    let (dom, styler) = page(
        "<style>p { margin: 0; display: flex; height: 1px; color: red }\
         .r { margin: revert; display: revert; height: revert; color: revert }</style>\
         <div style='color: blue'><p id=a class=r></p><p id=b></p></div>",
    );
    assert_eq!(get(&dom, &styler, "a", "margin-top"), "16px");
    assert_eq!(get(&dom, &styler, "a", "display"), "block");
    assert_eq!(get(&dom, &styler, "a", "height"), "auto");
    assert_eq!(get(&dom, &styler, "a", "color"), "rgb(0, 0, 255)");
    assert_eq!(get(&dom, &styler, "b", "height"), "1px");
}

#[test]
fn all_sets_every_property_but_direction() {
    // Roku's accordion headings: `all: unset` takes away an h3's margins
    // and block display; `direction` keeps its value.
    let (dom, styler) = page(
        "<style>h3 { all: unset } p { all: initial }</style>\
         <div style='color: blue; direction: rtl'><h3 id=a></h3><p id=b></p></div>",
    );
    assert_eq!(get(&dom, &styler, "a", "margin-top"), "0px");
    assert_eq!(get(&dom, &styler, "a", "display"), "inline");
    assert_eq!(get(&dom, &styler, "a", "color"), "rgb(0, 0, 255)");
    assert_eq!(get(&dom, &styler, "a", "direction"), "rtl");
    assert_eq!(get(&dom, &styler, "b", "color"), "rgb(0, 0, 0)");
    assert_eq!(get(&dom, &styler, "b", "direction"), "rtl");
}

#[test]
fn container_rules_test_the_nearest_container_of_their_name() {
    use prism_css::Container;
    let (mut dom, mut styler) = page(
        "<style>@container (min-width: 300px) { p { width: 1px } }\
         @container side (max-width: 100px) { p { height: 2px } }\
         @container side (max-width: 100px) { @container (min-width: 300px) { p { order: 3 } } }</style>\
         <div id=side><div id=main><p id=a></p></div><p id=b></p></div>",
    );
    // Before layout has measured any container, no condition holds.
    assert!(styler.has_container_rules());
    assert_eq!(get(&dom, &styler, "a", "width"), "auto");
    let (side, main) = (by_id(&dom, "side"), by_id(&dom, "main"));
    let named = |w: f32| Container {
        name: Some("side".into()),
        size: [w, f32::NAN],
    };
    let unnamed = |w: f32| Container {
        name: None,
        size: [w, f32::NAN],
    };
    assert!(styler.set_containers(vec![(side, named(90.0)), (main, unnamed(400.0))]));
    styler.restyle_all(&mut dom);
    // #a's nearest container is #main, 400px wide; `side` is further up.
    assert_eq!(get(&dom, &styler, "a", "width"), "1px");
    assert_eq!(get(&dom, &styler, "a", "height"), "2px");
    assert_eq!(get(&dom, &styler, "a", "order"), "3");
    // #b's only container is `side`, 90px wide.
    assert_eq!(get(&dom, &styler, "b", "width"), "auto");
    assert_eq!(get(&dom, &styler, "b", "height"), "2px");
    assert_eq!(get(&dom, &styler, "b", "order"), "0");
    // The same sizes again change nothing.
    assert!(!styler.set_containers(vec![(side, named(90.0)), (main, unnamed(400.0))]));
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
fn a_broken_custom_property_leaves_the_fallback() {
    let (dom, styler) = page(
        "<style>body { --bad: var(--none); } \
         #a { margin-top: var(--bad, 4px) } #b { color: light-dark(red, blue) }</style>\
         <p id=a></p><p id=b></p>",
    );
    assert_eq!(get(&dom, &styler, "a", "margin-top"), "4px");
    assert_eq!(get(&dom, &styler, "b", "color"), "rgb(255, 0, 0)");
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

#[test]
fn content_reads_and_writes_back_like_the_css_tests() {
    let cases = [
        ("open-quote / \"alt text\"", "open-quote / \"alt text\""),
        ("counter(n, dECiMaL)", "counter(n)"),
        (
            "counters(n, \".\", DECIMAL) \"x\"",
            "counters(n, \".\") \"x\"",
        ),
        (
            "counter(n, symbols(symbolic \"a\"))",
            "counter(n, symbols(\"a\"))",
        ),
        (
            "counter(n, symbols(numeric \"a\" \"b\"))",
            "counter(n, symbols(numeric \"a\" \"b\"))",
        ),
        ("url(\"p.svg\") \"hi\"", "url(\"p.svg\") \"hi\""),
        ("counter(\\})", "counter(\\})"),
    ];
    for (css, want) in cases {
        assert_eq!(
            declared(&format!("content: {css}"), "content"),
            want,
            "{css}"
        );
    }
    let refused = [
        "attr()",
        "counter()",
        "counters(n)",
        "counter(n, none)",
        "counter(n, symbols(fixed))",
        "counter(n, symbols(numeric \"a\"))",
        "counter(n, symbols(additive \"a\" \"b\"))",
        "\"a\" / url(\"p.svg\")",
        "\"a\" / no-close-quote",
        "/ \"a\"",
        "\"a\" /",
    ];
    for css in refused {
        assert_eq!(declared(&format!("content: {css}"), "content"), "", "{css}");
    }
}

#[test]
fn small_large_dynamic_and_container_units_are_viewport_units() {
    let mut dom = Dom::from_html(
        "<style>#a { height: 10dvh; width: 10svw; min-height: 10lvh; max-width: 10cqw }
         #b { height: calc(100dvh - 72px); width: 10dvmin; margin-top: 2lh }</style>
         <div id=a></div><div id=b></div>",
    );
    let mut styler = Styler::new(false);
    styler.set_viewport(1000.0, 500.0);
    styler.style_page(&mut dom);
    assert_eq!(get(&dom, &styler, "a", "height"), "50px");
    assert_eq!(get(&dom, &styler, "a", "width"), "100px");
    assert_eq!(get(&dom, &styler, "a", "min-height"), "50px");
    assert_eq!(get(&dom, &styler, "a", "max-width"), "100px");
    assert_eq!(get(&dom, &styler, "b", "height"), "428px");
    assert_eq!(get(&dom, &styler, "b", "width"), "50px");
    // `lh` is a line height, not a viewport unit. A `normal` one is the
    // font's: 18px at 16px, as in Times, when the styler has no fonts.
    assert_eq!(get(&dom, &styler, "b", "margin-top"), "36px");
}

#[test]
fn lengths_round_to_steps_and_count_line_heights() {
    // Apple's footer links pad themselves out to 24px: `max(round(up,
    // calc(24px - 1lh) / 2, 1px), 0px)`.
    let width = |value: &str| {
        let html =
            format!("<p id=p style='font-size: 12px; line-height: 17px; width: {value}'>x</p>");
        let (dom, styler) = page(&html);
        get(&dom, &styler, "p", "width")
    };
    assert_eq!(
        width("max(round(up, calc(24px - 1lh) / 2, 1px), 0px)"),
        "4px"
    );
    assert_eq!(width("round(1.24em, 1px)"), "15px");
    assert_eq!(width("round(down, 109px, 10px)"), "100px");
    assert_eq!(width("round(to-zero, 109px, 10px)"), "100px");
    assert_eq!(width("round(up, 100px, 10px)"), "100px");
    assert_eq!(width("mod(105px, 20px)"), "5px");
    assert_eq!(width("rem(105px, 20px)"), "5px");
    assert_eq!(width("calc(2lh + 1px)"), "35px");
    // A step of zero gives no number, which counts as zero.
    assert_eq!(width("round(5px, 0px)"), "0px");
}

#[test]
fn nth_child_counts_only_the_elements_after_of() {
    // CNN's cards: the first link in a card is a block, whatever comes
    // before it.
    let (dom, styler) = page(
        "<style>.a { width: 1px } :nth-child(1 of .a) { width: 2px }
         :nth-last-child(1 of .a, .b) { height: 3px } i:nth-child(1 of .a) { width: 9px }</style>
         <div><i id=x></i><p id=p class=a></p><p id=q class=a></p><p id=r class=b></p><i id=y></i></div>",
    );
    assert_eq!(get(&dom, &styler, "x", "width"), "auto");
    assert_eq!(get(&dom, &styler, "p", "width"), "2px");
    assert_eq!(get(&dom, &styler, "q", "width"), "1px");
    assert_eq!(get(&dom, &styler, "q", "height"), "auto");
    assert_eq!(get(&dom, &styler, "r", "height"), "3px");
    assert_eq!(get(&dom, &styler, "y", "height"), "auto");
}

#[test]
fn a_source_gives_its_image_a_size() {
    // Mozilla's tiles: the wide window's file has another shape.
    let mut dom = Dom::from_html(
        "<picture id=p>\
         <source media='(max-width: 10px)' srcset=a.png width=1 height=1>\
         <source type=text/x srcset=b.png width=2 height=2>\
         <source id=s srcset=c.png width=1400 height=700>\
         <source srcset=d.png width=3 height=3>\
         <img id=a src=e.png width=1400 height=1120></picture>\
         <picture><source srcset=c.png><img id=b src=e.png width=5 height=6></picture>",
    );
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    assert_eq!(get(&dom, &styler, "a", "aspect-ratio"), "auto 1400 / 700");
    assert_eq!(get(&dom, &styler, "a", "height"), "700px");
    // A source with no size leaves the image its own.
    assert_eq!(get(&dom, &styler, "b", "height"), "6px");
    // The source changes: so does the image.
    dom.take_changes();
    dom.set_attr(by_id(&dom, "s"), "height", "300");
    styler.restyle(&mut dom);
    assert_eq!(get(&dom, &styler, "a", "height"), "300px");
}

#[test]
fn clip_path_shapes_are_read_by_their_grammar() {
    let read = |clip: &str| {
        let mut dom = Dom::from_html("<p id=a></p>");
        dom.set_attr(
            by_id(&dom, "a"),
            "style",
            &format!("font-size:20px;clip-path:{clip}"),
        );
        let mut styler = Styler::new(false);
        styler.style_page(&mut dom);
        get(&dom, &styler, "a", "clip-path")
    };
    for (given, computed) in [
        ("inset(1em 0 round 0 1px)", "inset(20px 0px round 0px 1px)"),
        ("rect(0 1% auto 1em)", "inset(0px 99% 0% 20px)"),
        (
            "xywh(0 1% 2px 1em)",
            "inset(1% calc(100% - 2px) calc(99% - 20px) 0px)",
        ),
        ("circle(closest-side at top right)", "circle(at right top)"),
        ("ellipse(1em 5% at 10%)", "ellipse(20px 5% at 10% center)"),
        (
            "polygon(evenodd, 1em 2px, 3% 0)",
            "polygon(evenodd, 20px 2px, 3% 0px)",
        ),
        ("path('M1,2h3z')", "path(\"M 1 2 h 3 Z\")"),
        (
            "shape(from 0 0, arc to 1em 2px of 5% small cw)",
            "shape(from 0px 0px, arc to 20px 2px of 5% cw)",
        ),
        ("border-box circle()", "circle()"),
        // Broken shapes are not read.
        ("circle(-1px)", "none"),
        ("polygon(1px)", "none"),
        ("path('h 3')", "none"),
        ("path('M0 0, L1 1')", "none"),
        ("shape(from 0 0)", "none"),
        ("rect(0 1% auto)", "none"),
    ] {
        assert_eq!(read(given), computed, "{given}");
    }
}

#[test]
fn nothing_inside_display_none_is_styled() {
    let html = "<style>.off { display: none } b { color: red }</style>\
                <div id=box class=off><p id=in>a <b id=deep>b</b></p></div><p id=out>c</p>";
    for beams in [false, true] {
        let mut dom = Dom::from_html(html);
        let mut styler = Styler::new(beams);
        styler.style_page(&mut dom);
        let (b, inner, deep) = (by_id(&dom, "box"), by_id(&dom, "in"), by_id(&dom, "deep"));
        assert_eq!(get(&dom, &styler, "box", "display"), "none");
        assert_eq!(get(&dom, &styler, "out", "display"), "block");
        assert!(dom.descendants(b).all(|n| dom.style(n).is_none()));
        // Asked for, as by `getComputedStyle`, it is worked out then.
        assert_eq!(get(&dom, &styler, "in", "display"), "block");
        assert_eq!(get(&dom, &styler, "deep", "color"), "rgb(255, 0, 0)");
        assert!(dom.style(inner).is_none());

        // Shown: the whole subtree is styled.
        dom.take_changes();
        dom.set_attr(b, "class", "on");
        styler.restyle(&mut dom);
        assert_eq!(get(&dom, &styler, "in", "display"), "block");
        assert_eq!(get(&dom, &styler, "deep", "color"), "rgb(255, 0, 0)");
        assert!(dom.descendants(b).all(|n| dom.style(n).is_some()));

        // Hidden again: no old style stays behind below it.
        dom.take_changes();
        dom.set_attr(b, "class", "off");
        styler.restyle(&mut dom);
        assert!(dom.descendants(b).all(|n| dom.style(n).is_none()));

        // A change inside it stays unstyled.
        dom.take_changes();
        dom.set_attr(deep, "class", "x");
        assert_eq!(styler.restyle(&mut dom).styled, 0);
        assert!(dom.style(deep).is_none());
    }
}

/// Sheets that come late, go or change give the styles of a page that had
/// them from the start.
#[test]
fn sheets_that_come_and_go_leave_the_right_styles() {
    let html = |sheets: &str| {
        format!(
            "{sheets}<div class=a id=a><p class=b id=p>one</p><i id=i>two</i></div>
             <section class=c id=s><b id=b>three</b></section>"
        )
    };
    let first =
        "<style id=x>.a { color: red; --m: 4px } .b { width: 10px } p { height: 1px }</style>";
    let last = "<style id=z>.b { width: 30px } .c > b { top: 2px } .a i { left: var(--m) }</style>";
    let middle = "@layer low { .c { color: green } }
        @media (min-width: 1px) { .b { width: 20px !important } .a { color: blue } }
        .a p { height: 5px } b:first-child { right: 7px }";
    let mut dom = Dom::from_html(&html(&format!("{first}{last}")));
    let mut styler = Styler::new(false);
    styler.keep_sheets(true);
    styler.style_page(&mut dom);
    dom.take_changes();

    let same = |dom: &Dom, styler: &Styler, sheets: String, step: &str| {
        let (new, fresh) = page(&html(&sheets));
        for id in ["a", "p", "i", "s", "b"] {
            for prop in ["color", "width", "height", "top", "left", "right"] {
                let (now, want) = (get(dom, styler, id, prop), get(&new, &fresh, id, prop));
                assert_eq!(now, want, "{step}: {prop} of {id}");
            }
        }
    };
    let second = format!("<style>{middle}</style>");
    let head = dom.parent(by_id(&dom, "x")).expect("a parent");

    // One arrives between the two.
    let new = dom.create_element("style");
    let text = dom.create_text(middle);
    dom.append(new, text);
    dom.insert(head, new, Some(by_id(&dom, "z")));
    styler.restyle(&mut dom);
    dom.take_changes();
    same(&dom, &styler, format!("{first}{second}{last}"), "one came");

    // The last goes first.
    dom.insert(head, by_id(&dom, "z"), Some(by_id(&dom, "x")));
    styler.restyle(&mut dom);
    dom.take_changes();
    same(&dom, &styler, format!("{last}{first}{second}"), "order");

    // One goes, and comes back twice.
    dom.remove(new);
    styler.restyle(&mut dom);
    dom.take_changes();
    same(&dom, &styler, format!("{last}{first}"), "one went");
    for _ in 0..2 {
        let again = dom.create_element("style");
        let text = dom.create_text(middle);
        dom.append(again, text);
        dom.append(head, again);
    }
    styler.restyle(&mut dom);
    same(
        &dom,
        &styler,
        format!("{last}{first}{second}{second}"),
        "twice",
    );
}
