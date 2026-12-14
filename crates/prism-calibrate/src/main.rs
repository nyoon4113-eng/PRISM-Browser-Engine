// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Calibrate: tunes PRISM's Beam Router to the computer it runs on.
//!
//! ```text
//! prism-calibrate [--now] [page.html ...]
//! ```
//!
//! 1. Waits until the computer is plugged in and has been idle for five
//!    minutes, and stops the moment a key or the mouse is touched.
//!    `--now` starts at once and does not watch.
//! 2. Styles and lays out a fixed set of test pages built into the
//!    program, or the saved pages it is given. Nothing is downloaded.
//! 3. Times every kind of beam on each kind of core (P-cores, E-cores,
//!    and the GPU lane once it does work).
//! 4. Tries other router settings: beam size, merge size, how finely
//!    style and layout cut the tree, and how many groups they hand out.
//! 5. Keeps only real gains: new settings are saved to the router's
//!    settings file only if they are at least 5% faster when timed again
//!    side by side with the old ones.
//! 6. Runs every kind of job in each way the router can run it (one
//!    thread, SIMD, beams, SIMD in beams) and saves the timings, added to
//!    the ones saved before, so new engines pick well from their first job.

use prism_core::{Core, FIELDS, MIN_GAIN, Map, Mode, Policy, Router, Timings, power, search};
use prism_css::Styler;
use prism_dom::Dom;
use prism_layout::Layout;
use prism_text::{FontDb, TextShaper};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// How long the computer must sit untouched before Calibrate starts.
const IDLE_NEEDED: Duration = Duration::from_secs(5 * 60);
/// How often it looks while waiting.
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// Each page is styled and laid out this many times per setting (after
/// one run to warm up); the middle time counts.
const RUNS: usize = 5;
const VIEWPORT: [f32; 2] = [1280.0, 800.0];
/// Passes over the pages in each mode, and with the router picking, when
/// timing the modes.
const TEACH: usize = 3;

/// The built-in test pages: an article shaped like a long Wikipedia page,
/// and paragraphs in four scripts.
fn test_pages() -> Vec<(String, String)> {
    let mut article = String::from(
        "<!DOCTYPE html><html><head><style>\
         body { display: flex; font: 14px/1.6 sans-serif }\
         nav { width: 180px; flex: none } main { flex: 1; padding: 0 24px }\
         h2 { border-bottom: 1px solid #a2a9b1 } td { padding: 2px 6px }\
         .infobox { float: right; width: 260px; margin: 0 0 8px 16px }\
         .cards { display: grid; grid-template-columns: repeat(3, 1fr); gap: 8px }\
         </style></head><body><nav><ul>",
    );
    for i in 0..200 {
        article += &format!(r#"<li><a href="/wiki/Topic_{i}">Topic {i}</a></li>"#);
    }
    article += "</ul></nav><main><table class=infobox>";
    for r in 0..12 {
        article += &format!("<tr><th>Fact {r}</th><td>Value number {r}</td></tr>");
    }
    article += "</table>";
    for s in 0..40 {
        article += &format!("<h2>Section {s}</h2>");
        for p in 0..8 {
            article += &format!(
                "<p>Paragraph {p} of section {s} explains one idea at length, with \
                 <a href=\"#s{s}\">a link</a>, <b>some bold words</b> and a note.\
                 <sup>[{p}]</sup></p>"
            );
        }
        article += "<ul><li>One point</li><li>Another point</li></ul><div class=cards>";
        for c in 0..6 {
            article += &format!("<div>Card {c} of section {s}</div>");
        }
        article += "</div>";
    }
    article += "</main></body></html>";

    let mut scripts = String::from("<!DOCTYPE html><body style='font: 16px/1.5 sans-serif'>");
    for i in 0..300 {
        scripts += &format!(
            "<p>Paragraph {i}: browsers show English, 한국어 문장도 줄을 바꿔 보여 주고, \
             والعربية تُكتب من اليمين إلى اليسار, with emoji 😀🎉 too.</p>"
        );
    }
    vec![
        ("an article".to_owned(), article),
        ("text in four scripts".to_owned(), scripts),
    ]
}

/// The pages and the shaper every setting shares. Each setting styles
/// fresh copies of the pages, since a page keeps its styler's numbers.
struct Workload {
    pages: Vec<String>,
    shaper: Arc<TextShaper>,
}

impl Workload {
    /// Styles and lays out every page under `policy`; the sum of each
    /// page's middle time, in milliseconds.
    fn time(&mut self, policy: &Policy) -> f64 {
        let (mut styler, mut layout) = self.engines(policy);
        let mut total = 0.0;
        for html in &self.pages {
            let mut dom = Dom::from_html(html);
            let mut runs: Vec<f64> = (0..=RUNS)
                .map(|_| {
                    let started = Instant::now();
                    styler.style_page(&mut dom);
                    layout.layout(&dom, &styler, VIEWPORT);
                    started.elapsed().as_secs_f64() * 1e3
                })
                .skip(1)
                .collect();
            runs.sort_by(f64::total_cmp);
            total += runs[RUNS / 2];
        }
        total
    }

    fn engines(&self, policy: &Policy) -> (Styler, Layout) {
        let mut styler = Styler::with_policy(Some(*policy));
        styler.set_viewport(VIEWPORT[0], VIEWPORT[1]);
        let mut layout = Layout::with_policy(Some(*policy));
        layout.set_shaper(self.shaper.clone());
        (styler, layout)
    }

    /// Runs the pages under `policy` in each mode in turn, then with the
    /// routers picking, starting from the timings saved before; gives the
    /// timings after.
    fn teach(&mut self, policy: &Policy) -> Timings {
        let (mut styler, mut layout) = self.engines(policy);
        let mut timings = Timings::saved();
        for router in routers(&mut styler, &mut layout) {
            router.use_timings(&timings);
        }
        for mode in Mode::ALL.into_iter().map(Some).chain([None]) {
            for router in routers(&mut styler, &mut layout) {
                router.force(mode);
            }
            for _ in 0..TEACH {
                for html in &self.pages {
                    let mut dom = Dom::from_html(html);
                    styler.style_page(&mut dom);
                    layout.layout(&dom, &styler, VIEWPORT);
                }
            }
        }
        for router in routers(&mut styler, &mut layout) {
            router.timings(&mut timings);
        }
        timings
    }

    /// Runs every page once under `policy` and prints how long one item
    /// of each kind of beam took on each kind of core.
    fn show_beams(&mut self, policy: &Policy) {
        let (mut styler, mut layout) = self.engines(policy);
        let watch = |router: Option<&mut Router>| {
            let router = router.expect("calibrating runs beams");
            let names: Vec<_> = router.kinds().iter().map(|k| k.name).collect();
            let lanes: Vec<Core> = router.lanes().to_vec();
            (
                router.take_events().expect("events not taken yet"),
                names,
                lanes,
            )
        };
        let watched = [watch(styler.router_mut()), watch(layout.router_mut())];
        for html in &self.pages {
            let mut dom = Dom::from_html(html);
            styler.style_page(&mut dom);
            layout.layout(&dom, &styler, VIEWPORT);
        }
        // Per kind of beam and kind of core: beams, items, nanoseconds.
        let mut seen: Map<(&str, &str), (u64, u64, u64)> = Map::default();
        for (events, names, lanes) in &watched {
            for e in events.try_iter() {
                let Some(core) = lanes.get(usize::from(e.lane)) else {
                    continue; // skipped or delayed
                };
                let row = seen
                    .entry((names[e.kind as usize], core.class.name()))
                    .or_default();
                *row = (row.0 + 1, row.1 + u64::from(e.items), row.2 + e.dur_ns);
            }
        }
        let mut rows: Vec<_> = seen.into_iter().collect();
        rows.sort_by_key(|r| r.0);
        println!(
            "  {:<18} {:>5} {:>7} {:>12}",
            "beam", "core", "beams", "ns per item"
        );
        for ((kind, core), (beams, items, ns)) in rows {
            let per = ns as f64 / items.max(1) as f64;
            println!("  {kind:<18} {core:>5} {beams:>7} {per:>12.0}");
        }
    }
}

/// Plugged in (or no battery to tell), and untouched for `needed`.
fn ready(needed: Duration) -> bool {
    let p = power();
    p.plugged_in != Some(false) && p.idle.is_none_or(|idle| idle >= needed)
}

/// The routers of a styler and a layout engine made with a policy.
fn routers<'a>(styler: &'a mut Styler, layout: &'a mut Layout) -> [&'a mut Router; 2] {
    let missing = "calibrating runs beams";
    [
        styler.router_mut().expect(missing),
        layout.router_mut().expect(missing),
    ]
}

fn main() {
    let mut now = false;
    let mut files = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--now" => now = true,
            _ => files.push(arg),
        }
    }
    let pages = if files.is_empty() {
        test_pages()
    } else {
        files
            .into_iter()
            .map(|path| match std::fs::read_to_string(&path) {
                Ok(html) => (path, html),
                Err(e) => panic!("could not read {path}: {e}"),
            })
            .collect()
    };

    if !now {
        println!("Waiting until the computer is plugged in and has been idle for 5 minutes.");
        while !ready(IDLE_NEEDED) {
            sleep(CHECK_EVERY);
        }
    }
    let started = Instant::now();
    // Without --now, any key press or mouse move (the idle time falling
    // below the time Calibrate has run) or unplugging stops it.
    let mut keep_going = || now || ready(started.elapsed().saturating_sub(CHECK_EVERY));

    let names: Vec<&str> = pages.iter().map(|p| p.0.as_str()).collect();
    println!("Calibrate: {}", names.join(", "));
    let mut work = Workload {
        pages: pages.into_iter().map(|(_, html)| html).collect(),
        shaper: Arc::new(TextShaper::new(FontDb::shared())),
    };
    let start = Policy::saved();
    // The first pass reads the fonts the pages need; keep it out of the times.
    work.time(&start);
    println!("Beams with the current settings:");
    work.show_beams(&start);

    let out = search(start, &mut |p| work.time(p), &mut keep_going);
    println!("{} settings tried", out.tried);
    if out.stopped {
        println!("Stopped: the computer was used or unplugged. The settings stay as they were.");
        return;
    }
    let policy = if out.changed {
        println!("  {:<16} {:>10} {:>10}", "setting", "before", "after");
        for f in FIELDS.iter().filter(|f| f.tune.is_some()) {
            let (a, b) = ((f.get)(&start), (f.get)(&out.policy));
            println!("  {:<16} {a:>10} {b:>10}", f.name);
        }
        println!(
            "  {:<16} {:>7.2} ms {:>7.2} ms   {:.2}x faster",
            "time",
            out.before,
            out.after,
            out.before / out.after
        );
        println!("Beams with the new settings:");
        work.show_beams(&out.policy);
        match out.policy.save() {
            Ok(path) => println!("Saved to {}", path.display()),
            Err(e) => println!("Could not save the settings: {e}"),
        }
        out.policy
    } else {
        println!(
            "No setting was {:.0}% faster. The settings stay as they were ({:.2} ms).",
            MIN_GAIN * 100.0,
            out.before
        );
        start
    };

    println!("Timing each way to run each kind of job:");
    let timings = work.teach(&policy);
    println!(
        "  {:<16} {:<11} {:>10} {:>12}",
        "job", "ran as", "fixed us", "ns per item"
    );
    for (kind, mode, fit) in timings.iter() {
        let prior = if mode.beams() { policy.fork_ns } else { 0.0 };
        if let Some((fixed, per_item)) = fit.line(prior) {
            println!(
                "  {kind:<16} {:<11} {:>10.1} {per_item:>12.1}",
                mode.name(),
                fixed / 1e3
            );
        }
    }
    match timings.save() {
        Ok(path) => println!("Saved to {}", path.display()),
        Err(e) => println!("Could not save the timings: {e}"),
    }
}
