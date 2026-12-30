// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Display lists and tiles of small pages, with the fixed-size test font
//! (every letter is as wide as the font is tall).

use prism_core::Mode;
use prism_css::{Styler, select};
use prism_dom::Dom;
use prism_layout::Layout;
use prism_paint::{DisplayList, ItemKind, Pictures, Rgba, TILE, Tiles, client_rect};
use std::sync::Arc;

const VIEW: [f32; 2] = [800.0, 600.0];

struct Painted {
    dom: Dom,
    styler: Styler,
    list: Arc<DisplayList>,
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

fn paint(dom: &Dom, styler: &Styler) -> Arc<DisplayList> {
    let (page, _) = Layout::new(false).layout(dom, styler, VIEW);
    Arc::new(DisplayList::build_with(
        dom,
        &page,
        &mut Pictures::default(),
        Some(styler),
    ))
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
    let mut tiles = Tiles::new(false);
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
fn every_mode_lists_the_same_items_in_each_tile() {
    let p = Painted::new(&long_page());
    let mut one = Tiles::new(false);
    one.update(&p.list);
    for mode in Mode::ALL {
        let mut tiles = Tiles::new(true);
        tiles.router_mut().unwrap().force(Some(mode));
        assert_eq!(tiles.update(&p.list), 0);
        assert_eq!(tiles.len(), one.len());
        for t in 0..one.len() as u32 {
            assert_eq!(tiles.items(t), one.items(t), "tile {t} in {}", mode.name());
        }
        // The same fingerprints: painting the page again changes nothing.
        tiles.to_paint([0.0, 0.0, p.list.size[0], p.list.size[1]]);
        assert_eq!(tiles.update(&Painted::new(&long_page()).list), 0);
    }
}

#[test]
fn a_forgotten_tile_is_painted_again() {
    let p = Painted::new(&long_page());
    let mut tiles = Tiles::new(false);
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
    let mut tiles = Tiles::new(false);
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
        .filter_map(|i| match &i.kind {
            ItemKind::Border(b) => Some(b.widths),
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
    let mut tiles = Tiles::new(false);
    tiles.update(&p.list);
    assert!(!tiles.items(0).contains(&(p.fill(BLUE) as u32)));
    assert!(tiles.items(0).contains(&(p.fill(GREEN) as u32)));
}

#[test]
fn lifted_boxes_land_on_screen_as_the_painter_moves_them() {
    let p = Painted::new(&format!(
        "{BASE}<style>@keyframes go {{ to {{ transform: translateX(100px) }} }}\
         #b {{ animation: go 1s linear infinite }}</style>\
         <div style='height:200px'></div>\
         <div id=b style='height:10px;width:10px;background:blue'></div>\
         <div style='position:fixed;top:0;background:green;width:10px;height:10px'></div>"
    ));
    let list = &p.list;
    let at = |color, time| {
        let r = list
            .on_screen(&list.items[p.fill(color)], 50.0, time)
            .unwrap();
        r.map(|v| v.round())
    };
    // The animated box scrolls with the page and moves as it is at that
    // moment; the fixed one stays at the top of the window.
    assert_eq!(at(BLUE, 0.0), [0.0, 150.0, 10.0, 10.0]);
    assert_eq!(at(BLUE, 0.5), [50.0, 150.0, 10.0, 10.0]);
    assert_eq!(at(GREEN, 0.5), [0.0, 0.0, 10.0, 10.0]);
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

fn near(a: [f32; 6], b: [f32; 6]) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-3)
}

#[test]
fn transforms_move_groups_around_their_origin() {
    let p = Painted::new(&format!(
        "{BASE}<div style='margin-left:100px;width:100px;height:50px;background:green;\
         transform:rotate(90deg)'></div>\
         <div style='width:40px;height:20px;background:blue;\
         transform:translate(50%, 10px) scale(2);transform-origin:0 0'></div>"
    ));
    let turned = &p.list.items[p.fill(GREEN)];
    let m = p.list.groups[turned.group as usize]
        .transform
        .expect("a transform");
    // A quarter turn around the box's centre, (150, 25).
    assert!(near(m, [0.0, 1.0, -1.0, 0.0, 175.0, -125.0]), "{m:?}");
    let shown = p.list.shown(turned).unwrap();
    assert!(near(
        [shown[0], shown[1], shown[2], shown[3], 0.0, 0.0],
        [125.0, -25.0, 50.0, 100.0, 0.0, 0.0]
    ));
    let moved = &p.list.items[p.fill(BLUE)];
    let m = p.list.groups[moved.group as usize].transform.unwrap();
    // Around (0, 50), the box's corner: moved by (20, 10), then doubled.
    assert!(near(m, [2.0, 0.0, 0.0, 2.0, 20.0, -40.0]), "{m:?}");
    // Static transforms stay in the tiles.
    assert!(p.list.lifted.is_empty());
}

#[test]
fn animations_run_from_the_display_list() {
    let p = Painted::new(&format!(
        "{BASE}<style>@keyframes fade {{ from {{ opacity: 0 }} to {{ opacity: 1 }} }}\
         @keyframes go {{ to {{ transform: translateX(100px) }} }}\
         #a {{ animation: fade 2s linear }}\
         #b {{ animation: go 1s linear 0.5s infinite alternate both }}</style>\
         <div id=a style='height:10px;background:green'></div>\
         <div id=b style='height:10px;width:10px;background:blue'></div>\
         <div style='position:relative;top:-5px;z-index:1;height:10px;background:red'></div>\
         <div style='height:10px;width:10px;margin-left:300px;background:teal'></div>"
    ));
    let list = &p.list;
    let fade = list.groups[list.items[p.fill(GREEN)].group as usize]
        .motion
        .clone()
        .expect("animated");
    assert_eq!(fade.at(0.5).0, 0.25);
    // After its end, with no fill, the animation has no effect.
    assert_eq!(fade.at(3.0).0, 1.0);
    let go = list.groups[list.items[p.fill(BLUE)].group as usize]
        .motion
        .clone()
        .unwrap();
    // Filling backwards: the first keyframe holds during the delay.
    assert!(near(go.at(0.2).1, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
    assert!(near(go.at(1.0).1, [1.0, 0.0, 0.0, 1.0, 50.0, 0.0]));
    // The second play goes back.
    assert!(near(go.at(1.75).1, [1.0, 0.0, 0.0, 1.0, 75.0, 0.0]));
    assert!(list.running(100.0));
    // Lifted: the animated boxes, and the red block painted over them
    // where they can reach, but not the teal box out of their way.
    let lifted: Vec<u32> = [p.fill(GREEN), p.fill(BLUE), p.fill(RED)]
        .map(|i| i as u32)
        .to_vec();
    assert_eq!(list.lifted, lifted);
    let mut tiles = Tiles::new(false);
    tiles.update(list);
    assert!(!tiles.items(0).contains(&(p.fill(BLUE) as u32)));
    assert!(tiles.items(1).contains(&(p.fill(TEAL) as u32)));
    // Settled, everything is back in the tiles, as it is at that moment.
    let settled = list.settled(1.0);
    assert!(settled.lifted.is_empty() && !settled.running(0.0));
    let blue = &settled.groups[settled.items[p.fill(BLUE)].group as usize];
    assert!(near(
        blue.transform.unwrap(),
        [1.0, 0.0, 0.0, 1.0, 50.0, 0.0]
    ));
}

#[test]
fn transform_lists_of_other_kinds_mix_as_matrices() {
    let p = Painted::new(&format!(
        "{BASE}<style>@keyframes spin {{ from {{ transform: rotate(0deg) }} \
         to {{ transform: translate(10px, 0) rotate(90deg) }} }}\
         #a {{ animation: spin 1s linear; transform-origin: 0 0 }}</style>\
         <div id=a style='height:10px;width:10px;background:green'></div>"
    ));
    let m = p.list.groups[p.list.items[p.fill(GREEN)].group as usize]
        .motion
        .clone()
        .unwrap();
    // Half way: an eighth of a turn, and half the move.
    let h = std::f32::consts::FRAC_1_SQRT_2;
    assert!(
        near(m.at(0.5).1, [h, h, -h, h, 5.0, 0.0]),
        "{:?}",
        m.at(0.5).1
    );
    assert!(near(m.at(0.999_99).1, [0.0, 1.0, -1.0, 0.0, 10.0, 0.0]));
}

#[test]
fn client_rects_follow_transforms_like_get_bounding_client_rect() {
    // A box moved up by its own height, a box scaled to half around its
    // centre, and a box inside a parent moved down 10px.
    let html = format!(
        "{BASE}<div id=a style='height:40px;transform:translateY(-100%)'></div>\
         <div id=b style='height:40px;transform:scale(0.5)'></div>\
         <div style='transform:translate(0,10px)'><div id=c style='height:20px'></div></div>"
    );
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(VIEW[0], VIEW[1]);
    styler.style_page(&mut dom);
    let (page, _) = Layout::new(false).layout(&dom, &styler, VIEW);
    let rect = |sel: &str| client_rect(&dom, &page, select(&dom, sel)[0]).unwrap();
    assert_eq!(rect("#a")[1], -40.0);
    assert_eq!(rect("#a")[3], 40.0);
    assert_eq!(rect("#b")[1], 50.0);
    assert_eq!(rect("#b")[3], 20.0);
    assert_eq!(rect("#c")[1], 90.0);
}

#[test]
fn shapes_inside_an_svg_have_their_outlines_rects() {
    // A 24-unit viewBox drawn 48px tall: every unit is 2px. A hidden
    // shape in `<defs>` has no rectangle.
    let html = format!(
        "{BASE}<svg viewBox='0 0 24 24' width=48 height=48 style='display:block'>\
         <defs><rect id=hid width=5 height=5 /></defs>\
         <g transform='translate(2 0)'><circle id=c cx=10 cy=10 r=4 /></g>\
         <path id=p d='M2 20h20' stroke=black stroke-width=2 /></svg>"
    );
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(VIEW[0], VIEW[1]);
    styler.style_page(&mut dom);
    let (page, _) = Layout::new(false).layout(&dom, &styler, VIEW);
    let rect = |sel: &str| client_rect(&dom, &page, select(&dom, sel)[0]).unwrap();
    assert_eq!(rect("#c"), [16.0, 12.0, 16.0, 16.0]);
    assert_eq!(rect("#p"), [2.0, 38.0, 44.0, 4.0]);
    assert_eq!(rect("#hid")[3], 0.0);
}

#[test]
fn a_closed_details_does_not_draw_its_contents() {
    let open = Painted::new(&format!(
        "{BASE}<details open><summary>s</summary><div style='height:10px;background:red'></div></details>"
    ));
    assert!(!open.fills(RED).is_empty());
    let closed = Painted::new(&format!(
        "{BASE}<details><summary>s</summary><div style='height:10px;background:red'></div></details>"
    ));
    assert!(closed.fills(RED).is_empty());
}

#[test]
fn css_moves_and_hides_shapes_inside_an_svg() {
    // workers.dev's drawings: `transform` in CSS on an svg's groups. The
    // viewBox is drawn at four times its size.
    let html = format!(
        "{BASE}<style>#a{{transform:scale(.5) translate(10px,20px)}}\
         #b{{transform:translate(50%);transform-box:fill-box}}\
         #c{{transform:scale(2);transform-origin:center;transform-box:fill-box}}\
         #d{{translate:10px 5px}}#e{{display:none}}</style>\
         <svg viewBox='0 0 100 50' width=400 height=200 style='display:block'>\
         <g id=a><rect id=a1 x=10 y=10 width=20 height=10 /></g>\
         <rect id=b x=10 y=10 width=20 height=10 transform='scale(9)' />\
         <rect id=c x=10 y=10 width=20 height=10 />\
         <rect id=d x=10 y=10 width=20 height=10 transform='scale(2)' />\
         <rect id=e x=10 y=10 width=20 height=10 /></svg>"
    );
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(VIEW[0], VIEW[1]);
    styler.style_page(&mut dom);
    let (page, _) = Layout::new(false).layout(&dom, &styler, VIEW);
    let rect = |sel: &str| client_rect(&dom, &page, select(&dom, sel)[0]).unwrap();
    // Around the viewport's corner unless told otherwise; a group moves
    // what is in it.
    assert_eq!(rect("#a"), [40.0, 60.0, 40.0, 20.0]);
    assert_eq!(rect("#a1"), [40.0, 60.0, 40.0, 20.0]);
    // CSS's `transform` replaces the attribute; `translate` goes before it.
    assert_eq!(rect("#b"), [80.0, 40.0, 80.0, 40.0]);
    assert_eq!(rect("#c"), [0.0, 20.0, 160.0, 80.0]);
    assert_eq!(rect("#d"), [120.0, 100.0, 160.0, 80.0]);
    assert_eq!(rect("#e"), [0.0; 4]);
}

#[test]
fn clip_path_inset_cuts_a_box_down() {
    let list = |clip: &str| {
        let mut dom = Dom::from_html(&format!(
            "<style>body{{margin:0}}div{{width:100px;height:40px;background:red;clip-path:{clip}}}\
             </style><div></div>"
        ));
        let mut styler = Styler::new(false);
        styler.style_page(&mut dom);
        paint(&dom, &styler)
    };
    let clip = |text: &str| list(text).groups.iter().find_map(|g| g.clip);
    assert_eq!(clip("none"), None);
    assert_eq!(clip("inset(5px 25%)"), Some([25.0, 5.0, 50.0, 30.0]));
    // The usual way to hide a label from sight but not from readers.
    assert_eq!(clip("inset(50%)"), Some([50.0, 20.0, 0.0, 0.0]));
    // Other shapes are read but do not clip yet; nonsense is not read.
    assert_eq!(clip("circle(10px)"), None);
    let supports = |test: &str| {
        let mut dom = Dom::from_html(&format!(
            "<style>@supports (clip-path:{test}){{div{{width:7px}}}}</style><div></div>"
        ));
        let mut styler = Styler::new(false);
        styler.style_page(&mut dom);
        let div = prism_css::select(&dom, "div")[0];
        styler.style_of(&dom, div).unwrap().value("width").unwrap() == "7px"
    };
    assert!(supports("polygon(50% 0%,0% 100%,100% 100%)"));
    assert!(supports("border-box"));
    assert!(!supports("inset()"));
    assert!(!supports("wobble(3px)"));
}

#[test]
fn rotate_and_scale_take_calc() {
    let same = |calc: &str, plain: &str| {
        let at = |style: &str| {
            let mut dom = Dom::from_html(&format!(
                "<style>body{{margin:0}}div{{--n:1;width:60px;height:20px;{style}}}</style><div></div>"
            ));
            let mut styler = Styler::new(false);
            styler.style_page(&mut dom);
            let (page, _) = Layout::new(false).layout(&dom, &styler, [800.0, 600.0]);
            client_rect(&dom, &page, select(&dom, "div")[0]).unwrap()
        };
        assert_eq!(at(calc), at(plain), "{calc}");
        assert_ne!(at(calc), at(""), "{calc}");
    };
    // Shopify's ring of tiles, each turned by its number.
    same("rotate:calc(var(--n)*40deg)", "rotate:40deg");
    same("rotate:calc(-1*30deg - 10deg)", "rotate:-40deg");
    same("scale:calc(1/2) 3", "scale:0.5 3");
}

#[test]
fn perspective_sizes_boxes_by_their_depth() {
    let rect = |transform: &str| {
        let mut dom = Dom::from_html(&format!(
            "<style>body{{margin:0}}div{{width:60px;height:20px;transform:{transform}}}</style><div></div>"
        ));
        let mut styler = Styler::new(false);
        styler.style_page(&mut dom);
        let (page, _) = Layout::new(false).layout(&dom, &styler, [800.0, 600.0]);
        let r = client_rect(&dom, &page, select(&dom, "div")[0]).unwrap();
        r.map(|n| (n * 100.0).round() / 100.0)
    };
    // Shopify's side cards: 10px back, seen from 50px: 50/60 the size.
    let card = rect("perspective(50px) translate3d(-50%,0,-10px)");
    assert_eq!(card, [-20.0, 1.67, 50.0, 16.67]);
    assert_eq!(rect("perspective(100px) translateZ(20px)")[2], 75.0);
    // Depth needs a perspective, and before it.
    assert_eq!(rect("translateZ(20px)")[2], 60.0);
    assert_eq!(rect("translateZ(20px) perspective(100px)")[2], 60.0);
}

#[test]
fn text_takes_the_lines_of_the_boxes_around_it() {
    // How many lines are drawn, each one a fill under `x`.
    let lines = |inside: &str| {
        let p = Painted::new(&format!("{BASE}<div style='color:green'>{inside}</div>"));
        p.fills(GREEN).len()
    };
    assert_eq!(lines("x"), 0);
    assert_eq!(lines("<u><b><i>x</i></b></u>"), 1);
    assert_eq!(lines("<u><b><s>x</s></b></u>"), 2);
    assert_eq!(lines("<u><p><i>x</i></p></u>"), 1);
    // Boxes out of the flow, and inline blocks, are not underlined.
    assert_eq!(lines("<u><b style='float:left'>x</b></u>"), 0);
    assert_eq!(
        lines("<u><b style='display:inline-block'><i>x</i></b></u>"),
        0
    );
    assert_eq!(
        lines("<u><b style='display:inline-block'><s>x</s></b></u>"),
        1
    );
}

#[test]
fn rounded_boxes_keep_their_corners() {
    let p = Painted::new(&format!(
        "{BASE}<div style='width:40px;height:20px;background:red;border:2px solid blue;
         border-radius:30px'></div>
         <div style='width:40px;height:20px;background:red;border-radius:10% 0'></div>"
    ));
    let rounded: Vec<([f32; 4], Rgba, f32)> = p
        .list
        .items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::Rounded(r) => Some((r.radii, r.fill, r.border)),
            _ => None,
        })
        .collect();
    // 30px corners on a 44 by 24 box shrink to fit: 44 / 60 of 30 is 22,
    // and 24 / 60 of 30 is 12, the smaller.
    assert_eq!(rounded[0], ([12.0; 4], [255, 0, 0, 255], 0.0));
    assert_eq!(rounded[1], ([12.0; 4], [0; 4], 2.0));
    // 10% of the shorter side, 20px, on the top-left and bottom-right.
    assert_eq!(rounded[2], ([2.0, 0.0, 2.0, 0.0], [255, 0, 0, 255], 0.0));
}

#[test]
fn shadows_go_under_and_gradients_over_the_background() {
    let p = Painted::new(&format!(
        "{BASE}<div style='margin:20px;width:40px;height:20px;
         box-shadow:2px 3px 4px 1px blue, 0 0 red;
         background:green linear-gradient(to right, red, blue)'></div>"
    ));
    let kinds: Vec<&ItemKind> = p.list.items.iter().map(|i| &i.kind).collect();
    let shadow = kinds
        .iter()
        .position(|k| matches!(k, ItemKind::Shadow(_)))
        .expect("a shadow");
    let fill = p.fill(GREEN);
    let gradient = kinds
        .iter()
        .position(|k| matches!(k, ItemKind::Gradient(_)))
        .expect("a gradient");
    assert!(shadow < fill && fill < gradient);
    // The blue shadow is written first, so it is drawn on top: after the
    // red one. It is moved by 2, 3 and grown by its 1px spread, and its
    // item takes in the blur.
    assert!(matches!(kinds[shadow], ItemKind::Shadow(s) if s.color == RED));
    let item = &p.list.items[shadow + 1];
    let ItemKind::Shadow(blue) = &item.kind else {
        unreachable!()
    };
    assert_eq!((blue.shape, blue.color), ([21.0, 22.0, 42.0, 22.0], BLUE));
    // Nothing of it shows inside the box itself.
    assert_eq!(blue.hole, [20.0, 20.0, 40.0, 20.0]);
    assert_eq!(item.rect, [15.0, 16.0, 54.0, 34.0]);
    let ItemKind::Gradient(blend) = kinds[gradient] else {
        unreachable!()
    };
    // Left to right across the box, red to blue.
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3;
    assert!(near(blend.from, [20.0, 30.0]) && near(blend.to, [60.0, 30.0]));
    assert_eq!(blend.stops, [(0.0, RED), (1.0, BLUE)]);
}

#[test]
fn a_masked_icon_paints_no_square() {
    let p = Painted::new(
        "<div style='width:16px;height:16px;background:#ff0000;\
         -webkit-mask-image:url(icon.svg)'></div>\
         <div style='width:16px;height:16px;background:#00ff00'></div>",
    );
    assert!(p.fills([255, 0, 0, 255]).is_empty());
    assert_eq!(p.fills([0, 255, 0, 255]).len(), 1);
}

/// The `<svg>` shapes in the list.
fn shapes(p: &Painted) -> Vec<prism_paint::Outline> {
    p.list
        .items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::Shape(s) => Some((**s).clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn svg_percentages_are_of_the_picture() {
    let p = Painted::new(&format!(
        "{BASE}<svg width=30 height=10 style='display:block'>\
         <rect width='100%' height='50%' fill='red'/></svg>"
    ));
    let s = shapes(&p);
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!(s[0].segs[2], prism_paint::Seg::Line([30.0, 5.0]));
}

#[test]
fn svg_shapes_are_scaled_from_the_view_box_onto_the_page() {
    use prism_paint::Seg;
    let p = Painted::new(&format!(
        "{BASE}<div style='color:blue'><svg viewBox='0 0 10 10' width=20 height=20 \
         style='display:block'><path d='M0 0H10v10z' fill='red'/>\
         <g transform='translate(5 0)'><circle cx=0 cy=5 r=4 fill=none \
         stroke=currentColor stroke-width=1/></g>\
         <path d='M0 5 A5 5 0 0 1 10 5'/></svg></div>"
    ));
    let s = shapes(&p);
    assert_eq!(s.len(), 3, "{s:?}");
    assert_eq!(s[0].color, RED);
    assert_eq!(
        s[0].segs,
        [
            Seg::Move([0.0, 0.0]),
            Seg::Line([20.0, 0.0]),
            Seg::Line([20.0, 20.0]),
            Seg::Close
        ]
    );
    // The circle is only stroked, in the text color, twice as wide.
    assert_eq!((s[1].color, s[1].stroke), (BLUE, 2.0));
    assert_eq!(s[1].segs[0], Seg::Move([18.0, 10.0]));
    // A half-circle arc ends where it was told to, black by default.
    assert_eq!(s[2].color, [0, 0, 0, 255]);
    let Some(Seg::Cubic(_, _, end)) = s[2].segs.last() else {
        panic!("no curve: {:?}", s[2].segs)
    };
    assert!((end[0] - 20.0).abs() < 1e-3 && (end[1] - 10.0).abs() < 1e-3);
}

/// A 2 by 2 PNG: red, blue, then green and a see-through white.
const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAE0lEQVR4nGP4z8AAQmDqPxAwAABIyQj4l018qgAAAABJRU5ErkJggg==";

/// A decoded picture in the list.
#[derive(Debug)]
struct Found {
    place: [f32; 4],
    repeat: [bool; 2],
    /// The rectangle it is drawn in.
    rect: [f32; 4],
    key: u64,
}

fn pictures(p: &Painted) -> Vec<Found> {
    p.list
        .items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::Picture(it) => Some(Found {
                place: it.place,
                repeat: it.repeat,
                rect: i.rect,
                key: it.key,
            }),
            _ => None,
        })
        .collect()
}

#[test]
fn pictures_are_sized_placed_and_repeated_in_the_padding_box() {
    let p = Painted::new(&format!(
        "{BASE}<style>div{{width:100px;height:50px}}\
         #a{{background:url({PNG}) right 4px center/16px no-repeat}}\
         #b{{border:5px solid;background:url({PNG}) 0 100% repeat-x}}</style>\
         <div id=a></div><div id=b></div>"
    ));
    let found = pictures(&p);
    assert_eq!(found.len(), 2, "{found:?}");
    // 16 pixels square, 4 from the right edge and centered down.
    let place = [100.0 - 4.0 - 16.0, 17.0, 16.0, 16.0];
    assert_eq!(found[0].place, place);
    assert_eq!(found[0].repeat, [false, false]);
    assert_eq!(
        found[0].rect, place,
        "a picture that does not repeat is drawn once"
    );
    // At its own size, at the bottom of the padding box (inside the
    // border), repeated across the whole border box.
    assert_eq!(found[1].place, [5.0, 50.0 + 5.0 + 48.0, 2.0, 2.0]);
    assert_eq!(found[1].repeat, [true, false]);
    assert_eq!(found[1].rect, [0.0, 50.0 + 5.0 + 48.0, 110.0, 2.0]);
    // The same picture keeps its name from one paint to the next, so its
    // tiles are not drawn again.
    assert_eq!(found[0].key, found[1].key);
    assert_eq!(
        pictures(&Painted::new(&format!(
            "{BASE}<div style='height:9px;background:url({PNG})'></div>"
        )))[0]
            .key,
        found[0].key
    );
}

#[test]
fn a_masked_icon_is_drawn_in_its_background_color() {
    let p = Painted::new(&format!(
        "{BASE}<style>i{{display:block;width:20px;height:20px;background:#ff0000;\
         mask:url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' \
         viewBox='0 0 10 10'%3E%3Cpath d='M0 0H10V10z' fill='%23123456'/%3E%3C/svg%3E\") \
         0 0/contain no-repeat}}</style><i></i>"
    ));
    assert!(p.fills(RED).is_empty(), "no square of the background");
    let s = shapes(&p);
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!(s[0].color, RED, "drawn in the background color");
    use prism_paint::Seg;
    assert_eq!(
        s[0].segs[..3],
        [
            Seg::Move([0.0, 0.0]),
            Seg::Line([20.0, 0.0]),
            Seg::Line([20.0, 20.0])
        ]
    );
}

#[test]
fn a_raster_mask_is_tinted_with_the_background_color() {
    let p = Painted::new(&format!(
        "{BASE}<div style='width:4px;height:4px;background-color:#0000ff;\
         border:2px solid transparent;-webkit-mask:url({PNG}) 50%/100% no-repeat'></div>"
    ));
    let found: Vec<_> = p
        .list
        .items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::Picture(it) => Some((it.picture.pixels.clone(), it.place)),
            _ => None,
        })
        .collect();
    assert_eq!(found.len(), 1);
    // A mask is placed in the border box, not the padding box.
    assert_eq!(found[0].1, [0.0, 0.0, 8.0, 8.0]);
    // Blue wherever the mask is opaque; see-through where it is not.
    assert_eq!(found[0].0[..4], [0, 0, 255, 255]);
    assert_eq!(found[0].0[12..], [0, 0, 255, 0]);
}

#[test]
fn boxes_of_absurd_sizes_keep_a_bounded_page_of_tiles() {
    let pages = [
        "<style>*{position:absolute;transform:scale(1e30) rotate(1e9deg)}</style><p>a<p>b",
        "<style>*{width:1e38px;height:-1e38px;margin:1e30px}</style><p>a<p>b",
        "<style>*{font-size:1e20px;letter-spacing:-1e20px;word-spacing:1e30px}</style><p>a b",
        "<style>*{display:table-cell;border:1e30px solid red}</style><p>a<p>b",
        "<style>*{box-shadow:0 0 1e30px 1e30px red;filter:blur(1e30px)}</style><p>a",
    ];
    for html in pages {
        let p = Painted::new(html);
        for beams in [false, true] {
            let mut tiles = Tiles::new(beams);
            tiles.update(&p.list);
            assert!((1..=1 << 16).contains(&tiles.len()), "{html}");
            tiles.to_paint([0.0, 0.0, f32::MAX, f32::MAX]);
        }
    }
}

#[test]
fn a_box_layout_adds_does_not_repeat_its_parents_look() {
    // The text beside the inner block gets a box of its own.
    let p = Painted::new(
        "<style>body{margin:0;font-size:10px}</style>\
         <div style='background:#ff000080;opacity:0.5;transform:translate(5px)'>text<div>x</div></div>",
    );
    assert_eq!(p.fills([255, 0, 0, 128]).len(), 1);
    let see_through = p.list.groups.iter().filter(|g| g.opacity < 1.0);
    assert_eq!(see_through.count(), 1);
}

#[test]
fn the_bodys_gradient_covers_the_page() {
    let p = Painted::new(
        "<style>body{margin:10px;background:linear-gradient(red,blue)}</style>\
         text<div style='height:80px'></div>",
    );
    let rects: Vec<[f32; 4]> = p
        .list
        .items
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Gradient(_)))
        .map(|i| i.rect)
        .collect();
    let [w, h] = p.list.size;
    // Each is as big as the root element's box, one below the other.
    assert!(rects.len() > 1, "{rects:?}");
    assert!(rects.iter().all(|r| r[0] == 0.0 && r[2] == w && r[3] < h));
    assert!(rects.iter().map(|r| r[1] + r[3]).fold(0.0, f32::max) >= h);
}

#[test]
fn sheets_color_the_shapes_of_an_icon() {
    let p = Painted::new(&format!(
        "{BASE}<style>.i{{--k:#0000ff}}.i .a{{fill:var(--k)}}.i .b{{stroke:lime;fill:none}}
         .i .gone{{opacity:var(--no,0)}}.c path{{fill:currentColor}}.c{{color:teal}}</style>
         <svg style='display:none'><symbol id=home viewBox='0 0 10 10'><path d='M0 0h10v10H0z'/></symbol></svg>
         <svg class=i width=10 height=10><path class=a fill=red d='M0 0h5v5H0z'/>
         <path class=b stroke-linejoin=round d='M0 0h5v5H0z'/><path class='a gone' d='M0 0h1v1H0z'/></svg>
         <svg width=40 height=40 fill=red><use href=#home /></svg>
         <svg class=c width=10 height=10><path d='M0 0h5v5H0z'/></svg>
         <svg width=10 height=10><linearGradient id=g><stop stop-color=#f00 /><stop offset=1 stop-color=#00f />
         </linearGradient><path fill='url(#g)' d='M0 0h5v5H0z'/></svg>"
    ));
    let all = shapes(&p);
    let colors: Vec<Rgba> = all.iter().map(|s| s.color).collect();
    assert_eq!(colors[..2], [BLUE, LIME]);
    assert!(all[1].stroke > 0.0 && all[1].bent && !all[1].round);
    let seen: Vec<Rgba> = colors[2..].iter().filter(|c| c[3] > 0).copied().collect();
    assert_eq!(seen[..2], [RED, TEAL]);
    // Until gradients are drawn, their mean stands in.
    assert_eq!(seen.len(), 3);
    assert!(seen[2][0].abs_diff(128) < 2 && seen[2][2].abs_diff(128) < 2);
}

#[test]
fn a_part_of_a_picture_file_is_a_picture() {
    let file = b"<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'>\
        <style>svg>[id]{display:none}svg>[id]:target{display:inline}.r{fill:red}</style>\
        <path id='a' d='M0 0h4v4H0z'/><path id='b' class='r' d='M0 0h4v4H0z'/></svg>";
    let colors = |url: &str| {
        let mut all = Pictures::default();
        all.add_file(url, file, "image/svg+xml");
        let (shapes, _) = all.shapes(url).expect("reads");
        shapes.iter().map(|s| s.color).collect::<Vec<_>>()
    };
    assert_eq!(colors("i.svg#a"), [[0, 0, 0, 255]]);
    assert_eq!(colors("i.svg#b"), [RED]);
    assert!(colors("i.svg").is_empty());
}

#[test]
fn a_shadow_inside_a_box_rings_it() {
    let p = Painted::new(&format!(
        "{BASE}<div style='width:50px;height:20px;box-shadow:inset 0 0 0 2px red'></div>\
         <div style='width:50px;height:20px;box-shadow:inset 0 -3px 0 lime'></div>"
    ));
    let has = |what: &str| {
        p.list
            .items
            .iter()
            .any(|i| format!("{:?}", i.kind).contains(what))
    };
    assert!(has("widths: [2.0, 2.0, 2.0, 2.0]"));
    assert!(has("widths: [0.0, 0.0, 3.0, 0.0]"));
}

#[test]
fn what_an_animation_leaves_is_there() {
    let p = Painted::new(&format!(
        "{BASE}<style>@keyframes k{{from{{background:red}}to{{background:var(--to)}}}}
         div{{--to:lime;height:10px;background:red;animation:k 1s}}
         .f{{animation-fill-mode:forwards}}.r{{animation:k 1s reverse both;--to:navy;background:blue}}</style>
         <div></div><div class=f></div><div class=r></div>"
    ));
    assert_eq!((p.fills(RED).len(), p.fills(LIME).len()), (2, 1));
}

#[test]
fn a_round_box_may_lack_a_side() {
    let p = Painted::new(&format!(
        "{BASE}<div style='border:1px solid red;border-right:0;border-radius:9px 0 0 9px;\
         background:lime;width:50px;height:20px'></div>"
    ));
    let round: Vec<_> = (p.list.items.iter())
        .filter_map(|i| match &i.kind {
            ItemKind::Rounded(r) if r.fill[3] > 0 => Some((i.rect, r.fill, r.radii)),
            _ => None,
        })
        .collect();
    assert_eq!(
        round[1..],
        [
            ([0.0, 0.0, 51.0, 22.0], RED, [9.0, 0.0, 0.0, 9.0]),
            ([1.0, 1.0, 50.0, 20.0], LIME, [8.0, 0.0, 0.0, 8.0]),
        ]
    );
}

#[test]
fn words_move_once_with_the_box_around_them() {
    let y = |css: &str| {
        let p = Painted::new(&format!("{BASE}<p>a <a style='{css}'>b</a></p>"));
        p.list.glyphs.last().expect("a letter").y
    };
    let still = y("");
    assert_eq!(y("position:relative;top:30px"), still + 30.0);
}
