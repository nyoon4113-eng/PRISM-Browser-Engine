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
    // An `<img data-w data-h>` stands for a loaded picture of that size.
    let mut images = prism_layout::Images::new();
    for img in select(&dom, "img[data-w]") {
        let size = |a: &str| dom.attr(img, a).and_then(|v| v.parse().ok()).unwrap_or(0.0);
        images.insert(img, [size("data-w"), size("data-h")]);
    }
    let mut layout = Layout::new(beams);
    layout.set_images(images);
    let (page, _) = layout.layout(&dom, &styler, [800.0, 600.0]);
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
fn spaces_join_across_boxes() {
    // Every run of spaces and newlines is one space, even when it goes on
    // in the next box; none is left at the line's start.
    let (dom, page) = lay_out(
        &format!("{BASE}<div> \r\n\t<i id=a>ab \n </i> \x0c<i id=b> cd</i>\n<i id=c>e</i></div>"),
        false,
    );
    let at = |sel| rect(&dom, &page, sel);
    assert_eq!([at("#a")[0], at("#b")[0], at("#c")[0]], [0.0, 30.0, 60.0]);
}

#[test]
fn long_words_break_anywhere() {
    // 12 letters of 10px in 50px: five, five and two letters a line. This
    // used to panic when the word was the last thing on its line.
    for wrap in ["overflow-wrap:anywhere", "word-break:break-all"] {
        let (dom, page) = lay_out(
            &format!("{BASE}<div id=a style='width:50px;{wrap}'>aaaaaaaaaaaa</div>"),
            false,
        );
        assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 50.0, 30.0], "{wrap}");
    }
    // A word broken before another one keeps both.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='width:50px;overflow-wrap:anywhere'>aaaaaaa<span id=b>bb</span></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], 20.0);
    assert!(page.rect(select(&dom, "#b")[0]).is_some());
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
fn grid_named_areas() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style=\"display:grid;grid-template:'h h' 10px 'm s' 20px / 100px 200px\"><div id=s style='grid-area:s'></div><div id=h style='grid-area:h'></div><div id=m style='grid-row:m;grid-column:m-start'></div><div id=p style='grid-area:2/1;height:50%'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#s"), [100.0, 10.0, 200.0, 20.0]);
    assert_eq!(rect(&dom, &page, "#h"), [0.0, 0.0, 300.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#m"), [0.0, 10.0, 100.0, 20.0]);
    // A percentage height is of the grid area: half of the 20px row.
    assert_eq!(rect(&dom, &page, "#p")[3], 10.0);
}

#[test]
fn align_content_and_inline_images() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='height:100px;align-content:center'><div id=a style='height:20px'></div></div><div style='height:50px;align-content:end'>x<span id=b>y</span></div><div style='width:300px'>y<img id=c style='width:20px;height:10px'>y</div><div style='border:1px solid'><div id=e style='height:30px'><div id=d style='margin-top:10px'></div></div></div>"
        ),
        false,
    );
    // The 20px block sits in the middle of the 100px container.
    assert_eq!(rect(&dom, &page, "#a")[1], 40.0);
    // The line of text sits at the bottom of its 50px block.
    let b = rect(&dom, &page, "#b");
    assert_eq!(b[1] + b[3], 150.0);
    // An image shares the line with the text around it.
    let c = rect(&dom, &page, "#c");
    assert!(c[0] > 0.0 && c[1] < 170.0, "{c:?}");
    // An empty box whose margin joins its parent's sits at the parent's top.
    assert_eq!(rect(&dom, &page, "#d")[1], rect(&dom, &page, "#e")[1]);
}

#[test]
fn absolute_insets_that_cross() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='position:relative;width:20px;height:20px'><div id=a style='position:absolute;inset:12px;margin:auto;width:18px;height:18px'></div><div id=b style='position:absolute;inset:10px;width:10px;height:10px;place-self:unsafe center'></div></div><div style='position:relative;width:20px;height:20px;direction:rtl'><div id=c style='position:absolute;inset:12px;margin:auto;width:18px;height:18px'></div></div>"
        ),
        false,
    );
    // The insets leave no room, so the end inset gives way: the box starts
    // at the left inset and its auto margins centre it down.
    assert_eq!(rect(&dom, &page, "#a")[..2], [12.0, 3.0]);
    // Unsafe centring may move a box past its start inset.
    assert_eq!(rect(&dom, &page, "#b")[..2], [5.0, 5.0]);
    // Right to left, the box ends at the right inset instead.
    assert_eq!(rect(&dom, &page, "#c")[0], -10.0);
}

#[test]
fn table_columns_and_rows() {
    let t = "<table style='border-spacing:0'>";
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>td{{padding:0}}</style>{t}<tr><td id=a style='width:50px'><div style='width:10px'></div></td></tr></table><div style='width:1px'>{t}<tr><td id=b style='width:50px'><div style='width:10px'></div></td></tr></table></div>{t}<col style='width:70px'><tr><td id=c>x</td><td id=d><div style='width:30px'></div></td></tr></table><table style='border-spacing:0;table-layout:fixed;width:200px'><tr><td id=e style='width:50px'><div style='width:120px'></div></td><td id=f></td></tr></table>{t}<tr><td id=g rowspan=2><div style='height:40px'></div></td><td><div style='height:10px'></div></td></tr><tr id=h><td><div style='height:30px'></div></td></tr></table>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2], 50.0);
    // A cell's width sets how wide it wants to be, not how narrow it can be.
    assert_eq!(rect(&dom, &page, "#b")[2], 10.0);
    // A <col> sets its column's width.
    assert_eq!(rect(&dom, &page, "#c")[2], 70.0);
    assert_eq!(rect(&dom, &page, "#d")[2], 30.0);
    // In fixed layout the first row's widths win and the rest is shared.
    assert_eq!(rect(&dom, &page, "#e")[2], 50.0);
    assert_eq!(rect(&dom, &page, "#f")[2], 150.0);
    // Rows the spanning cell covers keep what they had: it already fits.
    assert_eq!(rect(&dom, &page, "#h")[3], 30.0);
}

#[test]
fn grid_right_to_left_auto_fit_and_baselines() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;grid-template-columns:100px 200px;width:300px;direction:rtl'><div id=a></div><div id=b></div></div><div style='display:grid;grid-template-columns:repeat(auto-fit,100px);width:400px;justify-content:center'><div id=c></div></div><div style='display:grid;grid-template-columns:50px 50px;align-items:baseline'><div id=d style='height:20px'></div><div id=e style='height:40px'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[0], 200.0);
    assert_eq!(rect(&dom, &page, "#b")[0], 0.0);
    // Three empty auto-fit tracks collapse, so the one left is centred.
    assert_eq!(rect(&dom, &page, "#c")[0], 150.0);
    // Without text, a box's baseline is its bottom edge.
    let (d, e) = (rect(&dom, &page, "#d"), rect(&dom, &page, "#e"));
    assert_eq!(d[1] + d[3], e[1] + e[3]);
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
fn text_goes_below_a_float_that_leaves_no_room() {
    // NIST's flag: an image 16px wide that did not load shows a 16px icon
    // floated left and then its alt text, which has no room beside the
    // icon and so starts below it, as in Chrome; so does a word too wide
    // for the room there is (b).
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='width:16px'><div style='float:left;width:16px;height:16px'></div>xx yy</div>\
             <div id=b style='width:40px'><div style='float:left;width:16px;height:16px'></div>xxxxxxxxxx</div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], 36.0);
    assert_eq!(rect(&dom, &page, "#b")[3], 26.0);
}

#[test]
fn a_box_holding_text_takes_no_aspect_ratio() {
    // Android's hero: a 3:1 box holds an absolute picture, spaces, and a
    // block. The spaces go in a box of their own, which must not be 3:1
    // too and push the block down.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='width:300px;aspect-ratio:3/1;position:relative'> \
             <div style='position:absolute;inset:0'></div> <div id=b style='height:100%'></div> </div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], 100.0);
    assert_eq!(rect(&dom, &page, "#b"), [0.0, 0.0, 300.0, 100.0]);
}

#[test]
fn calc_takes_min_max_and_clamp_of_mixed_units() {
    // Triplink's `calc(var(--gutter) - var(--frame-inset))`, the gutter
    // being `clamp(24px, 4vw, 96px)`: 4vw of 800px is 32px, less 8px.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='width:400px'>\
             <div style='padding-left:calc(clamp(24px, 4vw, 96px) - 8px)'><p id=a></p></div>\
             <div id=b style='width:calc(min(100px, 50%) + 10px)'></div>\
             <div id=c style='width:calc(100% - 2 * max(10px, 5%))'></div>\
             <div id=m style='height:50px'></div>\
             <div id=d style='margin-top:calc(clamp(10px, 5%, 30px) * -1)'>x</div>\
             <div id=e style='box-sizing:border-box;width:200px;aspect-ratio:2;padding:5%;border:1px solid'></div></div>"
        ),
        false,
    );
    // -1 times clamp(10px, 20px, 30px): #d starts 20px above #m's end.
    let m = rect(&dom, &page, "#m");
    assert_eq!(rect(&dom, &page, "#d")[1], m[1] + m[3] - 20.0);
    // A border-box ratio counts the padding, 5% of the 400px block.
    assert_eq!(rect(&dom, &page, "#e")[3], 100.0);
    assert_eq!(rect(&dom, &page, "#a")[0], 24.0);
    assert_eq!(rect(&dom, &page, "#b")[2], 110.0);
    assert_eq!(rect(&dom, &page, "#c")[2], 360.0);
}

#[test]
fn lines_go_into_columns() {
    // Wikipedia's language list: inline blocks in a list with
    // `column-width`. Four one-item lines make two columns of two.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>li {{ display: inline-block; width: 90px }}</style>\
             <ul id=u style='column-count:2;column-gap:0;width:200px;margin:0;padding:0'>\
             <li id=a>a</li><li>b</li><li id=c>c</li><li id=d>d</li></ul>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#u")[3], 20.0);
    assert_eq!(rect(&dom, &page, "#a")[..2], [0.0, 0.0]);
    assert_eq!(rect(&dom, &page, "#c")[..2], [100.0, 0.0]);
    assert_eq!(rect(&dom, &page, "#d")[..2], [100.0, 10.0]);
}

#[test]
fn an_unloaded_image_with_empty_alt_and_no_known_height_is_20px() {
    // Bitly's card pictures: `alt=""`, `width: 100%; height: 100%` in a
    // box of unknown height. Chrome makes them 20px tall, not 150px.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='width:300px'><img id=a src=x.png alt='' \
             style='display:block;width:100%;height:100%'></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 300.0, 20.0]);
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
fn empty_boxes_and_reversed_flex_margins() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='border-top:1px solid'><div id=a style='height:0px;margin:10px 0 -5px'></div><div id=b style='height:5px'></div></div><div style='border-top:1px solid'><div id=c style='margin:10px 0 -5px'></div></div><div style='display:flex;flex-direction:column-reverse'><div id=d style='height:90px;margin:10px 0 12px'></div></div><div style='display:flex;flex-direction:column;width:50px'><div id=e style='height:34px;flex:1 1 0'></div></div>"
        ),
        false,
    );
    // Both margins of an empty box join, and the next box sits below them.
    let (a, b) = (rect(&dom, &page, "#a"), rect(&dom, &page, "#b"));
    assert_eq!(a[1], 11.0);
    assert_eq!(b[1], 6.0);
    // An empty box sits below its top margin, not its bottom one.
    assert_eq!(rect(&dom, &page, "#c")[1], 22.0);
    // Its margins carry on below its parent, so the flex box starts at 17.
    // Reversed, the bottom margin is the one that leads.
    assert_eq!(rect(&dom, &page, "#d")[1], 27.0);
    // A column with no height sizes an item from its flex basis.
    assert_eq!(rect(&dom, &page, "#e")[3], 0.0);
}

#[test]
fn grid_auto_margins_merged_columns_and_keyword_limits() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;grid-template-columns:100px'><div id=a style='height:10px;margin:0 auto'><div style='width:30px'></div></div></div><table id=b style='border-spacing:9px'><tr><td colspan=2 style='padding:0'></td></tr></table><img id=c data-w=100 data-h=100 style='width:0px;min-width:min-content'><div style='float:left'><div id=d style='width:0px;min-width:max-content'>xx</div></div>"
        ),
        false,
    );
    // Auto margins keep a grid item at its own width and centre it.
    let a = rect(&dom, &page, "#a");
    assert_eq!((a[0], a[2]), (35.0, 30.0));
    // Columns that no cell starts in merge, so one column holds the cell.
    assert_eq!(rect(&dom, &page, "#b")[2], 18.0);
    assert_eq!(rect(&dom, &page, "#c")[2], 100.0);
    // A float sizes to fit a child whose `min-width` is a content size.
    assert_eq!(rect(&dom, &page, "#d")[2], 20.0);
}

#[test]
fn flex_right_to_left_and_wrap_reverse() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:flex;direction:rtl;width:16px'><div id=a style='width:8px;height:6px'></div></div><div style='display:flex;flex-wrap:wrap-reverse;height:10px;width:16px'><div id=b style='width:8px;height:6px;align-self:start'></div><div id=c style='width:8px;height:6px'></div></div><div style='display:flex;flex-wrap:wrap-reverse;position:relative;height:10px;width:16px'><div id=d style='position:absolute;width:8px;height:6px;align-self:start'></div></div>"
        ),
        false,
    );
    // A right-to-left row starts at the right.
    assert_eq!(rect(&dom, &page, "#a")[0], 8.0);
    // `wrap-reverse` turns `flex-start` (the default) over, but not `start`.
    assert_eq!(rect(&dom, &page, "#b")[1], 6.0);
    assert_eq!(rect(&dom, &page, "#c")[1], 10.0);
    assert_eq!(rect(&dom, &page, "#d")[1], 16.0);
}

#[test]
fn images_take_the_sizes_they_are_given() {
    let mut dom = Dom::from_html(&format!(
        "{BASE}<img id=a><img id=b width=32><div style='display:flex;align-items:flex-start'><img id=c style='height:30px'></div>"
    ));
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    let mut layout = Layout::new(false);
    let images = ["#a", "#b", "#c"].map(|s| (select(&dom, s)[0], [16.0, 8.0]));
    layout.set_images(images.into_iter().collect());
    let (page, _) = layout.layout(&dom, &styler, [800.0, 600.0]);
    let size = |sel: &str| {
        let r = rect(&dom, &page, sel);
        [r[2], r[3]]
    };
    assert_eq!(size("#a"), [16.0, 8.0]);
    // One of `width` and `height` keeps the picture's ratio.
    assert_eq!(size("#b"), [32.0, 16.0]);
    assert_eq!(size("#c"), [60.0, 30.0]);
}

#[test]
fn collapsed_borders_split_and_cells_grow_past_their_height() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<table id=t style='border-collapse:collapse;border:1px solid'>\
             <tr><td id=a style='padding:1px;border:3px solid'></td>\
             <td id=b style='padding:0;height:6px'><div style='height:50px'></div></td></tr></table>"
        ),
        false,
    );
    // Every edge is 3px wide (the widest border on it): the table keeps
    // half of its outer edges and each cell half of the edges around it.
    // So cell a starts 1.5px in and is 1.5 + 1 + 1 + 1.5 = 5px wide.
    assert_eq!(rect(&dom, &page, "#a")[..3], [1.5, 1.5, 5.0]);
    // A cell's height is the least it takes: cell b asks for 6px but its
    // content is 50px tall, plus half of its 1px top and bottom edges.
    assert_eq!(rect(&dom, &page, "#b")[3], 51.0);
    // The table keeps half of its widest outer edges: 1.5 + 5 + 2 + 0.5.
    assert_eq!(rect(&dom, &page, "#t"), [0.0, 0.0, 9.0, 54.0]);
}

#[test]
fn wrap_reverse_keeps_each_margin_on_its_own_side() {
    // The line is 32px tall and starts at the bottom, but the item's top
    // margin still sits above it (Chrome: y 10, x 20).
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:flex;flex-wrap:wrap-reverse'>\
             <div id=a style='width:5px;height:2px;margin:10px 0 20px 20px'></div></div>\
             <div style='display:flex;flex-direction:column;flex-wrap:wrap-reverse'>\
             <div id=b style='width:98px;height:9px;margin:0 4px 0 0'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[..2], [20.0, 10.0]);
    // A column's lines start at the right; its right margin stays right.
    assert_eq!(rect(&dom, &page, "#b")[..2], [698.0, 32.0]);
}

#[test]
fn aspect_ratio_carries_a_set_size_across() {
    // Each case is a page Chrome laid out (the random layout checker).
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='position:relative;width:600px;height:200px'>\
             <div id=abs style='height:9px;min-height:86px;aspect-ratio:1/1;\
             position:absolute;left:37px;right:22px'></div></div>\
             <div style='display:grid;grid-template-columns:5px 10%;grid-template-rows:141px'>\
             <div id=grid style='width:171px;aspect-ratio:4/1'></div></div>\
             <div style='display:flex'><div id=row style='height:6px;aspect-ratio:4/3'></div></div>\
             <div style='display:flex;flex-direction:column'>\
             <div id=col style='width:49px;height:88px;box-sizing:border-box;\
             aspect-ratio:4/1;flex:0 0 0'></div></div>"
        ),
        false,
    );
    // An absolute box keeps the width its height gives, not its insets'.
    assert_eq!(rect(&dom, &page, "#abs")[2], 86.0);
    // A grid item with a ratio is not stretched to its row by `normal`.
    assert_eq!(rect(&dom, &page, "#grid")[3], 42.75);
    // A flex item's content width comes from its height and ratio.
    assert_eq!(rect(&dom, &page, "#row")[2], 8.0);
    // A column item's least height is the one its width gives.
    assert_eq!(rect(&dom, &page, "#col")[3], 12.25);
}

#[test]
fn cells_center_their_content_not_their_set_height() {
    // Chrome: the cell is 75px tall and its empty content sits in the middle.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<table style='width:57px;border:6px solid'><tr>\
             <td style='padding:5px;height:65px'><div id=a style='width:5px'></div></td>\
             </tr></table>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[1], 45.5);
}

#[test]
fn auto_margins_are_zero_when_a_block_overflows() {
    // Chrome: a 113px box with `margin-left: auto` in a 70px parent
    // starts at the parent's left edge.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='width:70px'>\
             <div id=a style='width:113px;margin:0 2px 0 auto'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[0], 0.0);
}

#[test]
fn a_wide_table_widens_an_empty_auto_column_before_a_fixed_one() {
    // Chrome: the 72px column keeps its width and the other one takes
    // the rest of the 328px table.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<table style='width:328px;border:3px solid'><tr>\
             <td id=a style='padding:0'><div style='height:19px'></div></td>\
             <td id=b style='padding:5px;width:72px'></td></tr></table>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2], 234.0);
    assert_eq!(rect(&dom, &page, "#b")[2], 82.0);
}

#[test]
fn a_spanning_item_grows_rows_up_to_their_limits_first() {
    // Chrome: the empty first row is already as tall as its item wants
    // (0px), so the second row takes all 17px the spanning item needs.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=g style='display:grid;grid-template-columns:12px 113px;gap:12px'>\
             <div style='height:29px;grid-row:1 / 3'></div><div id=a></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#g")[3], 29.0);
    assert_eq!(rect(&dom, &page, "#a")[3], 0.0);
}

#[test]
fn flex_lines_and_stretch_follow_chrome() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:flex;flex-direction:column;flex-wrap:wrap-reverse;\
             align-content:end'><div id=a style='width:126px;height:87px'></div></div>\
             <div style='display:flex;flex-direction:column'>\
             <div id=b style='height:77px;aspect-ratio:1/1'></div></div>"
        ),
        false,
    );
    // `end` stays at the right when wrap-reverse turns the lines over.
    assert_eq!(rect(&dom, &page, "#a")[0], 800.0 - 126.0);
    // A stretched item fills the line; its margin does not take the room.
    assert_eq!(rect(&dom, &page, "#b")[2], 800.0);
}

#[test]
fn items_crossing_fr_rows_share_by_flex_factor() {
    // Chrome: the item spans rows of 3fr, 2fr and 3fr, so one fr is
    // 119 / 8 and the five rows are 193.375px together.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=g style='display:grid;grid-template-columns:minmax(29px,2fr);\
             grid-template-rows:3fr;grid-auto-rows:2fr 3fr;align-items:flex-start'>\
             <div style='width:3px;grid-row:2'></div>\
             <div style='width:96px;height:119px;grid-column:1;grid-row:span 3'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#g")[3], 193.375);
}

#[test]
fn stretch_limits_and_vendor_names_leave_room_for_margins() {
    // Each box sits in a 100px wide block with 5px margins, so `stretch`
    // gives a border box 90px wide.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='width:100px'>\
             <div id=min style='display:inline-block;margin:5px;width:0;min-width:stretch'></div>\
             <div id=max style='display:inline-block;margin:5px;width:500px;max-width:stretch'></div>\
             <div id=webkit style='display:inline-block;margin:5px;width:-webkit-fill-available'></div>\
             <div id=moz style='display:inline-block;margin:5px;width:-moz-available'></div></div>"
        ),
        false,
    );
    for id in ["#min", "#max", "#webkit", "#moz"] {
        assert_eq!(rect(&dom, &page, id)[2], 90.0, "{id}");
    }
}

#[test]
fn keyword_sizes_follow_chrome() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='width:100px'>\
             <div id=fit style='display:inline-block;margin:5px;width:0;min-width:fit-content'>\
             <span style='display:inline-block;width:50px'></span> \
             <span style='display:inline-block;width:50px'></span></div></div>\
             <div style='display:flex;max-height:50px'>\
             <div id=line style='width:10px;height:80px'></div>\
             <div id=item style='width:10px'></div>\
             <div id=stretch style='width:10px;height:stretch;margin:5px'></div></div>\
             <div style='width:50px'><div style='display:inline-block'>\
             <div id=img style='display:inline-block;width:100%'>\
             <img data-w=200 data-h=10 style='display:block;max-width:100%'></div>\
             <div style='width:30px;height:1px'></div></div></div>"
        ),
        false,
    );
    // `fit-content` as a limit (between 50 and 100 here) leaves room for
    // the box's own margins.
    assert_eq!(rect(&dom, &page, "#fit")[2], 90.0);
    // A single line keeps within the container's `max-height`, and items
    // stretch to it; a `stretch` height fills the line too.
    assert_eq!(rect(&dom, &page, "#item")[3], 50.0);
    assert_eq!(rect(&dom, &page, "#stretch")[3], 40.0);
    // An image with `max-width: 100%` asks for no least width, so its
    // shrink-to-fit parent fits the 50px it has.
    assert_eq!(rect(&dom, &page, "#img")[2], 50.0);
}

#[test]
fn replaced_boxes_take_stretch_and_keyword_sizes() {
    // Each picture is 20 by 10 and sits in a block 200px wide and 100px
    // high, with 5px margins.
    let picture = |id: &str, style: &str| {
        format!(
            "<div style='width:200px;height:100px'><img id={id} data-w=20 data-h=10 \
             style='display:block;margin:5px;{style}'></div>"
        )
    };
    let html = [
        picture("height", "height:stretch"),
        picture("min", "height:0;min-height:stretch"),
        picture("keyword", "width:max-content;height:100%"),
    ]
    .concat();
    let (dom, page) = lay_out(&format!("{BASE}{html}"), false);
    // `stretch` fills the height less the margins; the ratio sets the width.
    assert_eq!(rect(&dom, &page, "#height")[2..], [180.0, 90.0]);
    // A height raised by its limit carries over to the width too.
    assert_eq!(rect(&dom, &page, "#min")[2..], [180.0, 90.0]);
    // A content-keyword width comes from the height and the ratio.
    assert_eq!(rect(&dom, &page, "#keyword")[2..], [200.0, 100.0]);
}

#[test]
fn a_spanning_cell_shares_its_width_like_a_table() {
    // Two fixed 100px columns; the spanning cell needs 300px. Its width is
    // shared as a table's would be: both columns grow to their 100px, and
    // the rest is split by width, so they stay equal (146 each).
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>td{{padding:0}} td>div{{display:inline-block;height:1px}}</style>\
             <table style='border-spacing:8px'><tr>\
             <td id=a style='width:100px'><div style='width:50px'></div> \
             <div style='width:50px'></div></td>\
             <td id=b style='width:100px'><div style='width:100px'></div></td>\
             <td style='width:20px'></td></tr>\
             <tr><td colspan=2 style='width:260px'><div style='width:300px'></div></td></tr>\
             </table>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2], 146.0);
    assert_eq!(rect(&dom, &page, "#b")[2], 146.0);
}

#[test]
fn empty_columns_merge_unless_a_col_gives_them_a_width() {
    // `colspan=10` with nothing else in those columns makes one column,
    // and it stays free to grow, though the cell has a width. A `<col>`
    // with a width keeps its columns: ten of them, 30px each.
    let row = "<tr><td id=a></td><td></td></tr>";
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>td{{width:50px;height:5px;padding:0}} table{{border-spacing:20px}}</style>\
             <table id=t1 style='width:400px'><tr><td colspan=10 id=s></td><td></td></tr></table>\
             <table id=t2><col span=10 style='width:30px'>{row}</table>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#s")[2], 290.0);
    assert_eq!(rect(&dom, &page, "#t2")[2], 560.0);
}

#[test]
fn fixed_tables_give_percent_columns_their_padding() {
    // 136px to share: each percentage column wants its share plus 12px of
    // padding (46, 32.4, 25.6), and the 32px left over goes by those
    // widths. A 0px column grows only when nothing else can.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>table{{table-layout:fixed;border-spacing:8px}} td{{height:5px}}</style>\
             <table style='width:168px'><tr><td id=a style='width:25%;padding:6px'></td>\
             <td id=b style='width:15%;padding:6px'></td>\
             <td id=c style='width:10%;padding:6px'></td></tr></table>\
             <table style='width:124px'><tr><td id=z style='width:0;padding:0'></td>\
             <td id=p style='width:50%;padding:0'></td></tr></table>"
        ),
        false,
    );
    let w = |id: &str| rect(&dom, &page, id)[2].round();
    assert_eq!([w("#a"), w("#b"), w("#c")], [60.0, 42.0, 33.0]);
    assert_eq!([w("#z"), w("#p")], [0.0, 100.0]);
}

#[test]
fn flex_items_line_up_by_first_and_last_baselines() {
    // The inner row-reverse container's first baseline is its leftmost
    // item's (30px down) and its last baseline its rightmost item's (10px
    // down). `last baseline` lines the 20px item up with the 10px one.
    let inner = "<div class=i id=IN><div style='font-size:10px'><span></span></div>\
                 <div style='font-size:30px'><span></span></div></div>";
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.t{{display:flex;line-height:0;font-size:20px}}\
             .i{{display:flex;flex-direction:row-reverse}}\
             span{{display:inline-block;width:1em;height:1em}}</style>\
             <div class=t style='align-items:baseline'><div id=a><span></span></div>{}</div>\
             <div class=t style='align-items:last baseline'><div id=b><span></span></div>{}</div>",
            inner.replace("IN", "i1"),
            inner.replace("IN", "i2")
        ),
        false,
    );
    let y = |id: &str| rect(&dom, &page, id)[1];
    assert_eq!([y("#a") - y("#i1"), y("#i2") - y("#b")], [10.0, 10.0]);
}

#[test]
fn auto_margins_beside_a_float_use_the_room_the_float_leaves() {
    // A 40px box that makes its own layout context sits beside a 20px right
    // float in a 90px-wide line, leaving 70px. Auto margins share what is left
    // of that 70px, not of the whole line (CSS 2 section 10.3.3).
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.c{{width:90px;padding:5px}}\
             .f{{float:right;width:20px;height:40px}}\
             .b{{display:flow-root;width:40px;height:10px}}</style>\
             <div class=c><div class=f></div>\
             <div class=b id=a style='margin:0 auto'></div>\
             <div class=b id=b style='margin-left:auto'></div>\
             <div class=b id=c style='margin-right:auto'></div></div>"
        ),
        false,
    );
    let x = |id: &str| rect(&dom, &page, id)[0];
    assert_eq!([x("#a"), x("#b"), x("#c")], [20.0, 35.0, 5.0]);
}

#[test]
fn grid_items_shrink_to_their_minimum_contribution() {
    // A track whose least size is `auto` takes the item's minimum
    // contribution: its content size held to what a fixed track allows,
    // `min-width` when set, or 0 for a box that scrolls along that axis.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.g{{display:grid;width:300px;font-size:20px}}\
             span{{display:inline-block;width:100px;height:30px}}</style>\
             <div class=g style='grid-template-columns:minmax(auto,40px)'>\
             <div id=a><span></span></div></div>\
             <div class=g style='grid-template-columns:repeat(2,minmax(auto,0px))'>\
             <div id=b style='min-width:10px'><span></span></div>\
             <div id=c style='overflow-x:hidden'><span></span></div></div>\
             <div class=g style='grid-template-rows:minmax(auto,10px)' id=d>\
             <div><span></span></div></div>"
        ),
        false,
    );
    let w = |id: &str| rect(&dom, &page, id)[2];
    assert_eq!([w("#a"), w("#b"), w("#c")], [40.0, 10.0, 0.0]);
    assert_eq!(rect(&dom, &page, "#d")[3], 10.0);
}

#[test]
fn grid_auto_placement_counts_row_items_and_named_spans() {
    // Items on a fixed row widen the grid before the others are placed, so
    // #d fits beside #a in the first row. `span line` alone is one track;
    // `span 2 line` from line 1 runs to the second line called `line`.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.g{{display:grid;grid-auto-rows:50px;grid-auto-columns:100px}}</style>\
             <div class=g><div id=a style='grid-row:1/span 2'></div>\
             <div style='grid-row:2/span 2'></div><div style='grid-row:1/span 3'></div>\
             <div id=d></div></div>\
             <div class=g style='grid-template-columns:50px [line] 100px 20px [line]'>\
             <div id=e style='grid-column:span line'></div>\
             <div id=f style='grid-row:2;grid-column:1/span 2 line'></div></div>"
        ),
        false,
    );
    let r = |id: &str| rect(&dom, &page, id);
    assert_eq!([r("#d")[0], r("#d")[1] - r("#a")[1]], [100.0, 0.0]);
    assert_eq!([r("#e")[2], r("#f")[2]], [50.0, 170.0]);
}

#[test]
fn spanning_items_grow_min_content_tracks_before_max_content_ones() {
    // The item's least width (80) is shared by both tracks first; only the
    // track that may reach max-content grows on to fit its full 110.
    let item = "<div style='grid-column:span 2'><span></span><span class=w></span></div>\
                <div id=IN style='grid-column:2'></div>";
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.g{{display:grid;grid-auto-rows:10px}}\
             span{{display:inline-block;width:30px;height:5px}}.w{{width:80px}}</style>\
             <div style='width:10px'><div class=g style='grid-template-columns:\
             minmax(min-content,50px) minmax(max-content,140px)'>{}</div></div>\
             <div style='width:105px'><div class=g style='grid-template-columns:\
             minmax(50px,min-content) minmax(40px,max-content)'>{}</div></div>",
            item.replace("IN", "a"),
            item.replace("IN", "b")
        ),
        false,
    );
    let w = |id: &str| rect(&dom, &page, id)[2];
    assert_eq!([w("#a"), w("#b")], [70.0, 55.0]);
}

#[test]
fn grid_tracks_align_safely_and_within_a_clamped_height() {
    // Tracks wider than the grid: `center` lets them spill out at both
    // sides, `safe center` keeps them at the start. A `max-height` that
    // cuts the rows short leaves negative room to align them in too.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.g{{display:grid;width:60px;grid-template-columns:50px 50px;\
             grid-auto-rows:20px}}</style>\
             <div class=g style='justify-content:center'><div id=a></div></div>\
             <div class=g style='justify-content:safe center'><div id=b></div></div>\
             <div class=g style='align-content:end;grid-template-rows:50px 50px;max-height:40px'>\
             <div id=c></div></div>"
        ),
        false,
    );
    let r = |id: &str| rect(&dom, &page, id);
    assert_eq!([r("#a")[0], r("#b")[0]], [-20.0, 0.0]);
    let grid_top = r("#b")[1] + 20.0;
    assert_eq!(r("#c")[1] - grid_top, -60.0);
}

#[test]
fn grid_items_line_up_by_their_last_baselines() {
    // #a has 20px below its last line and #b none, so #b moves up from the
    // end of the row by 20px and the two last baselines meet.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.g{{display:grid;grid-auto-flow:column;align-items:last baseline;\
             font-size:0;line-height:0}}span{{display:inline-block;width:10px}}</style>\
             <div class=g id=g><div id=a style='padding-bottom:20px'>\
             <span style='height:10px'></span></div>\
             <div id=b><span style='height:30px'></span></div></div>"
        ),
        false,
    );
    let y = |id: &str| rect(&dom, &page, id)[1] - rect(&dom, &page, "#g")[1];
    assert_eq!(
        [y("#a"), y("#b"), rect(&dom, &page, "#g")[3]],
        [20.0, 0.0, 50.0]
    );
}

#[test]
fn grid_self_start_follows_the_item_and_safe_keeps_to_the_start() {
    // #a runs right to left, so its self-start is the right edge of its
    // 100px column. #b is 150px wide in a 100px column: plain center
    // spills 25px past both edges, safe center keeps it at the start.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.g{{display:grid;grid-template-columns:100px 100px;width:200px}}\
             .g div{{height:10px}}</style>\
             <div class=g id=g><div id=a style='direction:rtl;width:20px;justify-self:self-start'></div>\
             <div style='width:20px'></div>\
             <div id=b style='width:150px;justify-self:center'></div><div></div>\
             <div id=c style='width:150px;justify-self:safe center'></div></div>"
        ),
        false,
    );
    let x = |id: &str| rect(&dom, &page, id)[0] - rect(&dom, &page, "#g")[0];
    assert_eq!([x("#a"), x("#b"), x("#c")], [80.0, -25.0, 0.0]);
}

#[test]
fn transforms_hold_fixed_boxes_and_grid_children_start_at_the_content_corner() {
    // #f is fixed inside a transformed box, so its 100% is that box's
    // 150px, not the window. #s is held by #o, outside the grid, so it
    // starts where the grid's content does: 5px border plus 15px padding.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=t style='width:150px;height:150px;transform:translate(10px,20px)'>\
             <div id=f style='position:fixed;width:100%;height:10px'></div></div>\
             <div id=o style='position:relative'><div id=g style='display:grid;\
             border:5px solid;padding:10px 15px'><div id=s style='position:absolute;\
             width:10px;height:10px'></div></div></div>"
        ),
        false,
    );
    let r = |id: &str| rect(&dom, &page, id);
    assert_eq!(
        [r("#f")[2], r("#s")[0] - r("#o")[0], r("#s")[1] - r("#o")[1]],
        [150.0, 20.0, 15.0]
    );
}

#[test]
fn flexible_rows_count_small_factors_as_one_and_obey_max_height() {
    // #g has no height, so 1fr is the largest base / factor with factors
    // under 1 counting as 1: 10, giving rows of 10 and 20. #h would be 10
    // and 40 tall but its max-height is 37, so the rows share 37 instead.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.g{{display:grid;grid-template-rows:minmax(10px,.5fr) minmax(10px,2fr)}}\
             .h{{display:grid;grid-template-rows:minmax(10px,1fr) minmax(10px,4fr);max-height:37px}}\
             </style><div class=g><div id=a></div><div id=b></div></div>\
             <div class=h><div id=c></div><div id=d></div></div>"
        ),
        false,
    );
    let h = |id: &str| rect(&dom, &page, id)[3];
    assert_eq!(
        [h("#a"), h("#b"), h("#c"), h("#d")],
        [10.0, 20.0, 10.0, 27.0]
    );
}

#[test]
fn auto_fill_rows_use_percentage_max_heights_and_percentage_padding() {
    // #g may be 80% of 250px tall, so four 50px rows fit and the item in
    // the last one starts 150px down. #h may be 200px tall counting its
    // padding, 10% of 300px on each side, so 140px holds two rows.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>.g{{display:grid;grid-template-rows:repeat(auto-fill,50px)}}\
             .i{{grid-row:-2;height:10px}}</style>\
             <div style='height:250px'><div class=g id=g style='max-height:80%'>\
             <div class=i id=a></div></div></div>\
             <div style='width:300px'><div class=g id=h style='max-height:200px;\
             box-sizing:border-box;padding:10%'><div class=i id=b></div></div></div>"
        ),
        false,
    );
    let y = |id: &str, g: &str| rect(&dom, &page, id)[1] - rect(&dom, &page, g)[1];
    assert_eq!([y("#a", "#g"), y("#b", "#h")], [150.0, 80.0]);
}

/// The fixed font, except that every `X` comes from a second, taller font
/// (ascent and descent both the font size), like a fallback font.
struct TallX;

impl prism_layout::Shaper for TallX {
    fn shape(&self, text: &str, runs: &[prism_layout::Run], rtl: bool) -> prism_layout::Shaped {
        let mut out = prism_layout::Fixed.shape(text, runs, rtl);
        out.fonts.push(1);
        for g in &mut out.glyphs {
            if g.id == 'X' as u32 {
                g.font = 1;
            }
        }
        out
    }

    fn metrics(&self, font: &prism_layout::Font) -> prism_layout::Metrics {
        prism_layout::Fixed.metrics(font)
    }

    fn face_metrics(&self, face: u32, size: f32) -> Option<prism_layout::Metrics> {
        (face == 1).then_some(prism_layout::Metrics {
            ascent: size,
            descent: size,
            line_gap: 0.0,
            x_height: size / 2.0,
            cap_height: size,
            zero_width: size,
        })
    }
}

#[test]
fn normal_lines_grow_to_fit_fallback_fonts() {
    let html = "<style>body{margin:0;font-size:10px}.set{line-height:10px}</style>\
                <div id=a>aX</div><div id=b>ab</div><div id=c class=set>aX</div>\
                <div id=d class=set>a<span style='line-height:normal'>X</span></div>";
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.set_viewport(800.0, 600.0);
    styler.style_page(&mut dom);
    let mut layout = Layout::new(false);
    layout.set_shaper(std::sync::Arc::new(TallX));
    let (page, _) = layout.layout(&dom, &styler, [800.0, 600.0]);
    let h = |sel| rect(&dom, &page, sel)[3];
    // The X's font reaches 10px above and below the baseline: 20px.
    assert_eq!(h("#a"), 20.0);
    // Letters from the box's own font leave the line as it was.
    assert_eq!(h("#b"), 10.0);
    // A set line height keeps the line to it.
    assert_eq!(h("#c"), 10.0);
    // A span with `normal` grows the line around its own baseline:
    // 8px above the baseline and 2px below from the strut, 10 and 10
    // from the X.
    assert_eq!(h("#d"), 20.0);
}

#[test]
fn check_boxes_and_radio_buttons_are_small_squares() {
    let (dom, page) = lay_out(
        &format!("{BASE}<input type=checkbox id=c><input type=Radio id=r><input id=t>"),
        false,
    );
    let [_, _, cw, ch] = rect(&dom, &page, "#c");
    assert_eq!([cw, ch], [13.0, 13.0]);
    let [_, _, rw, rh] = rect(&dom, &page, "#r");
    assert_eq!([rw, rh], [13.0, 13.0]);
    // A text field is one line of its 13.333px font (as tall as the font
    // here) inside 1px padding and a 2px border, as in Chrome.
    assert_eq!(rect(&dom, &page, "#t")[3], 13.333 + 6.0);
}

#[test]
fn fields_and_text_areas_are_sized_by_their_font_not_a_ratio() {
    // A wider field or text area is no taller; a text area is `rows`
    // lines of its font inside 2px padding and a 1px border; a field set
    // to a 22px line is 22px inside its padding and border.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<input id=a style='width:100%'><textarea id=b style='width:100%' rows=3></textarea>\
             <textarea id=c></textarea><input id=d style='line-height:22px;padding:0;border:0'>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], 13.333 + 6.0);
    assert!((rect(&dom, &page, "#b")[3] - (3.0 * 13.333 + 6.0)).abs() < 0.01);
    assert!((rect(&dom, &page, "#c")[3] - (2.0 * 13.333 + 6.0)).abs() < 0.01);
    assert_eq!(rect(&dom, &page, "#d")[3], 22.0);
}

#[test]
fn buttons_lay_out_their_own_content() {
    // A 13.333px line inside 1px padding and a 2px border, as wide as
    // its words plus 6px padding and the border on each side.
    let (dom, page) = lay_out(&format!("{BASE}<button>xx</button>"), false);
    let [_, _, w, h] = rect(&dom, &page, "button");
    assert!((h - (13.333 + 6.0)).abs() < 0.01, "{h}");
    assert!((w - (2.0 * 13.333 + 16.0)).abs() < 0.01, "{w}");
}

#[test]
fn odd_leading_goes_below_the_letters() {
    // 10px letters reach 8px above the baseline and 2px below; the one
    // spare pixel of an 11px line goes below, so the baseline is 8px down.
    let (dom, page) = lay_out(
        "<style>body{margin:0;font-size:10px;line-height:11px}\
         span{display:inline-block;width:5px;height:5px}</style><div><span></span></div>",
        false,
    );
    assert_eq!(rect(&dom, &page, "span")[1], 3.0);
    assert_eq!(rect(&dom, &page, "div")[3], 11.0);
}

#[test]
fn fields_and_check_boxes_sit_on_the_line_like_chrome() {
    // A check box's baseline is its border's bottom, so only its 3px
    // bottom margin hangs below: 3 + 13 above and 3 below the baseline.
    // A field's baseline is its text's: its 13.333px line sits inside 1px
    // padding and a 2px border, so the field reaches 3px plus the line's
    // descent below the baseline, and its line reaches higher than the
    // div's own.
    let (dom, page) = lay_out(
        &format!("{BASE}<div id=c><input type=checkbox></div><div id=f><input></div>"),
        false,
    );
    assert_eq!(rect(&dom, &page, "#c")[3], 19.0);
    assert!((rect(&dom, &page, "#f")[3] - (13.333 + 6.0)).abs() < 0.01);
}

#[test]
fn an_inline_with_a_block_inside_covers_the_block() {
    let (dom, page) = lay_out(
        &format!("{BASE}<a id=a><div id=d>xx</div></a><b id=b>xx<div>yy</div></b>"),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), rect(&dom, &page, "#d"));
    // Text before the block counts too: two 10px lines.
    assert_eq!(rect(&dom, &page, "#b")[3], 20.0);
}

#[test]
fn grid_left_and_right_are_physical_in_right_to_left_text() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;grid-template-columns:50px;width:200px;direction:rtl;justify-content:left'><div id=l></div></div>\
             <div style='display:grid;grid-template-columns:50px;width:200px;direction:rtl;justify-content:right'><div id=r></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#l")[0], 0.0);
    assert_eq!(rect(&dom, &page, "#r")[0], 150.0);
}

#[test]
fn a_percentage_row_minimum_in_a_grid_of_unknown_height_acts_as_auto() {
    // As `auto`, the item's 20px content is held to the row's 15px most;
    // read as `min-content` it would make the row 20px.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=g style='display:grid;grid-template-rows:minmax(100%,15px)'>\
             <div><div style='height:20px'></div></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#g")[3], 15.0);
}

#[test]
fn a_vertical_grid_puts_columns_down_the_page() {
    // In vertical-lr, columns run down and rows stack left to right.
    for beams in [false, true] {
        let (dom, page) = lay_out(
            &format!(
                "{BASE}<div id=g style='display:grid;writing-mode:vertical-lr;width:400px;height:300px;\
                 grid-template-columns:20px 20px;grid-template-rows:40px;justify-content:space-between'>\
                 <div id=a></div><div id=b></div></div>"
            ),
            beams,
        );
        assert_eq!(rect(&dom, &page, "#g"), [0.0, 0.0, 400.0, 300.0]);
        assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 40.0, 20.0]);
        assert_eq!(rect(&dom, &page, "#b"), [0.0, 280.0, 40.0, 20.0]);
        assert!(page.boxes.vertical);
    }
}

#[test]
fn vertical_rl_blocks_stack_from_the_right() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='writing-mode:vertical-rl;width:100px;height:50px;padding-left:5px'>\
             <div id=a style='width:10px;margin-top:3px;margin-right:4px'></div><div id=b style='width:20px'></div></div>"
        ),
        false,
    );
    // Blocks fill the height (the line length) and stack right to left,
    // from the content box's right edge at 105px.
    assert_eq!(rect(&dom, &page, "#a"), [91.0, 3.0, 10.0, 47.0]);
    assert_eq!(rect(&dom, &page, "#b"), [71.0, 0.0, 20.0, 50.0]);
}

#[test]
fn a_page_without_vertical_text_skips_turning() {
    let (_, page) = lay_out(
        &format!("{BASE}<div style='display:grid'><p>text</p></div>"),
        false,
    );
    assert!(!page.boxes.vertical);
}

#[test]
fn width_and_height_attributes_size_images_and_svg() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<img id=a data-w=100 data-h=50 width=200 height=30>\
             <div><img id=b src=x.png width=40 height=20 alt=''></div>\
             <svg id=c width=40 height=2em></svg>\
             <div style='width:300px'><svg id=d viewBox='0 0 100 50'></svg></div>\
             <iframe id=e></iframe>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2..], [200.0, 30.0]);
    // A picture that never loaded keeps the size its attributes give.
    assert_eq!(rect(&dom, &page, "#b")[2..], [40.0, 20.0]);
    assert_eq!(rect(&dom, &page, "#c")[2..], [40.0, 20.0]);
    // A viewBox alone gives a ratio, so the svg fills the width.
    assert_eq!(rect(&dom, &page, "#d")[2..], [300.0, 150.0]);
    // 300 by 150, plus a 2px border on each side.
    assert_eq!(rect(&dom, &page, "#e")[2..], [304.0, 154.0]);
}

#[test]
fn pictures_that_never_load_show_their_alt_text() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div><img id=a src=x.png alt=hello></div>\
             <div id=wrap><img id=b src=x.png alt=''></div>"
        ),
        false,
    );
    // An inline block holding a 16px icon and the five letters beside it.
    assert_eq!(rect(&dom, &page, "#a")[2..], [66.0, 16.0]);
    // An empty alt means the picture stands for nothing at all.
    assert_eq!(rect(&dom, &page, "#b")[2..], [0.0, 0.0]);
}

#[test]
fn line_breaks_closed_details_and_closed_dialogs() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<p style='margin:0'>a<br id=br>b</p>\
             <details id=d><summary>s</summary><div style='height:50px'></div></details>\
             <details id=o open><summary>s</summary><div style='height:50px'></div></details>\
             <dialog id=g>hi</dialog>"
        ),
        false,
    );
    // A line break takes the height text has on its line.
    assert_eq!(rect(&dom, &page, "#br")[3], 10.0);
    // A closed details shows only its summary.
    assert_eq!(rect(&dom, &page, "#d")[3], 10.0);
    assert_eq!(rect(&dom, &page, "#o")[3], 60.0);
    assert!(page.rect(select(&dom, "#g")[0]).is_none());
}

#[test]
fn before_and_after_make_boxes() {
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>\
             .cf::after {{ content: ''; display: table; clear: both }}\
             #s::before {{ content: attr(data-x) '-' }}\
             #s::after {{ content: none }}\
             #t::before {{ color: red }}\
             #b::before {{ content: 'q'; display: block }}\
             </style>\
             <div id=c class=cf><div style='float:left;width:10px;height:30px'></div></div>\
             <p style='margin:0'><span id=s data-x=ab>x</span><span id=t>x</span></p>\
             <div id=b>x</div>"
        ),
        false,
    );
    // A clearfix `::after` holds the floats in.
    assert_eq!(rect(&dom, &page, "#c")[3], 30.0);
    // Its text, with `attr()` read from the element, goes before.
    assert_eq!(rect(&dom, &page, "#s")[2], 40.0);
    // A rule with no `content` makes no box.
    assert_eq!(rect(&dom, &page, "#t")[2], 10.0);
    // A block `::before` takes a line of its own.
    assert_eq!(rect(&dom, &page, "#b")[3], 20.0);
}

#[test]
fn percentages_look_through_anonymous_blocks() {
    // The inline span sits in an anonymous block after the first div;
    // the div inside it takes half of the outer div's height, as in Chrome.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='height:200px'><div>x</div><span><div id=p style='height:50%'></div></span></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#p")[3], 100.0);
}

#[test]
fn text_that_may_not_wrap_ignores_break_all() {
    // Twenty 10px letters in a 100px box: `white-space: pre` keeps them on
    // one line even with `word-break: break-all` and `overflow-wrap`.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='width:100px;white-space:pre;word-break:break-all'>aaaaaaaaaaaaaaaaaaaa</div>\
             <div id=b style='width:100px;white-space:nowrap;overflow-wrap:anywhere'>aaaaaaaaaaaaaaaaaaaa</div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], 10.0);
    assert_eq!(rect(&dom, &page, "#b")[3], 10.0);
}

#[test]
fn a_closed_details_lays_out_its_contents_with_no_height() {
    // The details is only as tall as its summary, and its contents are
    // laid out below the summary, as Chrome lays them out out of sight.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<details id=d><p id=p style=margin:0>xx</p><summary id=s>yy</summary></details><div id=after>zz</div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#d")[3], 10.0);
    assert_eq!(rect(&dom, &page, "#s")[1], 0.0);
    assert_eq!(rect(&dom, &page, "#p")[1], 10.0);
    assert_eq!(rect(&dom, &page, "#p")[3], 10.0);
    assert_eq!(rect(&dom, &page, "#after")[1], 10.0);
}

#[test]
fn an_inline_leaves_out_its_empty_piece_before_a_block() {
    // The link opens at the end of the line with x on it, but nothing of it
    // shows there: its rectangle starts at the block, as in Chrome.
    let (dom, page) = lay_out(
        &format!("{BASE}<div>x <a id=a><div>y</div>z</a></div>"),
        false,
    );
    let r = rect(&dom, &page, "#a");
    assert_eq!((r[1], r[3]), (10.0, 20.0));
}

#[test]
fn a_percentage_height_that_cannot_resolve_leaves_room_for_the_ratio() {
    // Neither parent has a set height, so `height: 100%` acts as `auto`
    // and the aspect ratio gives the height: half of the 200px width.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='width:200px'><div id=a style='aspect-ratio:2/1;height:100%'></div></div>\
             <div style='display:grid;width:200px'><div id=b style='aspect-ratio:2/1;height:100%'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], 100.0);
    assert_eq!(rect(&dom, &page, "#b")[3], 100.0);
}

#[test]
fn container_rules_use_the_size_layout_gives_the_container() {
    // The rule asks for a container at least 300px wide: the 400px one
    // passes, the 200px one does not.
    let html = format!(
        "{BASE}<style>.c {{ container-type: inline-size }}\
         @container (min-width: 300px) {{ p {{ height: 50px }} }}</style>\
         <div class=c style='width:400px'><p id=a></p></div>\
         <div class=c style='width:200px'><p id=b></p></div>"
    );
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(800.0, 600.0);
    styler.style_page(&mut dom);
    let (page, _) = Layout::new(false).layout_styled(&mut dom, &mut styler, [800.0, 600.0]);
    assert_eq!(rect(&dom, &page, "#a")[3], 50.0);
    assert_eq!(rect(&dom, &page, "#b")[3], 0.0);
}

#[test]
fn container_units_use_the_nearest_container() {
    // Ubuntu's hero: `height: calc(768 * 100cqw / 1232)` in a container
    // 1232px wide is 768px. Container units go by the nearest container
    // above (the 200px one for #b, not #b's own), and by the window where
    // there is none (#c: 10cqw of 800px).
    let html = format!(
        "{BASE}<style>.c {{ container-type: inline-size }} p {{ margin: 0 }}\
         #a {{ height: calc(768 * 100cqw / 1232) }} #b {{ height: 50cqi; width: 50% }}\
         #c {{ height: 10cqw }}</style>\
         <div class=c style='width:1232px'><p id=a></p></div>\
         <div class=c style='width:400px'><div class=c style='width:200px'>\
         <p id=b class=c></p></div></div><p id=c></p>"
    );
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(800.0, 600.0);
    styler.style_page(&mut dom);
    let (page, _) = Layout::new(false).layout_styled(&mut dom, &mut styler, [800.0, 600.0]);
    assert_eq!(rect(&dom, &page, "#a")[3], 768.0);
    assert_eq!(rect(&dom, &page, "#b")[3], 100.0);
    assert_eq!(rect(&dom, &page, "#c")[3], 80.0);
}

#[test]
fn margins_of_blocks_in_a_link_collapse_as_in_a_block() {
    // #a's paragraph comes last in the link, so its bottom margin joins
    // #a's own, as in #b, where it sits in the block itself. In #c it
    // comes first too, so its top margin joins #c's as well.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>p{{margin:5px 0}}</style>\
             <div id=a><a><span>t</span><p>d</p></a></div>\
             <div id=b><span>t</span><p>d</p></div>\
             <div id=c><a><p>d</p></a></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], 25.0);
    assert_eq!(rect(&dom, &page, "#b")[1], 30.0);
    let c = rect(&dom, &page, "#c");
    assert_eq!((c[1], c[3]), (60.0, 10.0));
}

#[test]
fn min_max_and_clamp_hold_a_percentage_between_lengths() {
    // In a 400px box: 74% is 296px, held under 250px; 10% is 40px, held
    // over 100px; clamp keeps 50% (200px) between 50px and 150px. Lengths
    // alone are worked out at once: max(1em, 30px) is 30px at 10px text.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='width:400px'>\
             <p id=a style='margin:0;width:min(74%, 250px)'></p>\
             <p id=b style='margin:0;width:max(10%, 100px)'></p>\
             <p id=c style='margin:0;width:clamp(50px, 50%, 150px)'></p>\
             <p id=d style='margin:0;width:max(1em, 30px)'></p>\
             <p id=e style='margin:0;width:min(151px, max(calc(50vh - 200px), 78px))'></p></div>"
        ),
        false,
    );
    let w = |id: &str| rect(&dom, &page, id)[2];
    // One inside another, as Baidu writes: in a 600px window, 50vh - 200px
    // is 100px, over 78px and under 151px.
    assert_eq!(
        [w("#a"), w("#b"), w("#c"), w("#d"), w("#e")],
        [250.0, 100.0, 150.0, 30.0, 100.0]
    );
}

#[test]
fn a_video_with_nothing_loaded_keeps_its_height_at_any_width() {
    // 300 by 150 with nothing loaded, but no aspect ratio: wider, it stays
    // 150 tall, as in Chrome.
    let (dom, page) = lay_out(
        &format!("{BASE}<video id=v style='width:600px;display:block'></video>"),
        false,
    );
    assert_eq!(rect(&dom, &page, "#v")[3], 150.0);
}

#[test]
fn sticky_boxes_stick_with_the_page_at_the_top() {
    // A 600px window. Baidu's bar is `top: 100%` in a parent as tall as
    // the window, so it sits at the parent's bottom; a `bottom: 0` box
    // below the window moves up to its bottom edge, but not above its
    // parent's top; a `top: 0` box already in view stays.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='height:600px'><div style='height:100px'></div>\
             <div id=a style='position:sticky;top:100%;height:40px'></div></div>\
             <div style='height:300px'><div style='height:250px'></div>\
             <div id=b style='position:sticky;bottom:0;height:20px'></div></div>\
             <div style='height:30px;margin-top:200px'><div id=c style='position:sticky;bottom:0;height:10px'></div></div>\
             <div id=d style='position:sticky;top:0;height:10px'></div>"
        ),
        false,
    );
    let y = |id: &str| rect(&dom, &page, id)[1];
    assert_eq!(
        [y("#a"), y("#b"), y("#c"), y("#d")],
        [560.0, 600.0, 1100.0, 1130.0]
    );
}

#[test]
fn content_visibility_auto_sizes_boxes_off_screen_as_if_empty() {
    // In a 600px window, boxes start within 1500px of the top count as near
    // it. Section a starts at 1450px, so it is shown; b and c, below the
    // 500px a would take if it were empty, keep their intrinsic sizes (200
    // and none), though what is inside them is still laid out.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='height:1450px'></div>\
             <section id=a style='content-visibility:auto;contain-intrinsic-size:10px 500px'>\
             <div style='height:100px'></div></section>\
             <section id=b style='content-visibility:auto;contain-intrinsic-size:auto 200px'>\
             <div style='height:100px'></div></section>\
             <section id=c style='content-visibility:auto'><div id=in style='height:100px'></div></section>"
        ),
        false,
    );
    let [a, b, c, inside] = ["#a", "#b", "#c", "#in"].map(|s| rect(&dom, &page, s));
    assert_eq!((a[1], a[3]), (1450.0, 100.0));
    assert_eq!((b[1], b[3]), (1550.0, 200.0));
    assert_eq!((c[1], c[3]), (1750.0, 0.0));
    assert_eq!((inside[1], inside[3]), (1750.0, 100.0));
}

#[test]
fn a_text_field_stretches_across_its_grid_area() {
    // Gandi's search box: a grid 72px tall, the input spanning both of its
    // columns, fills the area as Chrome does; a check box and an image keep
    // their own size.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;grid-template-columns:200px 100px;height:72px'>\
             <input id=a style='grid-column:1/span 2;padding:0;border:0'></div>\
             <div style='display:grid;height:72px'><input id=b type=checkbox></div>"
        ),
        false,
    );
    let a = rect(&dom, &page, "#a");
    assert_eq!((a[2], a[3]), (300.0, 72.0));
    assert!(rect(&dom, &page, "#b")[3] < 20.0);
}

#[test]
fn an_svg_takes_its_aspect_ratio_from_its_view_box() {
    // 40 by 20 in its viewBox, so 10px tall makes it 20px wide; in a row
    // 19px tall, `height: 100%` makes it 38px wide, also when the row is
    // measured for its parent's width.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<svg id=a viewBox='0 0 40 20' style='height:10px;display:block'></svg>\
             <div style='display:flex'><div style='display:flex;height:19px'>\
             <svg id=b viewBox='0 0 40 20' style='height:100%'></svg></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2], 20.0);
    assert_eq!(rect(&dom, &page, "#b")[2], 38.0);
}

#[test]
fn a_clamped_box_is_as_tall_as_its_first_lines() {
    // Six 10px lines of 40px-wide words in a 45px box: clamped to two, the
    // box is 20px tall; with a row orient, nothing is cut.
    let words = "aaaa aaaa aaaa aaaa aaaa aaaa";
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<p id=a style='margin:0;width:45px;display:-webkit-box;-webkit-box-orient:vertical;\
             -webkit-line-clamp:2;overflow:hidden'>{words}</p>\
             <p id=b style='margin:0;width:45px;-webkit-line-clamp:2'>{words}</p>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], 20.0);
    assert_eq!(rect(&dom, &page, "#b")[3], 60.0);
}

#[test]
fn a_list_in_columns_balances_its_items() {
    // Seven 20px items in three 100px columns: three, three and one, so
    // the list is 60px tall and the fourth item tops the second column.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>li{{height:20px}}</style>\
             <ul id=u style='margin:0;padding:0;list-style:none;width:300px;column-count:3;column-gap:0'>\
             <li>a<li>b<li>c<li id=d>d<li>e<li>f<li id=g>g</ul>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#u")[3], 60.0);
    assert_eq!(rect(&dom, &page, "#d")[..3], [100.0, 0.0, 100.0]);
    assert_eq!(rect(&dom, &page, "#g")[..2], [200.0, 0.0]);
}

#[test]
fn a_zero_percent_flex_basis_in_an_unsized_column_is_the_content() {
    // `flex: 1` is a basis of 0%: of a column with no set height, that is
    // no size, so the item is as tall as what is in it.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=c style='display:flex;flex-direction:column'>\
             <div id=i style='flex:1;min-height:0'><div style='height:44px'></div></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#i")[3], 44.0);
    assert_eq!(rect(&dom, &page, "#c")[3], 44.0);
}

#[test]
fn the_body_overflow_goes_to_the_window() {
    // Wikipedia's body is `overflow-x:hidden`. That goes to the window, so
    // the body's top margin still collapses with its first child's.
    let (dom, page) = lay_out(
        "<style>body{margin:4px 0;overflow-x:hidden}</style><main><div id=a style='margin-top:40px;height:10px'></div></main>",
        false,
    );
    assert_eq!(rect(&dom, &page, "body")[1], 40.0);
    assert_eq!(rect(&dom, &page, "#a")[1], 40.0);
    // With the root's own `overflow` set, the body's stays its own.
    let (dom, page) = lay_out(
        "<style>html{overflow:hidden}body{margin:4px 0;overflow-x:hidden}</style><div id=a style='margin-top:40px;height:10px'></div>",
        false,
    );
    assert_eq!(rect(&dom, &page, "body")[1], 4.0);
    assert_eq!(rect(&dom, &page, "#a")[1], 44.0);
}

#[test]
fn calc_with_a_function_takes_a_bracketed_count() {
    // Amazon Video's card width: `calc((Max(100vw, 0px) - 72px * 2 -
    // (5 - 1) * 24px) / 5)`, where `(5 - 1)` is a number. The window is
    // 800px wide.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='height:calc((Max(100vw, 0px) - 72px * 2 - (5 - 1) * 24px) / 5)'></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], (800.0 - 144.0 - 96.0) / 5.0);
}

#[test]
fn a_wbr_is_a_break_and_no_box() {
    // T-Online's kickers: `Meinung|<wbr>Tagesanbruch`. A line may break at
    // the `<wbr>`, which has no box of its own.
    let (dom, page) = lay_out(
        &format!("{BASE}<div style='width:0'><span id=s>aaaa<wbr>bbbb</span></div>"),
        false,
    );
    assert_eq!(rect(&dom, &page, "#s")[3], 20.0);
    let node = select(&dom, "wbr")[0];
    assert!(page.rect(node).is_none());
}

#[test]
fn grid_lines_take_a_calc_of_numbers() {
    // SharePoint's plan cards: `grid-row-start: calc(11 + var(--rows))`.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;grid-template-rows:repeat(3, 10px)'>\
             <div id=a style='grid-row-start:calc(1 + 2)'></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[1], 20.0);
}

#[test]
fn an_absolute_block_after_text_starts_below_its_line() {
    // NIST's mega menu: an absolute `div` after the menu's button, with
    // `top: auto`, sits below the button's line, as a block would. An
    // absolute `span` stays on the line.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='position:relative'>text<div id=a style='position:absolute'>x</div>\
             <span id=b style='position:absolute'>y</span></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[1], 10.0);
    assert_eq!(rect(&dom, &page, "#a")[0], 0.0);
    assert_eq!(rect(&dom, &page, "#b")[1], 0.0);
}

#[test]
fn a_scrolling_grid_item_asks_nothing_of_a_min_content_size() {
    // T-Online's hero slider: a grid whose item hides its overflow holds a
    // row of full-width slides. Chrome gives such an item no min-content
    // contribution, so the slider takes its column's width, not the
    // slides' widths added up.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='width:min-content'><div style='display:grid'>\
             <div style='overflow:hidden'>xxxxxxxx</div></div></div>\
             <div style='display:grid;width:100px'><div id=b><div style='display:grid'>\
             <div style='overflow:hidden'><div style='display:flex'>\
             <div style='flex:0 0 100%'>xxxxxxxx</div><div style='flex:0 0 100%'>xxxxxxxx</div>\
             </div></div></div></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2], 0.0);
    assert_eq!(rect(&dom, &page, "#b")[2], 100.0);
}

#[test]
fn a_subgrid_takes_its_parents_columns() {
    // workers.dev's table header: a row that spans all three columns of
    // `1fr 212px 264px` and lays its cells in them with `grid-template-
    // columns: subgrid`.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;width:600px;grid-template-columns:1fr 100px 200px'>\
             <div style='grid-column:1 / -1;display:grid;grid-template-columns:subgrid'>\
             <div id=a>a</div><div id=b>b</div><div id=c>c</div></div></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 300.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#b"), [300.0, 0.0, 100.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#c"), [400.0, 0.0, 200.0, 10.0]);
}

#[test]
fn a_line_clamp_counts_lines_through_nested_blocks() {
    // Unity's cards: `line-clamp` on a box whose text is in a `<div><p>`.
    // The clamp counts the lines of its whole formatting context, and the
    // boxes around the last line end with it; what follows is laid out
    // but adds nothing. A box with its own formatting context keeps its
    // lines to itself.
    let clamp =
        "display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:3;overflow:hidden";
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>p{{margin:5px 0}}.c{{{clamp}}}</style>\
             <div class=c id=a><div id=a1 style='padding:2px 0'>\
             <p>a<br>b</p><p id=a2>c<br>d</p><p>e</p></div><p id=a3>f<br>g</p></div>\
             <div class=c id=b><div style='overflow:hidden'>a<br>b<br>c<br>d</div>e</div>"
        ),
        false,
    );
    // 2 of padding, 5 of margin, two lines, 5 of margin, the third line
    // and 2 of padding.
    assert_eq!(rect(&dom, &page, "#a")[3], 44.0);
    assert_eq!(rect(&dom, &page, "#a1")[3], 44.0);
    assert_eq!(rect(&dom, &page, "#a2")[3], 10.0);
    assert_eq!(rect(&dom, &page, "#a3")[1..], [49.0, 800.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#b")[3], 50.0);
}

#[test]
fn a_long_last_word_on_its_own_line_still_breaks() {
    // "aa" ends the first line; the 7-letter word after it is too long for
    // the next one as well. It used to stay whole when nothing followed it.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=a style='width:50px;overflow-wrap:break-word'>aa bbbbbbb</div>\
             <div id=b style='width:50px;white-space:pre-wrap'>aaa bbb\nc</div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[3], 30.0);
    // A word that ends in a kept newline wraps like any other.
    assert_eq!(rect(&dom, &page, "#b")[3], 30.0);
}

#[test]
fn breaking_anywhere_makes_min_content_one_letter_wide() {
    // CSS Text 3 section 5.4: `anywhere` (and `word-break: break-word`)
    // breaks count toward the min-content width; `break-word` ones do not.
    let width = |wrap: &str| {
        let html = format!("{BASE}<div id=a style='width:min-content;{wrap}'>aaaa bb</div>");
        let (dom, page) = lay_out(&html, false);
        rect(&dom, &page, "#a")[2]
    };
    assert_eq!(width("overflow-wrap:anywhere"), 10.0);
    assert_eq!(width("word-break:break-word"), 10.0);
    assert_eq!(width("overflow-wrap:break-word"), 40.0);
}

#[test]
fn a_percentage_does_not_shrink_an_unloaded_image() {
    // wordpress.org's showcase: `max-width: 100%` images 2660px wide by
    // their attributes, in a column of items that shrink to fit. A loaded
    // image lets its item shrink to the column; Chrome lays out an
    // unloaded one as a box of that width.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<style>img{{max-width:100%;height:auto;display:block}}\
             .c{{display:flex;flex-direction:column;align-items:flex-start;width:300px}}</style>\
             <div class=c><div id=a><img src=x.png alt='' width=900 height=90></div></div>\
             <div class=c><div id=b><img data-w=900 data-h=90 alt='' width=900 height=90></div></div>\
             <img id=c src=x.png alt='' width=900 height=9>\
             <div id=d>x<img src=x.png alt='' width=90 height=50 style='display:inline'></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2..], [900.0, 90.0]);
    assert_eq!(rect(&dom, &page, "#b")[2..], [300.0, 30.0]);
    // Its ratio makes it no shorter than the icon, and in a line its
    // baseline is the icon's bottom, 20px down.
    assert_eq!(rect(&dom, &page, "#c")[3], 20.0);
    assert_eq!(rect(&dom, &page, "#d")[3], 50.0);
}

#[test]
fn content_visibility_auto_shows_boxes_within_one_and_a_half_windows() {
    // Chrome looks 150% of the window past each of its edges: in this
    // 600px-tall window, to 1500px.
    let part = "<div style='position:absolute;top:";
    let html = format!(
        "{BASE}{part}1450px'><div id=a style='content-visibility:auto'>a</div></div>\
         {part}1550px'><div id=b style='content-visibility:auto'>b</div></div>"
    );
    let (dom, page) = lay_out(&html, false);
    assert_eq!(rect(&dom, &page, "#a")[3], 10.0);
    assert_eq!(rect(&dom, &page, "#b")[3], 0.0);
}

#[test]
fn a_word_too_long_beside_a_float_goes_below_it() {
    // A broken picture's icon is a 16px float before its `alt` text. In a
    // 40px box, "aaa" does not fit in the 24px beside it.
    let at = |css: &str, html: &str| {
        let html = format!(
            "{BASE}<style>i{{float:left;width:16px;height:16px}}</style>\
             <div style='width:40px;overflow:hidden;{css}'>{html}</div>"
        );
        let (dom, page) = lay_out(&html, false);
        rect(&dom, &page, "#a")
    };
    let word = "<i></i><span id=a>aaa</span>";
    assert_eq!(at("", word)[..2], [0.0, 16.0]);
    // Words that may break anywhere stay while one letter fits...
    assert_eq!(at("overflow-wrap:anywhere", word)[1], 0.0);
    assert_eq!(at("overflow-wrap:anywhere;width:24px", word)[1], 16.0);
    // ...and so do text that does not wrap and a line with text before
    // the float.
    assert_eq!(at("white-space:nowrap", word)[..2], [16.0, 0.0]);
    assert_eq!(at("", "b<i></i><span id=a>aaa</span>")[1], 0.0);
}

#[test]
fn a_float_goes_below_the_floats_it_clears() {
    // Wikipedia's footer: a second left float with `clear: left`.
    for start in ["", "a"] {
        let (dom, page) = lay_out(
            &format!(
                "{BASE}<style>i{{float:left;width:50px;height:30px}}</style>\
                 <div style='overflow:hidden'>{start}<i></i><i id=a style='clear:left'></i>\
                 <i id=b style='float:right;clear:right'></i></div>"
            ),
            false,
        );
        assert_eq!(rect(&dom, &page, "#a")[..2], [0.0, 30.0], "{start:?}");
        assert_eq!(rect(&dom, &page, "#b")[..2], [750.0, 30.0], "{start:?}");
    }
}

#[test]
fn a_subgrids_items_size_its_parents_rows() {
    // Telekom's footer: columns of a title and a list, each `grid-row:
    // span 2; grid-template-rows: subgrid`, so the titles share a row and
    // the lists start level, below the tallest title.
    let sub = "display:grid;grid-row:span 2;grid-template-rows:subgrid";
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div id=g style='display:grid;width:400px;align-items:start;\
             grid-template:auto 1fr / 1fr 1fr;gap:10px'>\
             <div id=a style='{sub};padding:3px 0 5px'><div>a</div><div id=a2>b<br>c</div></div>\
             <div id=b style='{sub};row-gap:4px'><div>a<br>b<br>c</div><div id=b2>d</div></div></div>"
        ),
        false,
    );
    // The first row holds 30px and half of the 6px that b's narrower gap
    // gives back; the second one 20px and a's padding.
    assert_eq!(rect(&dom, &page, "#g")[3], 62.0);
    assert_eq!(rect(&dom, &page, "#a")[3], 62.0);
    assert_eq!(rect(&dom, &page, "#a2")[1], 37.0);
    assert_eq!(rect(&dom, &page, "#b2")[1], 34.0);
}

#[test]
fn auto_fit_fits_tracks_with_no_least_size() {
    // `minmax(0, 1fr)` tracks count as 1px when working out how many fit,
    // and the empty ones collapse, their gaps too: three equal columns.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:grid;width:320px;gap:10px;\
             grid-template-columns:repeat(auto-fit,minmax(0,1fr))'>\
             <b>a</b><b>b</b><b id=c>c</b></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#c"), [220.0, 0.0, 100.0, 10.0]);
}

#[test]
fn an_image_button_is_a_picture_with_a_label() {
    // DuckDNS's sign-in buttons: an `<input type=image>` whose picture did
    // not load shows its label after a 16px icon and wraps it, as an
    // `<img>` does, with no border or padding of its own.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<input id=a type=image src=x.png title='aa bb'>\
             <div><input id=b type=IMAGE src=x.png title='aaa bbb' style='width:40px'></div>\
             <input id=c type=image src=x.png>"
        ),
        false,
    );
    let em = |n: f32| 16.0 + n * 13.333;
    let width = |sel| rect(&dom, &page, sel)[2];
    assert!((width("#a") - em(5.0)).abs() < 0.1);
    // The icon, then a word a line below it.
    assert_eq!(width("#b"), 40.0);
    assert!(rect(&dom, &page, "#b")[3] > 40.0);
    // With no label of its own it says "Submit".
    assert!((width("#c") - em(6.0)).abs() < 0.1);
}

#[test]
fn text_box_trim_cuts_a_box_to_its_text() {
    // Fastly's, GitHub's and Sentry's labels: `text-box: trim-both cap
    // alphabetic` leaves only the letters' height. The test font's letters
    // are 0.8em above the baseline and 0.2em below it, in 30px lines.
    let (dom, page) = lay_out(
        "<style>body{margin:0;font-size:10px;line-height:30px}p{margin:0}\
         .t{text-box:trim-both cap alphabetic}</style>\
         <div id=a class=t>a</div>\
         <div id=b class=t><p id=b1>a</p><p id=b2>b</p></div>\
         <div id=c class=t style='padding:1px'><p style='padding-top:2px'>a</p></div>\
         <div id=d style='text-box:trim-start'>a</div>\
         <div>x<span id=e class=t>a</span></div>",
        false,
    );
    let height = |sel| rect(&dom, &page, sel)[3];
    assert_eq!(height("#a"), 8.0);
    // Blocks inside pass it on to their first and last lines...
    assert_eq!(
        [height("#b"), height("#b1"), height("#b2")],
        [38.0, 20.0, 18.0]
    );
    // ...unless an edge stands between: only the end is cut here.
    assert_eq!(height("#c"), 22.0);
    // One end, to the font's own top.
    assert_eq!(height("#d"), 20.0);
    // An inline box loses only its own height, not its line's.
    assert_eq!(height("#e"), 8.0);
}

#[test]
fn a_size_containers_content_adds_nothing_to_its_width() {
    // AWS's menu panels: `container-type: inline-size` in a row of flex
    // items. Their content must not widen them, as its styles may depend
    // on that width.
    let (dom, page) = lay_out(
        &format!(
            "{BASE}<div style='display:flex;width:300px'>\
             <div id=a style='container-type:inline-size;padding:2px'>aaaa</div>\
             <div id=b style='container-type:inline-size;flex:1'>bbbb</div></div>\
             <div id=c style='container-type:size'><p style='margin:5px 0'>c</p></div>\
             <div id=d style='container-type:inline-size'><p style='margin:5px 0'>d</p></div>"
        ),
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2], 4.0);
    assert_eq!(rect(&dom, &page, "#b")[2], 296.0);
    // `size` counts nothing in the height either; both keep margins in.
    assert_eq!(rect(&dom, &page, "#c")[3], 0.0);
    assert_eq!(rect(&dom, &page, "#d")[3], 20.0);
}

#[test]
fn flexible_tracks_take_no_share_of_a_min_content_size() {
    // CSS Grid 12.7: under a min-content constraint the flex fraction is
    // zero, so `minmax(0, 1fr)` columns ask for nothing.
    let width = |tracks: &str| {
        let html = format!(
            "{BASE}<div id=a style='width:min-content;display:grid;grid-template-columns:{tracks}'>\
             <b>aaaa bb</b><b>a</b></div>"
        );
        let (dom, page) = lay_out(&html, false);
        rect(&dom, &page, "#a")[2]
    };
    assert_eq!(width("minmax(0,1fr) minmax(0,1fr)"), 0.0);
    // A plain `1fr` has an `auto` minimum: its item's longest word.
    assert_eq!(width("1fr 1fr"), 50.0);
}

#[test]
fn text_with_no_line_height_keeps_its_baseline() {
    // Ubuntu's logo rows: `line-height: 0` around inline blocks with
    // negative margins. The letters of the text inside still give the
    // block a baseline, 0.3em below the middle of its empty line.
    let (dom, page) = lay_out(
        "<style>body{margin:0;font-size:10px;line-height:0}\
         b{display:block;height:60px;width:30px}</style>\
         <div id=a><span style='display:inline-block;margin:-16px 0'><b>x</b></span></div>\
         <div id=b><span style='display:inline-block;margin:-16px 0'>\
         <b style='font-size:0'>x</b></span></div>",
        false,
    );
    // From the line's middle, where the block starts, to its bottom margin.
    assert_eq!(rect(&dom, &page, "#a")[3], 44.0);
    // Text of no size gives none, so both margins pull.
    assert_eq!(rect(&dom, &page, "#b")[3], 28.0);
}

#[test]
fn letter_units_are_measured_in_the_elements_font() {
    // GitHub's headline is `max-width: 16ch`. The test font's 0 is 1em wide
    // and its x 0.8em high; a normal line is 1em.
    let mut dom = Dom::from_html(
        "<div id=a style='font-size:10px;width:16ch;height:5ex'></div>\
         <div id=b style='font-size:10px;width:2lh;height:1px'></div>",
    );
    let mut styler = Styler::new(false);
    styler.set_fonts(std::sync::Arc::new(prism_layout::ShaperFonts(
        std::sync::Arc::new(prism_layout::Fixed),
    )));
    styler.style_page(&mut dom);
    let (page, _) = Layout::new(false).layout(&dom, &styler, [800.0, 600.0]);
    assert_eq!(rect(&dom, &page, "#a")[2..], [160.0, 40.0]);
    assert_eq!(rect(&dom, &page, "#b")[2], 20.0);
}

#[test]
fn both_logical_sides_take_one_border() {
    // `border-block` and `border-inline` name two opposite sides at once.
    let (dom, page) = lay_out(
        "<style>body{margin:0}div{width:50px;height:10px}</style>\
         <div id=a style='border-block:3px solid red'></div>\
         <div id=b style='border-inline:2px solid'></div>\
         <div id=c style='border:1px solid;border-block:none'></div>",
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[2..], [50.0, 16.0]);
    assert_eq!(rect(&dom, &page, "#b")[2..], [54.0, 10.0]);
    assert_eq!(rect(&dom, &page, "#c")[2..], [52.0, 10.0]);
}

#[test]
fn containment_keeps_a_boxs_content_in() {
    let (dom, page) = lay_out(
        "<style>body{margin:0;font-size:10px;line-height:20px}\
         p{margin:14px 0}</style>\
         <div id=layout style='contain:layout'><p>x</p></div>\
         <div id=paint style='contain:paint'><p>x</p></div>\
         <div id=strict style='contain:strict'><p>x</p></div>\
         <div id=style style='contain:style'><p>x</p></div>\
         <span style='contain:layout'>y</span>\
         <div id=flex style='display:flex;align-items:baseline'>\
         <i style='contain:layout;height:30px'>x</i><b id=b>y</b></div>",
        false,
    );
    let height = |sel| rect(&dom, &page, sel)[3];
    // Layout and paint containment hold the margins of what is inside.
    assert_eq!(height("#layout"), 48.0);
    assert_eq!(height("#paint"), 48.0);
    // Size containment (part of `strict`) counts the content for nothing.
    assert_eq!(height("#strict"), 0.0);
    assert_eq!(height("#style"), 20.0);
    // The item has no baseline, so the text beside it sits on its bottom
    // edge: 30px less the 13px from the top of a line to its baseline.
    let top = rect(&dom, &page, "#b")[1] - rect(&dom, &page, "#flex")[1];
    assert!(top > 10.0, "{top}");
}

#[test]
fn containment_holds_fixed_boxes() {
    let (dom, page) = lay_out(
        "<style>body{margin:0}i{position:fixed;top:0;height:5px;width:5px}</style>\
         <div style='height:40px'></div>\
         <div style='contain:layout'><i id=a></i></div>\
         <div style='contain:size'><i id=b></i></div>",
        false,
    );
    assert_eq!(rect(&dom, &page, "#a")[1], 40.0);
    assert_eq!(rect(&dom, &page, "#b")[1], 0.0);
}

#[test]
fn text_wrap_lets_lines_wrap_again() {
    // Shopify's menus: `white-space: nowrap` on the menu, `text-wrap:
    // pretty` on the notes in it, which wrap.
    let (dom, page) = lay_out(
        "<style>body{margin:0;font-size:10px;line-height:10px}div{width:50px}</style>\
         <div style='white-space:nowrap'><p id=a style='margin:0;text-wrap:pretty'>aaa bbb</p>\
         <p id=b style='margin:0'>aaa bbb</p></div>\
         <div id=c style='text-wrap:nowrap'>aaa bbb</div>\
         <div style='text-wrap:nowrap'><div id=d style='white-space:normal'>aaa bbb</div></div>\
         <div id=e style='white-space:pre-line'>a\nb</div>",
        false,
    );
    let height = |sel| rect(&dom, &page, sel)[3];
    let heights = ["#a", "#b", "#c", "#d", "#e"].map(height);
    assert_eq!(heights, [20.0, 10.0, 10.0, 20.0, 20.0]);
}

#[test]
fn text_wrap_evens_out_lines() {
    // Each word is one 10px letter wide per letter; a line holds nine.
    let lay = |wrap: &str, text: &str| {
        let words: String = text
            .split(' ')
            .enumerate()
            .map(|(i, w)| format!("<i id=w{i}>{w}</i> "))
            .collect();
        let (dom, page) = lay_out(
            &format!(
                "<style>body{{margin:0;font-size:10px;line-height:10px;width:90px}}\
                 p{{margin:0}}</style><p style='text-wrap:{wrap}'>{words}</p>"
            ),
            false,
        );
        let line = |i| rect(&dom, &page, &format!("#w{i}"))[1] / 10.0;
        (0..text.split(' ').count()).map(line).collect::<Vec<_>>()
    };
    // Filled lines leave one word over.
    assert_eq!(lay("wrap", "aa bb cc dd"), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(lay("balance", "aa bb cc dd"), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(lay("pretty", "aa bb cc dd"), [0.0, 0.0, 1.0, 1.0]);
    // `pretty` leaves a last line of two words or a long word alone.
    assert_eq!(lay("pretty", "aa bb cc dddd"), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(lay("balance", "aa bb cc dddd"), [0.0, 0.0, 1.0, 1.0]);
}

#[test]
fn a_subgrids_items_size_its_parents_columns() {
    // Mozilla's article list: each row is a subgrid in a subgrid, and the
    // columns are as wide as the widest cell of any row.
    let (dom, page) = lay_out(
        "<style>body{margin:0;font-size:10px}\
         .s{display:grid;grid-template-columns:subgrid;grid-column:1/-1}</style>\
         <div style='display:grid;grid-template-columns:max-content max-content 1fr;width:300px'>\
         <div class=s><div class=s style='padding-left:7px'><i id=a>aa</i><i id=b>bbbbb</i><i>c</i></div></div>\
         <div class=s><i>aaaa</i><i>bb</i><i id=c>c</i></div></div>",
        false,
    );
    let across = |sel| {
        let [x, _, w, _] = rect(&dom, &page, sel);
        [x, w]
    };
    // 40px for `aaaa`, not the 27px of the padded `aa`.
    assert_eq!(across("#a"), [7.0, 33.0]);
    assert_eq!(across("#b"), [40.0, 50.0]);
    assert_eq!(across("#c"), [90.0, 210.0]);
}

#[test]
fn centered_and_auto_margin_tables_sit_in_the_middle() {
    // Chrome's numbers for the same boxes in a 200px body.
    let (dom, page) = lay_out(
        "<style>body{margin:0;width:200px;font-size:10px}table{border-spacing:0}</style>\
         <center><table id=a width='50%'><tr><td>x</table></center>\
         <table id=b style='margin:0 auto;width:80px'><tr><td>x</table>\
         <table id=c style='margin-left:auto;width:80px'><tr><td>x</table>\
         <div align=center><div id=d style='width:60px'>x</div></div>\
         <div><div id=e style='width:60px'>x</div></div>",
        false,
    );
    let left = |sel| rect(&dom, &page, sel)[0];
    assert_eq!(
        ["#a", "#b", "#c", "#d", "#e"].map(left),
        [50.0, 60.0, 120.0, 70.0, 0.0]
    );
}

#[test]
fn a_table_in_an_old_page_starts_its_text_afresh() {
    let width = |doctype: &str| {
        let html = format!(
            "{doctype}<style>body{{margin:0;font-size:10px}}table{{border-spacing:0}}\
             td{{padding:0}}</style><table><tr><td id=a>xx</table>"
        );
        let (dom, page) = lay_out(&html, false);
        rect(&dom, &page, "#a")[2]
    };
    assert_eq!(width("<!DOCTYPE html>"), 20.0);
    // Quirks mode: the table does not take the body's font size.
    assert_eq!(width(""), 32.0);
}

#[test]
fn a_closed_details_box_is_as_wide_as_its_summary() {
    let (dom, page) = lay_out(
        "<!DOCTYPE html><style>body{margin:0;font:10px/20px Arial}</style>\
         <details id=a style='display:inline-block'><summary style='list-style:none'>ab</summary>\
         <div style='width:300px;height:50px'>x</div></details><b id=b>c</b>",
        false,
    );
    assert_eq!(rect(&dom, &page, "#a"), [0.0, 0.0, 20.0, 20.0]);
    // Its line is the summary's, not one of the hidden text's.
    assert_eq!(rect(&dom, &page, "#b")[0], 20.0);
}

#[test]
fn the_box_on_top_is_under_the_mouse() {
    let (dom, page) = lay_out(
        "<style>body{margin:0;font-size:10px}div{height:20px}</style>\
         <div id=a><b id=b>xx</b></div>\
         <div id=c style='position:absolute;top:0;left:0;width:10px;z-index:1'></div>\
         <div id=d style='margin-top:-20px'></div>\
         <div id=e style='overflow:hidden;height:5px'><i id=f style='display:block;height:50px'></i></div>\
         <div id=g></div>\
         <div id=h style='position:fixed;top:0;right:0;width:10px'></div>\
         <div style='visibility:hidden;position:absolute;top:0;left:0;width:100%'></div>",
        false,
    );
    let at = |x, y, scroll| {
        let node = page.node_at(x, y, scroll, &|_| None)?;
        dom.attr(node, "id").map(str::to_owned)
    };
    assert_eq!(at(5.0, 5.0, 0.0).as_deref(), Some("c"));
    assert_eq!(at(15.0, 5.0, 0.0).as_deref(), Some("d"));
    assert_eq!(at(15.0, 22.0, 0.0).as_deref(), Some("f"));
    // Cut off by `overflow: hidden`, so what comes after shows.
    assert_eq!(at(15.0, 30.0, 0.0).as_deref(), Some("g"));
    let right = page.viewport[0] - 5.0;
    assert_eq!(at(right, 305.0, 300.0).as_deref(), Some("h"));
}
