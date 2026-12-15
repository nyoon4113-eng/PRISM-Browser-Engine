// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How long finding the computer's fonts takes, and laying out a page with
//! real text, on one thread, with beams, and in whichever of the two the
//! router picks once it has timed both. A shaper keeps the words it has
//! shaped, so "fresh" times a shaper that has seen none of the page yet
//! and the other lines time laying it out again. Set `PRISM_PAGE` to an
//! HTML file to use it instead of a made-up page in several scripts.

use prism_core::Mode;
use prism_css::Styler;
use prism_dom::Dom;
use prism_layout::{Layout, Page};
use prism_text::{FontDb, TextShaper};
use std::sync::Arc;
use std::time::Instant;

const RUNS: usize = 5;
/// Passes the router may spend timing each mode before the timed runs.
const WARM_UP: usize = 8;
const VIEWPORT: [f32; 2] = [1280.0, 800.0];

fn made_up_page() -> String {
    let mut html = String::from("<!DOCTYPE html><body style='font: 16px/1.5 sans-serif'>");
    for i in 0..300 {
        html += &format!(
            "<p>Paragraph {i}: browsers show English, 한국어 문장도 줄을 바꿔 보여 주고, \
             والعربية تُكتب من اليمين إلى اليسار, with emoji 😀🎉 too.</p>"
        );
    }
    html
}

/// A layout engine that always runs as beams.
fn beams() -> Layout {
    let mut layout = Layout::new(true);
    if let Some(router) = layout.router_mut() {
        router.force(Some(Mode::Beams));
    }
    layout
}

/// The best of a few layouts; with `fresh`, each with a new shaper.
fn time(
    dom: &Dom,
    styler: &Styler,
    layout: &mut Layout,
    fresh: Option<&Arc<FontDb>>,
) -> (f64, Page) {
    let mut best = f64::MAX;
    let mut last = None;
    for _ in 0..RUNS {
        if let Some(fonts) = fresh {
            layout.set_shaper(Arc::new(TextShaper::new(fonts.clone())));
        }
        let started = Instant::now();
        let (page, _) = layout.layout(dom, styler, VIEWPORT);
        best = best.min(started.elapsed().as_secs_f64() * 1e3);
        last = Some(page);
    }
    (best, last.expect("at least one run"))
}

fn main() {
    let (source, html) = match std::env::var("PRISM_PAGE") {
        Ok(path) => match std::fs::read_to_string(&path) {
            Ok(html) => (path, html),
            Err(e) => panic!("could not read PRISM_PAGE {path}: {e}"),
        },
        Err(_) => ("a made-up page in four scripts".to_owned(), made_up_page()),
    };
    let started = Instant::now();
    let fonts = Arc::new(FontDb::system());
    let scan_ms = started.elapsed().as_secs_f64() * 1e3;

    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(VIEWPORT[0], VIEWPORT[1]);
    styler.style_page(&mut dom);

    let shaper = Arc::new(TextShaper::new(fonts.clone()));
    let mut layouts = [Layout::new(false), beams(), Layout::new(true)];
    for layout in &mut layouts {
        layout.set_shaper(shaper.clone());
    }
    let [one, forced, auto] = &mut layouts;
    // The first layout reads the font files it needs; time it on its own.
    let started = Instant::now();
    one.layout(&dom, &styler, VIEWPORT);
    let first_ms = started.elapsed().as_secs_f64() * 1e3;
    let (one_ms, one_page) = time(&dom, &styler, one, None);
    let (beams_ms, beams_page) = time(&dom, &styler, forced, None);
    for _ in 0..WARM_UP {
        auto.layout(&dom, &styler, VIEWPORT);
    }
    let (auto_ms, auto_page) = time(&dom, &styler, auto, None);
    let picked = auto.layout(&dom, &styler, VIEWPORT).1.mode;
    let (kept, reused) = shaper.words();
    let (fresh_one_ms, _) = time(&dom, &styler, &mut Layout::new(false), Some(&fonts));
    let (fresh_beams_ms, _) = time(&dom, &styler, &mut beams(), Some(&fonts));
    for other in [&beams_page, &auto_page] {
        for (i, (a, b)) in one_page.out.iter().zip(&other.out).enumerate() {
            let same = |x: f32, y: f32| (x - y).abs() < 0.01 || (x.is_nan() && y.is_nan());
            assert!(
                same(a.page[0], b.page[0]) && same(a.page[1], b.page[1]) && same(a.w, b.w),
                "every way must put box {i} where one thread does"
            );
        }
    }

    println!("PRISM text: {source}, {} KB of HTML", html.len() / 1024);
    println!("font faces       {}, found in {scan_ms:.1} ms", fonts.len());
    println!("first layout     {first_ms:>8.2} ms, reading the fonts it needs");
    println!(
        "page             {:.0} px tall at {:.0} px wide",
        one_page.height(),
        VIEWPORT[0]
    );
    println!("words shaped     {kept}, used again {reused} times");
    println!("fresh one thread {fresh_one_ms:>8.2} ms");
    println!(
        "fresh beams      {fresh_beams_ms:>8.2} ms   {:.2}x",
        fresh_one_ms / fresh_beams_ms
    );
    println!("one thread       {one_ms:>8.2} ms");
    println!(
        "beams            {beams_ms:>8.2} ms   {:.2}x",
        one_ms / beams_ms
    );
    println!(
        "router picks     {auto_ms:>8.2} ms   {:.2}x   ran as {}",
        one_ms / auto_ms,
        picked.name()
    );
}
