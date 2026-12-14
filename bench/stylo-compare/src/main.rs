//! Styles one saved page with prism-css and with Stylo, and prints a table.
//!
//! Both engines get the page already parsed, with its `<style>` sheets
//! already read. The timed part is the same for both: sort the rules, then
//! match and compute the style of every element. Each time is the median of
//! several runs on a fresh copy of the page.
//!
//! Run it with `PRISM_PAGE=path/to/page.html cargo run --release`.

use blitz_dom::{DocumentConfig, StyleThreading};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};
use prism_core::Mode;
use prism_css::{Sheet, Styler};
use prism_dom::{Dom, NodeKind};
use std::time::Instant;

const RUNS: usize = 9;
const WIDTH: u32 = 1280;

/// The median time, in milliseconds, of `RUNS` runs of `run`. `prepare`
/// makes the input of each run and is not timed.
fn median<T, R>(mut prepare: impl FnMut() -> T, mut run: impl FnMut(&mut T) -> R) -> (f64, R) {
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..RUNS {
        let mut input = prepare();
        let started = Instant::now();
        let out = run(&mut input);
        times.push(started.elapsed().as_secs_f64() * 1e3);
        last = Some(out);
    }
    times.sort_by(f64::total_cmp);
    (times[RUNS / 2], last.expect("at least one run"))
}

/// The page's `<style>` sheets for the screen, as prism-css reads them.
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

/// PRISM on one thread, or with `Some` mode its router: forced to that
/// mode, or with `None` picking per job.
fn prism(html: &str, router: Option<Option<Mode>>) -> (f64, usize, usize) {
    let mut styler = Styler::new(router.is_some());
    if let (Some(force), Some(r)) = (router, styler.router_mut()) {
        r.force(force);
    }
    let (ms, report) = median(
        || {
            let dom = Dom::from_html(html);
            let sheets = sheets(&dom);
            (dom, sheets)
        },
        |(dom, sheets)| styler.style_with(dom, std::mem::take(sheets)),
    );
    (ms, report.styled, report.shared)
}

fn stylo(html: &str, threading: StyleThreading) -> (f64, usize) {
    let (ms, styled) = median(
        || {
            let config = DocumentConfig {
                viewport: Some(Viewport::new(WIDTH, 800, 1.0, ColorScheme::Light)),
                style_threading: threading,
                ..DocumentConfig::default()
            };
            HtmlDocument::from_html(html, config)
        },
        |doc| {
            doc.resolve_stylist(0.0);
            doc.tree()
                .iter()
                .filter(|(_, n)| n.is_element() && n.primary_styles().is_some())
                .count()
        },
    );
    (ms, styled)
}

fn main() {
    let path = std::env::var("PRISM_PAGE").expect("set PRISM_PAGE to a saved HTML page");
    let html = std::fs::read_to_string(&path).expect("could not read PRISM_PAGE");
    let (one, styled, shared) = prism(&html, None);
    let (beams, _, _) = prism(&html, Some(Some(Mode::Beams)));
    let (picked, _, _) = prism(&html, Some(None));
    let (seq, stylo_styled) = stylo(&html, StyleThreading::Sequential);
    let (par, _) = stylo(&html, StyleThreading::Parallel);
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());

    println!(
        "Style recalc on {path}, {} KB of HTML, {cores} cores",
        html.len() / 1024
    );
    println!("median of {RUNS} runs, page and sheets already parsed\n");
    println!(
        "{:<26}{:>10}{:>10}{:>12}",
        "engine", "ms", "elements", "us/element"
    );
    for (name, ms, n) in [
        ("Stylo, one thread", seq, stylo_styled),
        ("Stylo, parallel", par, stylo_styled),
        ("PRISM, one thread", one, styled),
        ("PRISM, beams", beams, styled),
        ("PRISM, router picks", picked, styled),
    ] {
        println!("{name:<26}{ms:>10.2}{n:>10}{:>12.2}", ms * 1e3 / n as f64);
    }
    println!(
        "\nPRISM style sharing: {shared} of {styled} elements ({:.0}%)",
        100.0 * shared as f64 / styled as f64
    );
    println!("Stylo skips elements inside display: none, so it styles fewer.");
}
