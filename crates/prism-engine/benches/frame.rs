// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the engine costs over wiring the stages by hand, the way the
//! viewer did before it used the engine. Both open the same page (read,
//! style, lay out, build the display list), then lay it out again at a new
//! width; each line is the best of 20 turns, the two taking turns going
//! first.
//! Then how fast scripts read layout through Refraction from a page they
//! do not change, and how long the page's own scripts take. Set
//! `PRISM_PAGE` to an HTML file to use it instead of a made-up page.

use prism_css::Styler;
use prism_dom::Dom;
use prism_engine::{Engine, Parts};
use prism_layout::{Layout, Shaper};
use prism_paint::DisplayList;
use prism_text::TextShaper;
use std::sync::Arc;
use std::time::Instant;

const RUNS: usize = 20;
const WIDE: [f32; 2] = [1280.0, 800.0];
const NARROW: [f32; 2] = [1000.0, 800.0];
/// Elements the Refraction page has, and how many times a script reads
/// each one's width.
const ELEMENTS: usize = 2000;
const READS: usize = 5;

fn made_up_page() -> String {
    let mut html = String::from("<!DOCTYPE html><body style='font: 16px/1.5 sans-serif'>");
    for i in 0..300 {
        html += &format!(
            "<div style='display: flex; gap: 8px'><p>Paragraph {i}, with a \
             <a href='#'>link</a> and <b>bold words</b>.</p><p>Beside it.</p></div>"
        );
    }
    html
}

fn ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1e3
}

/// The stages wired by hand, the way the viewer's loader did: a new page
/// replaces the one in `held`, and each pass's boxes are dropped once its
/// display list is built. Gives (open ms, new width ms, display list).
fn by_hand(
    html: &str,
    layout: &mut Layout,
    held: &mut Option<(Dom, Styler)>,
) -> (f64, f64, DisplayList) {
    let started = Instant::now();
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.set_viewport(WIDE[0], WIDE[1]);
    styler.style_page(&mut dom);
    let (page, _) = layout.layout(&dom, &styler, WIDE);
    let list = DisplayList::build(&dom, &page);
    drop(page);
    let (dom, styler) = held.insert((dom, styler));
    let open = ms(started);
    let started = Instant::now();
    styler.set_viewport(NARROW[0], NARROW[1]);
    styler.style_page(dom);
    let (page, _) = layout.layout(dom, styler, NARROW);
    DisplayList::build(dom, &page);
    drop(page);
    (open, ms(started), list)
}

/// The same through the engine.
fn through_engine(html: &str, engine: &mut Engine) -> (f64, f64, DisplayList) {
    let started = Instant::now();
    engine.resize(WIDE);
    engine.load(html);
    let list = engine.frame();
    let open = ms(started);
    let started = Instant::now();
    engine.resize(NARROW);
    engine.frame();
    (open, ms(started), list)
}

fn percent(engine: f64, hand: f64) -> String {
    format!("{:+.1}%", (engine / hand - 1.0) * 100.0)
}

fn main() {
    let (source, html) = match std::env::var("PRISM_PAGE") {
        Ok(path) => match std::fs::read_to_string(&path) {
            Ok(html) => (path, html),
            Err(e) => panic!("could not read PRISM_PAGE {path}: {e}"),
        },
        Err(_) => ("a made-up page".to_owned(), made_up_page()),
    };
    let shaper: Arc<dyn Shaper> = Arc::new(TextShaper::default());
    let mut layout = Layout::new(false);
    layout.set_shaper(shaper.clone());
    let parts = |script| Parts {
        shaper: shaper.clone(),
        beams: false,
        script,
    };
    let mut engine = Engine::new(parts(None), WIDE);

    // Both read the fonts they need once before the timed turns.
    let mut held = None;
    let hand_list = by_hand(&html, &mut layout, &mut held).2;
    let engine_list = through_engine(&html, &mut engine).2;
    assert!(
        hand_list.items == engine_list.items && hand_list.glyphs == engine_list.glyphs,
        "the engine must draw the page exactly as the stages wired by hand do"
    );
    let (mut hand, mut eng) = ([f64::MAX; 2], [f64::MAX; 2]);
    for turn in 0..RUNS {
        // Each goes first in half the turns, so neither gets a warmer start.
        for second in [false, true] {
            if (turn % 2 == 0) == second {
                let (open, width, _) = through_engine(&html, &mut engine);
                eng = [eng[0].min(open), eng[1].min(width)];
            } else {
                let (open, width, _) = by_hand(&html, &mut layout, &mut held);
                hand = [hand[0].min(open), hand[1].min(width)];
            }
        }
    }

    // Scripts that read layout from a page they do not change.
    let mut refract = String::from("<!DOCTYPE html><body>");
    for i in 0..ELEMENTS {
        refract += &format!("<div id=e{i} style='width: {}px'>{i}</div>", 100 + i % 50);
    }
    let mut js = Engine::new(parts(Some(prism_engine::glow())), WIDE);
    js.load(&refract);
    let started = Instant::now();
    js.frame();
    let pass = ms(started);
    let find = format!(
        "var els = []; for (let i = 0; i < {ELEMENTS}; i++) els.push(document.getElementById('e' + i));"
    );
    let started = Instant::now();
    js.run_script(&find).expect("the script runs");
    let finds = ms(started);
    let read = format!(
        "let sum = 0;
         for (let r = 0; r < {READS}; r++) for (let i = 0; i < els.length; i++) sum += els[i].offsetWidth;"
    );
    let started = Instant::now();
    js.run_script(&read).expect("the script runs");
    let reads = ms(started);
    js.resize(NARROW);
    let started = Instant::now();
    js.run_script("document.getElementById('e0').offsetWidth")
        .expect("the script runs");
    let after_resize = ms(started);

    // The page's own inline scripts: loading runs them, and lays the page
    // out only if they read layout.
    let started = Instant::now();
    engine.load(&html);
    let read_only = ms(started);
    let mut page_js = Engine::new(parts(Some(prism_engine::glow())), WIDE);
    let started = Instant::now();
    page_js.load(&html);
    let scripts = ms(started) - read_only;
    let console = page_js.take_console();

    println!("PRISM engine: {source}, {} KB of HTML", html.len() / 1024);
    println!("                  by hand     engine");
    let row = |name: &str, h: f64, e: f64| {
        println!("{name:<16} {h:>8.2} ms {e:>8.2} ms   {}", percent(e, h));
    };
    row("open the page", hand[0], eng[0]);
    row("new width", hand[1], eng[1]);
    println!(
        "getElementById   {ELEMENTS} in {finds:.2} ms, {:.0} ns each",
        finds * 1e6 / ELEMENTS as f64
    );
    let n = ELEMENTS * READS;
    println!(
        "layout reads     {n} in {reads:.2} ms, {:.0} ns each, from a page laid out once ({pass:.2} ms)",
        reads * 1e6 / n as f64
    );
    println!("first read after a resize {after_resize:.2} ms: it lays the page out again");
    println!(
        "page scripts     about {:.2} ms; {} console lines",
        scripts.max(0.0),
        console.len()
    );
}
