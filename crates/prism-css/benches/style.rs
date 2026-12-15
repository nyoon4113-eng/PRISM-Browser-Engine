// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Styles a whole page on one thread and on beams, then edits 20 elements
//! and restyles only what changed.
//!
//! Set `PRISM_PAGE` to a saved HTML page (CI uses a Wikipedia article);
//! without it, a made-up article of similar shape is used.

use prism_core::{Mode, Policy, Timings};
use prism_css::{Report, Styler};
use prism_dom::{Dom, NodeId, NodeKind};
use std::time::Instant;

/// Each way of styling runs this many times; the fastest run counts.
const RUNS: usize = 5;

/// A made-up article with a small style sheet, about the size of a long
/// Wikipedia page.
fn made_up_page() -> String {
    let mut html = String::from(
        "<!DOCTYPE html><html><head><title>Article</title><style>\
         .nav-item { padding: 2px 4px } .nav-item a { color: #36c }\
         h2 { border-bottom: 1px solid #a2a9b1 } .mw-headline { font-weight: normal }\
         p a:not(.new) { color: #0645ad } sup.reference { font-size: 75% }\
         </style></head><body>",
    );
    for i in 0..200 {
        html += &format!(r#"<li class="nav-item"><a href="/wiki/Topic_{i}">Topic {i}</a></li>"#);
    }
    for s in 0..40 {
        html +=
            &format!(r#"<h2><span class="mw-headline" id="Section_{s}">Section {s}</span></h2>"#);
        for p in 0..8 {
            html += &format!(
                r##"<p>Paragraph {p} of section {s} explains one idea at length, with <a href="/wiki/Link_{s}_{p}" title="Link">a link</a> and a note.<sup class="reference"><a href="#cite-{p}">[{p}]</a></sup></p>"##
            );
        }
    }
    html + "</body></html>"
}

/// Styles a fresh copy of the page `RUNS` times; gives the fastest time
/// in milliseconds, the last report, and the last styled page.
fn time(html: &str, styler: &mut Styler) -> (f64, Report, Dom) {
    let mut best = f64::MAX;
    let mut last = None;
    for _ in 0..RUNS {
        let mut dom = Dom::from_html(html);
        let started = Instant::now();
        let report = styler.style_page(&mut dom);
        best = best.min(started.elapsed().as_secs_f64() * 1e3);
        last = Some((report, dom));
    }
    let (report, dom) = last.expect("at least one run");
    (best, report, dom)
}

fn main() {
    let (source, html) = match std::env::var("PRISM_PAGE") {
        Ok(path) => match std::fs::read_to_string(&path) {
            Ok(html) => (path, html),
            Err(e) => panic!("could not read PRISM_PAGE {path}: {e}"),
        },
        Err(_) => ("a made-up article".to_owned(), made_up_page()),
    };
    let (mut one, mut beams, mut auto) = (Styler::new(false), Styler::new(true), Styler::new(true));
    if let Some(router) = beams.router_mut() {
        router.force(Some(Mode::Beams));
    }
    let (one_ms, report, mut dom) = time(&html, &mut one);
    let (beams_ms, beams_report, beams_dom) = time(&html, &mut beams);
    // The router times each mode in its first passes; the timed passes
    // after that show what it settles on.
    time(&html, &mut auto);
    let before = auto
        .router_mut()
        .map(|r| r.mode_counts())
        .unwrap_or_default();
    let (auto_ms, _, auto_dom) = time(&html, &mut auto);
    let after = auto
        .router_mut()
        .map(|r| r.mode_counts())
        .unwrap_or_default();
    assert_eq!(report.styled, beams_report.styled);
    for n in dom.descendants(Dom::ROOT) {
        let want = one.style_of(&dom, n);
        assert_eq!(
            want,
            beams.style_of(&beams_dom, n),
            "beams must give the same styles"
        );
        assert_eq!(
            want,
            auto.style_of(&auto_dom, n),
            "every mode must give the same styles"
        );
    }

    // A new styler's first pass, with nothing timed yet and with the
    // timings the router saved.
    let mut learned = Timings::default();
    if let Some(router) = auto.router_mut() {
        router.timings(&mut learned);
    }
    let first = |timings: &Timings| {
        let mut styler = Styler::with_policy(Some(Policy::saved()));
        if let Some(router) = styler.router_mut() {
            router.use_timings(timings);
        }
        let mut dom = Dom::from_html(&html);
        let started = Instant::now();
        styler.style_page(&mut dom);
        started.elapsed().as_secs_f64() * 1e3
    };
    let first_cold = (0..RUNS)
        .map(|_| first(&Timings::default()))
        .fold(f64::MAX, f64::min);
    let first_saved = (0..RUNS).map(|_| first(&learned)).fold(f64::MAX, f64::min);

    let elements = report.styled;
    println!("PRISM style: {source}, {} KB of HTML", html.len() / 1024);
    println!("elements styled  {elements}");
    println!("one thread       {one_ms:>8.2} ms");
    println!(
        "beams            {beams_ms:>8.2} ms   {:.2}x",
        one_ms / beams_ms
    );
    let ran: Vec<String> = Mode::ALL
        .into_iter()
        .filter(|&m| after[m as usize] > before[m as usize])
        .map(|m| format!("{} {}", after[m as usize] - before[m as usize], m.name()))
        .collect();
    println!(
        "router picks     {auto_ms:>8.2} ms   {:.2}x   jobs ran as {}",
        one_ms / auto_ms,
        ran.join(", ")
    );
    println!("first pass of a new styler, nothing timed {first_cold:>8.2} ms");
    println!("first pass of a new styler, timings saved {first_saved:>8.2} ms");
    println!(
        "style sharing    {} of {elements} elements ({:.0}%) reused a sibling's style",
        report.shared,
        100.0 * report.shared as f64 / elements as f64
    );
    println!(
        "style records    {} distinct, for {elements} elements",
        report.records
    );

    // Change tracking: edit 20 elements' classes, as the memory benchmark
    // does, then restyle only what changed.
    dom.take_changes();
    let edited: Vec<NodeId> = dom
        .descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element)
        .step_by((elements / 20).max(1))
        .take(20)
        .collect();
    for &node in &edited {
        dom.set_attr(node, "class", "edited");
    }
    let started = Instant::now();
    let restyle = one.restyle(&mut dom);
    let restyle_ms = started.elapsed().as_secs_f64() * 1e3;
    println!(
        "after {} class edits, restyle touched {} elements ({} of them below the edits) \
         and changed {} styles, in {restyle_ms:.2} ms",
        edited.len(),
        restyle.styled,
        restyle.styled - edited.len(),
        restyle.changed
    );
    assert!(restyle.styled >= edited.len());

    // The restyled page must match the same page styled from scratch.
    let mut fresh = Dom::from_html(&html);
    let at: Vec<NodeId> = fresh
        .descendants(Dom::ROOT)
        .filter(|&n| fresh.kind(n) == NodeKind::Element)
        .step_by((elements / 20).max(1))
        .take(20)
        .collect();
    for &node in &at {
        fresh.set_attr(node, "class", "edited");
    }
    let mut check = Styler::new(false);
    check.style_page(&mut fresh);
    for (a, b) in dom.descendants(Dom::ROOT).zip(fresh.descendants(Dom::ROOT)) {
        assert_eq!(
            one.style_of(&dom, a),
            check.style_of(&fresh, b),
            "restyle must match"
        );
    }
}
