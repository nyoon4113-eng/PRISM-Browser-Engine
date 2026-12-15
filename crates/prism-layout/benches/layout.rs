// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Lays out a whole page on one thread, on beams, and in whichever of the
//! two the router picks once it has timed both, and checks that every way
//! puts each box in the same place. Then times a new engine's first pass,
//! with nothing timed yet and with the timings the router saved.
//!
//! Set `PRISM_PAGE` to a saved HTML page (CI uses a Wikipedia article);
//! without it, a made-up article of similar shape is used.

use prism_core::{Mode, Policy, Timings};
use prism_css::Styler;
use prism_dom::Dom;
use prism_layout::{Layout, Page, Report};
use std::time::Instant;

/// Each way of laying out runs this many times; the fastest run counts.
const RUNS: usize = 5;

/// Passes the router may spend timing each mode before the timed runs.
const WARM_UP: usize = 8;

const VIEWPORT: [f32; 2] = [1280.0, 800.0];

/// A made-up article: a sidebar of links, then sections of paragraphs,
/// lists and a table, about the size of a long Wikipedia page.
fn made_up_page() -> String {
    let mut html = String::from(
        "<!DOCTYPE html><html><head><style>\
         body { display: flex; font: 14px/1.6 sans-serif }\
         nav { width: 180px; flex: none } main { flex: 1; padding: 0 24px }\
         h2 { border-bottom: 1px solid #a2a9b1 } td { padding: 2px 6px }\
         .infobox { float: right; width: 260px; margin: 0 0 8px 16px }\
         </style></head><body><nav><ul>",
    );
    for i in 0..200 {
        html += &format!(r#"<li><a href="/wiki/Topic_{i}">Topic {i}</a></li>"#);
    }
    html += "</ul></nav><main><table class=infobox>";
    for r in 0..12 {
        html += &format!("<tr><th>Fact {r}</th><td>Value number {r}</td></tr>");
    }
    html += "</table>";
    for s in 0..40 {
        html += &format!("<h2>Section {s}</h2>");
        for p in 0..8 {
            html += &format!(
                r#"<p>Paragraph {p} of section {s} explains one idea at length, with <a href="/wiki/Link_{s}_{p}">a link</a>, <b>some bold words</b> and a note.<sup>[{p}]</sup></p>"#
            );
        }
        html += "<ul><li>One point</li><li>Another point</li></ul>";
    }
    html + "</main></body></html>"
}

/// Lays the page out `RUNS` times; gives the fastest time in
/// milliseconds and the last page and report.
fn time(dom: &Dom, styler: &Styler, layout: &mut Layout) -> (f64, Page, Report) {
    let mut best = f64::MAX;
    let mut last = None;
    for _ in 0..RUNS {
        let started = Instant::now();
        let result = layout.layout(dom, styler, VIEWPORT);
        best = best.min(started.elapsed().as_secs_f64() * 1e3);
        last = Some(result);
    }
    let (page, report) = last.expect("at least one run");
    (best, page, report)
}

fn main() {
    let (source, html) = match std::env::var("PRISM_PAGE") {
        Ok(path) => match std::fs::read_to_string(&path) {
            Ok(html) => (path, html),
            Err(e) => panic!("could not read PRISM_PAGE {path}: {e}"),
        },
        Err(_) => ("a made-up article".to_owned(), made_up_page()),
    };
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(VIEWPORT[0], VIEWPORT[1]);
    styler.style_page(&mut dom);

    let (one_ms, one, report) = time(&dom, &styler, &mut Layout::new(false));
    let mut forced = Layout::new(true);
    if let Some(router) = forced.router_mut() {
        router.force(Some(Mode::Beams));
    }
    let (beams_ms, beams, beams_report) = time(&dom, &styler, &mut forced);
    let mut auto = Layout::new(true);
    for _ in 0..WARM_UP {
        auto.layout(&dom, &styler, VIEWPORT);
    }
    let (auto_ms, picked, auto_report) = time(&dom, &styler, &mut auto);
    for other in [&beams, &picked] {
        assert_eq!(one.out.len(), other.out.len());
        for (i, (a, b)) in one.out.iter().zip(&other.out).enumerate() {
            let same = |x: f32, y: f32| (x - y).abs() < 0.01 || (x.is_nan() && y.is_nan());
            assert!(
                same(a.page[0], b.page[0])
                    && same(a.page[1], b.page[1])
                    && same(a.w, b.w)
                    && same(a.h, b.h),
                "every way must put box {i} where one thread does"
            );
        }
    }
    let mut learned = Timings::default();
    if let Some(router) = auto.router_mut() {
        router.timings(&mut learned);
    }
    let first = |timings: &Timings| {
        (0..RUNS)
            .map(|_| {
                let mut layout = Layout::with_policy(Some(Policy::saved()));
                if let Some(router) = layout.router_mut() {
                    router.use_timings(timings);
                }
                let started = Instant::now();
                layout.layout(&dom, &styler, VIEWPORT);
                started.elapsed().as_secs_f64() * 1e3
            })
            .fold(f64::MAX, f64::min)
    };
    let (first_cold, first_saved) = (first(&Timings::default()), first(&learned));

    println!("PRISM layout: {source}, {} KB of HTML", html.len() / 1024);
    println!(
        "boxes            {}, page {:.0} px tall at {:.0} px wide",
        report.boxes,
        one.height(),
        VIEWPORT[0]
    );
    println!("one thread       {one_ms:>8.2} ms");
    println!(
        "beams            {beams_ms:>8.2} ms   {:.2}x",
        one_ms / beams_ms
    );
    println!(
        "router picks     {auto_ms:>8.2} ms   {:.2}x   ran as {}",
        one_ms / auto_ms,
        auto_report.mode.name()
    );
    println!("first pass of a new engine, nothing timed {first_cold:>8.2} ms");
    println!("first pass of a new engine, timings saved {first_saved:>8.2} ms");
    println!(
        "jobs             {} boxes at the top on one thread, {} subtrees laid out whole",
        beams_report.top, beams_report.subtrees
    );
}
