// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The style pack against Stylo, on every saved page:
//!
//! 1. **Style a page:** both engines get the page and its sheets already
//!    read; the timed part is matching rules and computing every
//!    element's style, as in `bench/stylo-compare`. One thread against
//!    one thread, then each engine's own way of using every core.
//! 2. **Second page of the same site:** reading the sheets and styling,
//!    the first time and when the styler has read those sheets before.
//!    This one is PRISM before and after: Blitz makes a new Stylo
//!    document for each page.
//! 3. **One class changed:** PRISM styling the whole page again against
//!    restyling only what changed. Stylo also restyles only what changed;
//!    that path is not measured here.

use std::fmt::Write as _;
use std::time::Instant;

use prism_turbo::style::Style;
use prism_turbo::{Dom, NodeId, NodeKind, Sheet, html};

use crate::stylo;

const WIDTH: u32 = 1280;

/// The median of `rounds` runs of `run`, which gives its own time in
/// milliseconds, so it can set up each run without timing the setup.
fn median_of(rounds: usize, mut run: impl FnMut() -> f64) -> f64 {
    let mut times: Vec<f64> = (0..rounds.max(1)).map(|_| run()).collect();
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// The page's `<style>` sheets, read as `bench/stylo-compare` reads them.
fn sheets(dom: &Dom) -> Vec<Sheet> {
    dom.descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "style")
        .filter(|&n| dom.attr(n, "media").is_none_or(|m| m != "print"))
        .map(|n| {
            let text: String = dom.children(n).map(|c| dom.name(c)).collect();
            Sheet::parse(&text, WIDTH as f32)
        })
        .collect()
}

/// PRISM styling `html` with its sheets already read: the time, in
/// milliseconds, and the elements styled.
fn prism_once(style: &mut Style, html: &str) -> (f64, usize) {
    let mut dom = html::read(html);
    let sheets = sheets(&dom);
    let started = Instant::now();
    let report = style.styler_mut().style_with(&mut dom, sheets);
    (started.elapsed().as_secs_f64() * 1e3, report.styled)
}

pub fn section(pages: &[(String, String)], rounds: usize, out: &mut String) {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let _ = writeln!(
        out,
        "## Turbo meter: style pack vs Stylo ({cores} cores here)\n"
    );
    let _ = writeln!(
        out,
        "Median of {rounds} runs, in milliseconds, page and sheets already read. A speed-up above 1.0x means PRISM is faster.\n"
    );
    let _ = writeln!(
        out,
        "| Page | Stylo, one thread | PRISM, one thread | Speed-up | Stylo, parallel | PRISM, router picks | Speed-up | Elements styled, Stylo / PRISM |"
    );
    let _ = writeln!(out, "|---|---:|---:|---:|---:|---:|---:|---|");
    let mut one_thread = Style::one_thread();
    let mut routed = Style::new();
    let mut sums = [0.0; 4];
    for (name, text) in pages {
        let mut stylo_count = 0;
        let mut prism_count = 0;
        let a = median_of(rounds, || {
            let (ms, n) = stylo::style_once(text, WIDTH, false);
            stylo_count = n;
            ms
        });
        let b = median_of(rounds, || {
            let (ms, n) = prism_once(&mut one_thread, text);
            prism_count = n;
            ms
        });
        let c = median_of(rounds, || stylo::style_once(text, WIDTH, true).0);
        let d = median_of(rounds, || prism_once(&mut routed, text).0);
        let _ = writeln!(
            out,
            "| {name} | {a:.2} | {b:.2} | {:.2}x | {c:.2} | {d:.2} | {:.2}x | {stylo_count} / {prism_count} |",
            a / b,
            c / d
        );
        for (sum, ms) in sums.iter_mut().zip([a, b, c, d]) {
            *sum += ms;
        }
    }
    let [a, b, c, d] = sums;
    let _ = writeln!(
        out,
        "| **All {} pages** | {a:.2} | {b:.2} | **{:.2}x** | {c:.2} | {d:.2} | **{:.2}x** | |\n",
        pages.len(),
        a / b,
        c / d
    );
    let _ = writeln!(
        out,
        "Stylo skips elements inside `display: none`, so it styles fewer.\n"
    );

    // The second page of the same site.
    let (mut first, mut again) = (0.0, 0.0);
    for (_, text) in pages {
        first += median_of(rounds, || {
            let mut style = Style::one_thread();
            let mut dom = html::read(text);
            let started = Instant::now();
            style.style(&mut dom);
            started.elapsed().as_secs_f64() * 1e3
        });
        let mut style = Style::one_thread();
        style.style(&mut html::read(text));
        again += median_of(rounds, || {
            let mut dom = html::read(text);
            let started = Instant::now();
            style.style(&mut dom);
            started.elapsed().as_secs_f64() * 1e3
        });
    }
    let _ = writeln!(
        out,
        "### Read the sheets and style, all {} pages, one thread\n",
        pages.len()
    );
    let _ = writeln!(out, "| PRISM | ms | Speed-up |");
    let _ = writeln!(out, "|---|---:|---:|");
    let _ = writeln!(out, "| First page of a site | {first:.2} | 1.00x |");
    let _ = writeln!(
        out,
        "| Next page with the same CSS | {again:.2} | **{:.2}x** |\n",
        first / again
    );

    // One class changed, on the page with the most elements.
    let (name, text) = pages
        .iter()
        .max_by_key(|(_, t)| html::count(&html::read(t)).elements)
        .expect("at least one page");
    let mut style = Style::one_thread();
    let mut dom = html::read(text);
    style.style(&mut dom);
    let target = middle_classed(&dom);
    let class = dom.attr(target, "class").unwrap_or("").to_string();
    let full = median_of(rounds, || {
        let mut dom = html::read(text);
        dom.set_attr(target, "class", "");
        let started = Instant::now();
        style.style(&mut dom);
        started.elapsed().as_secs_f64() * 1e3
    });
    let mut restyled = 0;
    let mut on = false;
    let only = median_of(rounds, || {
        dom.take_changes();
        on = !on;
        dom.set_attr(target, "class", if on { "" } else { &class });
        let started = Instant::now();
        restyled = style.restyle(&mut dom).styled;
        started.elapsed().as_secs_f64() * 1e3
    });
    let _ = writeln!(
        out,
        "### One element's classes removed ({name}, a `{}` element)\n",
        dom.name(target)
    );
    let _ = writeln!(out, "| PRISM | ms | Elements styled | Speed-up |");
    let _ = writeln!(out, "|---|---:|---:|---:|");
    let _ = writeln!(
        out,
        "| Style the whole page again | {full:.3} | {} | 1.00x |",
        html::count(&dom).elements
    );
    let _ = writeln!(
        out,
        "| Restyle only what changed | {only:.3} | {restyled} | **{:.0}x** |",
        full / only
    );
}

/// The element with a `class` closest to the middle of the page.
fn middle_classed(dom: &Dom) -> NodeId {
    let classed: Vec<NodeId> = dom
        .descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "class").is_some())
        .collect();
    classed.get(classed.len() / 2).copied().unwrap_or(Dom::ROOT)
}
