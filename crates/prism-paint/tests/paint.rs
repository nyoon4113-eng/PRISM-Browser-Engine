// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Display lists and tiles of small pages, with the fixed-size test font
//! (every letter is as wide as the font is tall).

use prism_core::Mode;
use prism_css::{Styler, select};
use prism_dom::Dom;
use prism_layout::Layout;
use prism_paint::{DisplayList, ItemKind, Rgba, TILE, Tiles, client_rect};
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
    Arc::new(DisplayList::build(dom, &page))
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
    let mut tiles = Tiles::new(false);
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
