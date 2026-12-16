// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Layout of small pages, with the fixed-size test font (every letter is
//! as wide as the font is tall, like Ahem).

use prism_css::{Styler, select};
use prism_dom::Dom;
use prism_layout::{Layout, Page};

fn lay_out(html: &str, beams: bool) -> (Dom, Page) {
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.set_viewport(800.0, 600.0);
    styler.style_page(&mut dom);
    let (page, _) = Layout::new(beams).layout(&dom, &styler, [800.0, 600.0]);
    (dom, page)
}

/// The border box of the first element matching `sel`.
fn rect(dom: &Dom, page: &Page, sel: &str) -> [f32; 4] {
    let node = select(dom, sel)[0];
    page.rect(node).expect("the element has a box")
}

const BASE: &str = "<style>body{margin:0;font-size:10px;line-height:10px}</style>";

#[test]
fn blocks_stack() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='height:20px;margin:5px 10px'></div><div id=b style='height:30px;padding:2px'></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [10.0, 5.0, 780.0, 20.0]);
    assert_eq!(rect(&dom, &page, "#b"), [0.0, 30.0, 800.0, 34.0]);
}

#[test]
fn margins_collapse() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='margin-bottom:20px;height:10px'></div><div id=b style='margin-top:30px;height:10px'></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#b")[1], 40.0);
}

#[test]
fn text_wraps() {
    let (dom, page) = lay_out(
        &format!("{BASE}<div id=a style='width:50px'>aaa bbb ccc</div>"),
        false,
    );
    // Each word is 30px; two words with a space are 70px, so one a line.
    assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 50.0, 30.0]);
}

#[test]
fn inline_block_shrinks() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div><span id=a style='display:inline-block;padding:1px'>xxxx</span></div>"
        ),
        false,
    );
    let r = rect(&dom, &page, "#a");
    assert_eq!([r[2], r[3]], [42.0, 12.0]);
}

#[test]
fn flex_row_grows() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:flex;width:300px'><div id=a style='flex:1'></div><div id=b style='flex:2;height:10px'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 100.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#b"), [100.0, 0.0, 200.0, 10.0]);
}

#[test]
fn flex_column_centers() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:flex;flex-direction:column;align-items:center;justify-content:flex-end;height:100px;width:100px'><div id=a style='width:20px;height:20px'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [40.0, 80.0, 20.0, 20.0]);
}

#[test]
fn grid_tracks() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;grid-template-columns:100px 1fr;width:300px;gap:10px'><div id=a style='height:20px'></div><div id=b></div><div id=c style='grid-column:1/3;height:5px'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 100.0, 20.0]);
    assert_eq!(rect(&dom, &page, "#b"), [110.0, 0.0, 190.0, 20.0]);
    assert_eq!(rect(&dom, &page, "#c"), [0.0, 30.0, 300.0, 5.0]);
}

#[test]
fn table_columns() {
    let (dom, page) = lay_out(
        &format!(
            "<!DOCTYPE html>{BASE}<table style='border-spacing:0'><tr><td id=a>xx</td><td id=b>xxxx</td></tr><tr><td id=c colspan=2>x</td></tr></table>"
        ),
        false,
    );
    let (a, b, c) = (
        rect(&dom, &page, "#a"),
        rect(&dom, &page, "#b"),
        rect(&dom, &page, "#c"),
    );
    // The UA sheet gives cells 1px padding.
    assert_eq!([a[2], b[2]], [22.0, 42.0]);
    assert_eq!(b[0], a[0] + 22.0);
    assert_eq!(c[2], 64.0);
    assert_eq!(c[1], a[1] + a[3]);
}

#[test]
fn floats_push_text() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='width:100px'><div id=f style='float:left;width:30px;height:20px'></div><span id=t>xx</span></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#f"), [0.0, 0.0, 30.0, 20.0]);
    assert_eq!(rect(&dom, &page, "#t")[0], 30.0);
}

#[test]
fn absolute_and_relative() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='position:relative;left:5px;top:7px;margin:10px;height:50px'><div id=a style='position:absolute;right:0;bottom:0;width:10px;height:10px'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [785.0, 57.0, 10.0, 10.0]);
}

#[test]
fn text_moves_once_with_its_relative_inline() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<p style='margin:0'><a id=a style='position:relative;top:38px;left:4px'>Donate</a></p>"
        ),
        false,
    );
    let a = rect(&dom, &page, "#a");
    assert_eq!([a[0], a[1]], [4.0, 38.0]);
    let text = dom.first_child(select(&dom, "#a")[0]).unwrap();
    let t = page.rect(text).expect("the text has a box");
    assert_eq!([t[0], t[1]], [4.0, 38.0]);
}

#[test]
fn an_icon_sized_by_its_aspect_ratio_stays_on_its_line() {
    // MDN's sidebar: a link that shrinks to fit holds a name and an empty
    // icon 10 pixels tall that is twice as wide as it is tall.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='float:left'><a>abc<span id=i style='display:inline-block;height:10px;aspect-ratio:2'></span></a></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#i"), [30.0, 0.0, 20.0, 10.0]);
    assert_eq!(rect(&dom, &page, "div")[2], 50.0);
}

#[test]
fn beams_match_one_thread() {
    let mut html = String::from(BASE);
    for i in 0..300 {
        html.push_str(&format!(
            "<div style='display:flex'><p style='flex:1'>item {i} words words</p><span style='display:inline-block;width:{}px'>x</span></div>",
            i % 50
        ));
    }
    let (_, one) = lay_out(&html, false);
    let (_, many) = lay_out(&html, true);
    assert_eq!(one.out.len(), many.out.len());
    for (a, b) in one.out.iter().zip(&many.out) {
        assert_eq!([a.page, [a.w, a.h]], [b.page, [b.w, b.h]]);
    }
}

#[test]
fn floats_side_by_side() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='float:left;width:20px;height:10px;margin-right:2px'></div><div id=b style='float:left;width:20px;height:10px'></div><div id=c style='float:right;width:20px;height:10px'></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 20.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#b"), [22.0, 0.0, 20.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#c"), [780.0, 0.0, 20.0, 10.0]);
}

#[test]
fn grid_areas_place_items_by_name() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;width:300px;grid-template-columns:100px 1fr;grid-template-areas:\"head head\" \"side main\"'><div id=main style='grid-area:main'></div><div id=side style='grid-area:side;height:20px'></div><div id=head style='grid-area:head;height:10px'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#head"), [0.0, 0.0, 300.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#side"), [0.0, 10.0, 100.0, 20.0]);
    assert_eq!(rect(&dom, &page, "#main"), [100.0, 10.0, 200.0, 20.0]);
}

#[test]
fn grid_area_finds_named_start_and_end_lines() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;width:300px;grid-template-columns:[nav-start] 50px [nav-end main-start] 1fr [main-end]'><div id=main style='grid-area:main;height:10px'></div><div id=nav style='grid-area:nav;height:10px'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#nav"), [0.0, 0.0, 50.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#main"), [50.0, 0.0, 250.0, 10.0]);
}

#[test]
fn grid_template_sets_rows_columns_and_areas() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;width:300px;grid-template:\"a b\" 30px / 40px 1fr'><div id=b style='grid-area:b'></div><div id=a style='grid-area:a'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 40.0, 30.0]);
    assert_eq!(rect(&dom, &page, "#b"), [40.0, 0.0, 260.0, 30.0]);
}

#[test]
fn before_and_after_make_boxes() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.row::after{{content:'';display:table;clear:both}} #a::before{{content:'ab'}}
             #b::after{{content:'xyz';display:block;height:7px}}</style>
             <div id=r class=row><div style='float:left;width:30px;height:20px'></div></div>
             <div><span id=a style='display:inline-block'>cd</span></div><div id=b>x</div>"
        ),
        false,
    );
    // The clearfix box below the float makes the row as tall as it.
    assert_eq!(rect(&dom, &page, "#r")[3], 20.0);
    // `ab` comes before `cd`: four letters of 10px.
    assert_eq!(rect(&dom, &page, "#a")[2], 40.0);
    // A line of text, then the 7px `::after` block.
    assert_eq!(rect(&dom, &page, "#b")[3], 17.0);
}

#[test]
fn button_wraps_its_own_text() {
    let (dom, page) = lay_out(
        &format!("{BASE}<style>button{{font-size:10px}}</style><div><button>ab</button></div>"),
        false,
    );
    // Two letters of 10px, 7px padding and a 1px border on each side;
    // one 10px line, 2px padding and a 1px border above and below.
    let r = rect(&dom, &page, "button");
    assert_eq!([r[2], r[3]], [36.0, 16.0]);
}

#[test]
fn images_in_a_line_leave_room_beside_them() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div><a><img width=16 height=16 style='margin-right:2px'></a><span id=s>ab</span></div>
             <div><img style='float:left;width:30px;height:5px'><span id=t>cd</span></div>"
        ),
        false,
    );
    // The text goes right after the image and its 2px margin, on its line.
    let s = rect(&dom, &page, "#s");
    assert_eq!(s[0], 18.0);
    assert!(rect(&dom, &page, "img")[1] < s[1] + s[3]);
    // A floated image with a set width takes only that much room.
    assert_eq!(rect(&dom, &page, "#t")[0], 30.0);
}

#[test]
fn svg_takes_its_shape_from_the_view_box() {
    // Only a viewBox: as wide as the page, as tall as its shape says.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<svg id=a viewBox='0 0 40 10' style='display:block'></svg>\
             <svg id=b viewBox='0 0 40 10' style='display:block;height:20px'></svg>\
             <svg id=c width='2em' height=10 style='display:block;font-size:10px'></svg>\
             <svg id=d style='display:block'></svg>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2..], [800.0, 200.0]);
    assert_eq!(rect(&dom, &page, "#b")[2..], [80.0, 20.0]);
    assert_eq!(rect(&dom, &page, "#c")[2..], [20.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#d")[2..], [300.0, 150.0]);
}

#[test]
fn flex_items_center_inside_a_min_height() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:flex;align-items:center;min-height:68px'>\
             <div id=a style='height:32px;width:10px'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[1], 18.0);
}

#[test]
fn a_stable_scrollbar_gutter_narrows_the_page() {
    let (dom, page) = lay_out(
        &format!("{BASE}<style>:root{{scrollbar-gutter:stable}}</style><div id=a>x</div>"),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2], 785.0);
}

#[test]
fn an_image_that_did_not_load_shows_its_alt_text() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<p><img id=a alt='hello' width=200 height=100 src=x></p>\
             <img id=b alt='hello' width=200 height=100 src=x style='display:block'>\
             <div style='line-height:0'><img id=c alt='hello' src=x></div>\
             <img id=d alt='hello there' src=x style='display:block;width:30px;height:12px'>"
        ),
        false,
    );
    // The text comes after a 16px wide icon, and the box is as tall as
    // the icon at least.
    let a = rect(&dom, &page, "#a");
    assert!(
        a[2] > 16.0 && a[2] < 116.0 && a[3] >= 16.0 && a[3] <= 20.0,
        "{a:?}"
    );
    assert_eq!(rect(&dom, &page, "#b")[2..], [200.0, 100.0]);
    assert_eq!(rect(&dom, &page, "#c")[2..], [a[2], 16.0]);
    // A block one with a set size keeps it.
    assert_eq!(rect(&dom, &page, "#d")[2..], [30.0, 12.0]);
}

#[test]
fn room_left_in_a_table_goes_to_columns_without_a_width() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<table style='width:100%' cellspacing=0 cellpadding=0><tr>\
             <td id=a style='width:18px'>x</td><td id=b>y</td></tr></table>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2], 18.0);
    assert_eq!(rect(&dom, &page, "#b")[2], 782.0);
}

#[test]
fn center_centers_the_table_inside() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<center><table id=t style='width:200px'><tr><td>x</td></tr></table></center>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#t")[0], 300.0);
    // The same with margins written out, and a table that shrinks to fit.
    let (dom, page) = lay_out(
        &format!("{BASE}<table id=t style='margin:0 auto'><tr><td>x</td></tr></table>"),
        false,
    );
    let t = rect(&dom, &page, "#t");
    assert!(t[0] > 300.0 && (t[0] * 2.0 + t[2] - 800.0).abs() < 1.0);
}

#[test]
fn a_picture_as_tall_as_a_fixed_height_parent_takes_its_width_from_the_ratio() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:flex'><h1 id=g style='display:grid;height:26px;margin:0'>\
             <svg id=a viewBox='0 0 104 27' style='width:auto;height:100%'></svg></h1></div>"
        ),
        false,
    );
    let a = rect(&dom, &page, "#a");
    assert!((a[2] - 100.15).abs() < 0.1 && a[3] == 26.0, "{a:?}");
    assert!((rect(&dom, &page, "#g")[2] - 100.15).abs() < 0.1);
}

#[test]
fn line_heights_are_in_64ths_and_the_leading_above_is_rounded_down() {
    let (dom, page) = lay_out(
        "<style>body{margin:0}</style><div id=d style='font-size:14px;line-height:1.6'>x\
         <span id=s style='display:inline-block;width:1px;height:0'></span></div>",
        false,
    );
    assert_eq!(rect(&dom, &page, "#d")[3], 22.390625);
    // The baseline sits the ascent (0.8 of 14px in the test font) and half
    // of the 8.39px leading, rounded down to 4, below the top.
    let y = rect(&dom, &page, "#s")[1];
    assert!((y - 15.2).abs() < 1e-4, "{y}");
}

#[test]
fn a_text_field_shows_its_placeholder_on_one_line_of_its_width() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<p><input id=a placeholder='Find a page' style='border:1px solid;padding:2px'>\
             <input id=b></p>\
             <input id=c value=x style='display:block;width:50%;box-sizing:border-box;padding:0 5px'>"
        ),
        false,
    );
    // As wide as an empty field, and one line tall.
    assert_eq!(rect(&dom, &page, "#a")[2..], [156.0, 16.0]);
    assert_eq!(rect(&dom, &page, "#b")[2..], [150.0, 20.0]);
    assert_eq!(rect(&dom, &page, "#c")[2..], [400.0, 10.0]);
}
