// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Display lists and tiles of small pages, with the fixed-size test font
//! (every letter is as wide as the font is tall).

use prism_css::{Styler, select};
use prism_dom::Dom;
use prism_layout::Layout;
use prism_paint::{DisplayList, ItemKind, Rgba, TILE, Tiles};

const VIEW: [f32; 2] = [800.0, 600.0];

struct Painted {
    dom: Dom,
    styler: Styler,
    list: DisplayList,
}

impl Painted {
    fn new(html: &str) -> Painted {
        let mut dom = Dom::from_html(html);
        let mut styler = Styler::new(false);
        styler.set_viewport(VIEW[0], VIEW[1]);
        styler.style_page(&mut dom);
        let list = paint(&dom, &styler);
        Painted { dom, styler, list }
    }

    /// Sets an attribute, then styles, lays out and paints again.
    fn change(&mut self, sel: &str, attr: &str, value: &str) {
        let node = select(&self.dom, sel)[0];
        self.dom.set_attr(node, attr, value);
        self.styler.style_page(&mut self.dom);
        self.list = paint(&self.dom, &self.styler);
    }

    /// The places in the list of fills of `color`.
    fn fills(&self, color: Rgba) -> Vec<usize> {
        let list = &self.list;
        (0..list.items.len())
            .filter(|&i| list.items[i].kind == ItemKind::Fill(color))
            .collect()
    }

    /// The first fill of `color`.
    fn fill(&self, color: Rgba) -> usize {
        *self
            .fills(color)
            .first()
            .unwrap_or_else(|| panic!("no fill of {color:?}"))
    }
}

fn paint(dom: &Dom, styler: &Styler) -> DisplayList {
    let (page, _) = Layout::new(false).layout(dom, styler, VIEW);
    DisplayList::build(dom, &page)
}

const BASE: &str = "<style>body{margin:0;font-size:10px;line-height:10px}</style>";
const RED: Rgba = [255, 0, 0, 255];
const GREEN: Rgba = [0, 128, 0, 255];
const BLUE: Rgba = [0, 0, 255, 255];
const LIME: Rgba = [0, 255, 0, 255];
const NAVY: Rgba = [0, 0, 128, 255];
const TEAL: Rgba = [0, 128, 128, 255];

/// A long page of colored blocks with text.
fn long_page() -> String {
    let mut html = String::from(BASE);
    for i in 0..60 {
        html += &format!(
            "<div id=d{i} style='height:90px;margin:10px;background:rgb({}, 200, 255)'>Block {i} <u>with words</u></div>",
            i * 4
        );
    }
    html
}

#[test]
fn scrolling_a_static_page_repaints_no_tiles() {
    let p = Painted::new(&long_page());
    let mut tiles = Tiles::new();
    assert_eq!(tiles.update(&p.list), 0);
    let bottom = p.list.size[1] - VIEW[1];
    let mut painted = vec![0; tiles.len()];
    let mut y = 0.0;
    // Down in uneven steps, then back up.
    let mut ys = Vec::new();
    while y < bottom {
        ys.push(y);
        y += 37.0;
    }
    ys.push(bottom);
    ys.extend(ys.clone().into_iter().rev());
    for y in ys {
        for t in tiles.to_paint([0.0, y, VIEW[0], VIEW[1]]) {
            painted[t as usize] += 1;
        }
    }
    assert!(
        painted.iter().all(|&n| n == 1),
        "every tile painted once: {painted:?}"
    );
    // Painting the same page again changes no tile.
    assert_eq!(tiles.update(&Painted::new(&long_page()).list), 0);
    assert!(
        tiles
            .to_paint([0.0, 0.0, p.list.size[0], p.list.size[1]])
            .is_empty()
    );
}

#[test]
fn a_forgotten_tile_is_painted_again() {
    let p = Painted::new(&long_page());
    let mut tiles = Tiles::new();
    tiles.update(&p.list);
    let view = [0.0, 0.0, VIEW[0], VIEW[1]];
    let first = tiles.to_paint(view);
    tiles.forget(first[1]);
    tiles.forget(u32::MAX);
    assert_eq!(tiles.to_paint(view), [first[1]]);
}

#[test]
fn a_change_repaints_only_the_tiles_it_touches() {
    let mut p = Painted::new(&long_page());
    let mut tiles = Tiles::new();
    tiles.update(&p.list);
    tiles.to_paint([0.0, 0.0, p.list.size[0], p.list.size[1]]);
    p.change("#d20", "style", "height:90px;margin:10px;background:red");
    // Block 20 is at y 2010 to 2100: one row of tiles (1792 to 2048) and
    // the next, all four columns.
    let changed = tiles.update(&p.list);
    let again = tiles.to_paint([0.0, 0.0, p.list.size[0], p.list.size[1]]);
    let rows: Vec<u32> = again
        .iter()
        .map(|&t| (tiles.rect(t)[1] / TILE) as u32)
        .collect();
    assert_eq!(changed, again.len());
    assert_eq!(rows, [7, 7, 7, 7, 8, 8, 8, 8]);
}

#[test]
fn painting_follows_css_order() {
    let p = Painted::new(&format!(
        "{BASE}<div style='position:relative;z-index:2;background:blue;height:10px'></div>\
         <div style='position:relative;background:teal;height:10px'></div>\
         <div style='float:left;background:lime;width:10px;height:10px'></div>\
         <div style='background:green;height:10px'><span style='background:navy'>x</span></div>\
         <div style='position:absolute;z-index:-1;background:red;width:5px;height:5px'></div>"
    ));
    // Below 0, then blocks, floats, lines, positioned at 0, above 0.
    let order = [RED, GREEN, LIME, NAVY, TEAL, BLUE].map(|c| p.fill(c));
    assert!(order.is_sorted(), "{order:?}");
}

#[test]
fn a_float_paints_whole_but_its_stacking_contexts_join_the_parents() {
    let p = Painted::new(&format!(
        "{BASE}<div style='float:left;background:lime;width:50px;height:50px'>\
         <div style='position:relative;z-index:-1;background:red;height:10px'></div></div>\
         <div style='background:green;height:20px'></div>"
    ));
    let order = [RED, GREEN, LIME].map(|c| p.fill(c));
    assert!(order.is_sorted(), "{order:?}");
}

#[test]
fn colors_in_other_spaces_become_srgb() {
    let colors: [(&str, Rgba); 8] = [
        ("color(display-p3 1 0 0)", [255, 0, 0, 255]),
        ("oklch(0.62796 0.25768 29.234)", [255, 0, 0, 255]),
        ("lab(54.29 80.82 69.9)", [255, 0, 0, 255]),
        ("lch(54.29 106.84 40.85)", [255, 0, 0, 255]),
        ("oklab(1 0 0)", [255, 255, 255, 255]),
        (
            "color(srgb-linear 0.2158 0.2158 0.2158 / 50%)",
            [128, 128, 128, 128],
        ),
        ("color(xyz-d65 0.9505 1 1.089)", [255, 255, 255, 255]),
        ("color(rec2020 0 0 1)", [0, 0, 255, 255]),
    ];
    let mut html = BASE.to_owned();
    for (css, _) in colors {
        html += &format!("<div style='height:1px;background:{css}'></div>");
    }
    let p = Painted::new(&html);
    let got: Vec<Rgba> = p
        .list
        .items
        .iter()
        .filter_map(|i| match i.kind {
            ItemKind::Fill(c) => Some(c),
            _ => None,
        })
        .collect();
    assert_eq!(got.len(), colors.len());
    for ((css, want), got) in colors.iter().zip(got) {
        let close = want.iter().zip(got).all(|(a, b)| a.abs_diff(b) <= 1);
        assert!(close, "{css}: {got:?}, not {want:?}");
    }
}

#[test]
fn the_canvas_takes_the_body_background() {
    let p = Painted::new("<style>body{background:green}</style><div>x</div>");
    assert_eq!(p.list.background, GREEN);
    assert!(
        p.fills(GREEN).is_empty(),
        "the body's background is not painted twice"
    );
    let p = Painted::new("<div>x</div>");
    assert_eq!(p.list.background, [255; 4]);
}

#[test]
fn text_becomes_glyphs_on_the_baseline() {
    let p = Painted::new(&format!(
        "{BASE}<div style='color:blue;margin-left:5px'>ab <u>cd</u></div>"
    ));
    let runs: Vec<_> = p
        .list
        .items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::Glyphs {
                color,
                size,
                glyphs,
                ..
            } => Some((*color, *size, glyphs.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(runs.len(), 2);
    assert_eq!((runs[0].0, runs[0].1), (BLUE, 10.0));
    let xs: Vec<[f32; 2]> = p.list.glyphs.iter().map(|g| [g.x, g.y]).collect();
    assert_eq!(&xs[..2], [[5.0, 8.0], [15.0, 8.0]]);
    let ids: Vec<u32> = p.list.glyphs.iter().map(|g| g.id).collect();
    assert_eq!(ids, ['a', 'b', ' ', 'c', 'd'].map(u32::from));
    // The underline: under "cd", in the text's color.
    let line = &p.list.items[p.fill(BLUE)];
    assert_eq!(line.rect, [35.0, 9.0, 20.0, 1.0]);
}

#[test]
fn inline_boxes_paint_borders_on_their_ends_only() {
    let p = Painted::new(&format!(
        "{BASE}<div style='width:50px'><span style='border:2px solid red'>aaa bbb ccc</span></div>"
    ));
    let widths: Vec<[f32; 4]> = p
        .list
        .items
        .iter()
        .filter_map(|i| match i.kind {
            ItemKind::Border { widths, .. } => Some(widths),
            _ => None,
        })
        .collect();
    assert_eq!(
        widths,
        [
            [2.0, 0.0, 2.0, 2.0],
            [2.0, 0.0, 2.0, 0.0],
            [2.0, 2.0, 2.0, 0.0]
        ]
    );
}

#[test]
fn overflow_clips_what_is_inside() {
    let p = Painted::new(&format!(
        "{BASE}<div style='overflow:hidden;width:50px;height:50px;border:5px solid red'>\
         <div style='width:200px;height:200px;background:green'></div></div>"
    ));
    let inner = &p.list.items[p.fill(GREEN)];
    assert_eq!(
        p.list.groups[inner.group as usize].clip,
        Some([5.0, 5.0, 50.0, 50.0])
    );
    assert_eq!(p.list.shown(inner), Some([5.0, 5.0, 50.0, 50.0]));
}

#[test]
fn opacity_and_fixed_boxes_get_groups() {
    let p = Painted::new(&format!(
        "{BASE}<div style='opacity:0.5;background:green;height:10px'></div>\
         <div style='position:fixed;top:0;background:blue;width:10px;height:10px'></div>"
    ));
    let see_through = &p.list.groups[p.list.items[p.fill(GREEN)].group as usize];
    assert_eq!((see_through.opacity, see_through.fixed), (0.5, false));
    let fixed = &p.list.groups[p.list.items[p.fill(BLUE)].group as usize];
    assert!(fixed.fixed);
    // Fixed boxes are drawn over the tiles, not in them.
    let mut tiles = Tiles::new();
    tiles.update(&p.list);
    assert!(!tiles.items(0).contains(&(p.fill(BLUE) as u32)));
    assert!(tiles.items(0).contains(&(p.fill(GREEN) as u32)));
}

#[test]
fn hidden_boxes_paint_nothing_but_visible_children_do() {
    let p = Painted::new(&format!(
        "{BASE}<div style='visibility:hidden;background:red;height:20px'>\
         <div style='visibility:visible;background:green;height:10px'></div></div>"
    ));
    assert!(p.fills(RED).is_empty());
    assert_eq!(p.fills(GREEN).len(), 1);
}
