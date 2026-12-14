// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Builds the display list and tiles of a whole page, then scrolls it from
//! top to bottom and back, counting the tiles painted. The tiles are timed
//! on one thread and in each mode the router can run their items in.
//!
//! Set `PRISM_PAGE` to a saved HTML page (CI uses a Wikipedia article);
//! without it, a made-up page of colored boxes and text is used.

use prism_core::Mode;
use prism_css::Styler;
use prism_dom::Dom;
use prism_layout::Layout;
use prism_paint::{DisplayList, ItemKind, Tiles};
use std::sync::Arc;
use std::time::Instant;

const RUNS: usize = 5;
const VIEWPORT: [f32; 2] = [1280.0, 800.0];

fn made_up_page() -> String {
    let mut html = String::from(
        "<style>body{font:14px/1.5 sans-serif} .card{background:#eef;border:1px solid #99c;\
         padding:8px;margin:8px 0} .card b{background:oklch(0.9 0.1 90)}</style>",
    );
    for i in 0..600 {
        html += &format!(
            "<div class=card><h3>Card {i}</h3><p>Some words about card {i}, with <b>a bright note</b> \
             and <u>an underline</u>.</p></div>"
        );
    }
    html
}

/// Runs `f` `RUNS` times; gives the fastest time in milliseconds and the
/// last result.
fn best<T>(mut f: impl FnMut() -> T) -> (f64, T) {
    let mut ms = f64::MAX;
    let mut last = None;
    for _ in 0..RUNS {
        let started = Instant::now();
        let out = f();
        ms = ms.min(started.elapsed().as_secs_f64() * 1e3);
        last = Some(out);
    }
    (ms, last.expect("at least one run"))
}

fn main() {
    let (source, html) = match std::env::var("PRISM_PAGE") {
        Ok(path) => match std::fs::read_to_string(&path) {
            Ok(html) => (path, html),
            Err(e) => panic!("could not read PRISM_PAGE {path}: {e}"),
        },
        Err(_) => ("a made-up page".to_owned(), made_up_page()),
    };
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(VIEWPORT[0], VIEWPORT[1]);
    styler.style_page(&mut dom);
    let (page, _) = Layout::new(false).layout(&dom, &styler, VIEWPORT);

    let (list_ms, list) = best(|| DisplayList::build(&dom, &page));
    let list = Arc::new(list);
    let glyph_items = list
        .items
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Glyphs { .. }))
        .count();
    let (tiles_ms, _) = best(|| Tiles::new(false).update(&list));
    let mut modes = Vec::new();
    for mode in Mode::ALL.into_iter().map(Some).chain([None]) {
        let mut tiles = Tiles::new(true);
        if let Some(router) = tiles.router_mut() {
            router.force(mode);
        }
        // Each mode twice untimed (the first time warms it up), so the
        // router has timed them all.
        for _ in 0..8 {
            tiles.update(&list);
        }
        let (ms, _) = best(|| tiles.update(&list));
        modes.push((mode, ms));
    }

    // Scroll down 100 pixels at a time, then back up.
    let mut tiles = Tiles::new(false);
    tiles.update(&list);
    let bottom = (list.size[1] - VIEWPORT[1]).max(0.0);
    let steps = (bottom / 100.0).ceil() as usize;
    let mut ys: Vec<f32> = (0..=steps)
        .map(|s| (s as f32 * 100.0).min(bottom))
        .collect();
    ys.extend(ys.clone().into_iter().rev());
    let mut down = 0;
    for (i, &y) in ys.iter().enumerate() {
        let painted = tiles.to_paint([0.0, y, VIEWPORT[0], VIEWPORT[1]]).len();
        if i <= steps {
            down += painted;
        }
    }
    let again = tiles.update(&Arc::new(DisplayList::build(&dom, &page)));

    println!("Painting {source}:");
    println!(
        "  display list: {} items ({glyph_items} glyph runs, {} glyphs), {} groups, {:.2} ms",
        list.items.len(),
        list.glyphs.len(),
        list.groups.len(),
        list_ms
    );
    println!(
        "  tiles: {} of 256 px, {:.2} ms to fingerprint without the router",
        tiles.len(),
        tiles_ms
    );
    let one_ms = modes[0].1;
    for (mode, ms) in modes {
        let name = mode.map_or("the router picks", |m| m.name());
        println!("    {name:<18} {ms:.2} ms   {:.2}x one thread", one_ms / ms);
    }
    println!(
        "  scrolling {} px down and back up in {} steps: {} tiles painted going down, {} in all",
        bottom,
        ys.len(),
        down,
        tiles.paints
    );
    println!("  the same page painted again: {again} tiles changed");
    assert_eq!(
        tiles.paints as usize, down,
        "scrolling back up painted tiles again"
    );
    assert_eq!(again, 0, "a page that did not change has changed tiles");
}
