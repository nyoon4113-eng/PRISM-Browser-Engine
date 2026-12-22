// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The turbo meter: how much faster each PRISM tech turbo pack is than
//! the code it replaces.
//!
//! `turbo-meter [pages folder] [rounds]` reads every `.html` file in the
//! folder (`../pages` by default) and times, for the HTML pack against
//! html5ever, the reader Servo and Blitz use:
//!
//! 1. **Read:** turning the page's text into a tree.
//! 2. **Read and hand over:** reading, then visiting every node and every
//!    byte of text, the way a host engine takes the tree in. PRISM hands
//!    out text borrowed from its tables; html5ever's tree is reached
//!    through shared pointers and run-time borrow checks.
//! 3. **All pages at once:** html5ever reads them one after another;
//!    PRISM's batch reader lets the Beam Router spread them over cores.
//!    PRISM on one core is shown too, so the two effects can be told
//!    apart.
//! 4. **Find what changed after one edit:** PRISM keeps a list of changed
//!    nodes; html5ever has none, so a host has to walk the whole tree.
//!
//! Then the style pack, against Stylo, the style engine of Firefox, Servo
//! and Blitz (see `style.rs`).
//!
//! Each time is the median of `rounds` runs (15 by default), after two
//! warm-up runs. Both readers run with scripts off. The meter also counts
//! the elements, text nodes and comments in both trees and says whether
//! they agree. The table goes to standard output and, in CI, to the job
//! summary.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use html5ever::tendril::TendrilSink;
use html5ever::tree_builder::TreeBuilderOpts;
use html5ever::{ParseOpts, parse_document};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use prism_turbo::html::{self, Batch, Counts};
use prism_turbo::{Dom, Mode};

mod style;
mod stylo;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args.first().map_or("../pages", String::as_str);
    let rounds: usize = args.get(1).and_then(|r| r.parse().ok()).unwrap_or(15);
    let pages = load(Path::new(folder));
    if pages.is_empty() {
        eprintln!("no .html files in {folder}");
        std::process::exit(1);
    }

    let mut out = String::new();
    let _ = writeln!(out, "## Turbo meter: HTML pack vs html5ever 0.40.1\n");
    let _ = writeln!(
        out,
        "Median of {rounds} runs, in milliseconds. A speed-up above 1.0x means PRISM is faster.\n"
    );
    let _ = writeln!(
        out,
        "| Page | KB | html5ever read | PRISM read | Speed-up | html5ever read + hand over | PRISM read + hand over | Speed-up | Same tree |"
    );
    let _ = writeln!(out, "|---|---:|---:|---:|---:|---:|---:|---:|---|");

    let (mut theirs_read, mut ours_read, mut theirs_all, mut ours_all) = (0.0, 0.0, 0.0, 0.0);
    let mut agree = 0;
    for (name, text) in &pages {
        let a = median(rounds, || {
            std::hint::black_box(their_tree(text));
        });
        let b = median(rounds, || {
            std::hint::black_box(html::read(text));
        });
        let c = median(rounds, || {
            std::hint::black_box(their_counts(&their_tree(text)));
        });
        let d = median(rounds, || {
            std::hint::black_box(html::count(&html::read(text)));
        });
        let theirs = their_counts(&their_tree(text));
        let ours = html::count(&html::read(text));
        let same = if theirs == ours {
            agree += 1;
            "yes".to_string()
        } else {
            format!("no: {}", differences(&theirs, &ours))
        };
        let _ = writeln!(
            out,
            "| {name} | {} | {a:.2} | {b:.2} | {:.2}x | {c:.2} | {d:.2} | {:.2}x | {same} |",
            text.len() / 1024,
            a / b,
            c / d,
        );
        (theirs_read, ours_read, theirs_all, ours_all) =
            (theirs_read + a, ours_read + b, theirs_all + c, ours_all + d);
    }
    let _ = writeln!(
        out,
        "| **All {} pages** | {} | {theirs_read:.2} | {ours_read:.2} | **{:.2}x** | {theirs_all:.2} | {ours_all:.2} | **{:.2}x** | {agree} of {} |\n",
        pages.len(),
        pages.iter().map(|(_, t)| t.len()).sum::<usize>() / 1024,
        theirs_read / ours_read,
        theirs_all / ours_all,
        pages.len(),
    );

    // All pages at once.
    let shared: Vec<Arc<str>> = pages.iter().map(|(_, t)| Arc::from(t.as_str())).collect();
    let mut batch = Batch::new();
    let html5ever = median(rounds, || {
        for page in &shared {
            std::hint::black_box(their_tree(page));
        }
    });
    batch.router_mut().force(Some(Mode::One));
    let one_core = median(rounds, || {
        std::hint::black_box(batch.read(&shared));
    });
    batch.router_mut().force(None);
    let mut modes = Vec::new();
    let routed = median(rounds, || {
        let (doms, mode) = batch.read(&shared);
        modes.push(mode);
        std::hint::black_box(doms);
    });
    let mode = modes.last().map_or("none", |m| m.name());
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let _ = writeln!(out, "### All pages at once ({cores} cores here)\n");
    let _ = writeln!(out, "| Reader | ms | Speed-up |");
    let _ = writeln!(out, "|---|---:|---:|");
    let _ = writeln!(
        out,
        "| html5ever, one after another | {html5ever:.2} | 1.00x |"
    );
    let _ = writeln!(
        out,
        "| PRISM, one core | {one_core:.2} | {:.2}x |",
        html5ever / one_core
    );
    let _ = writeln!(
        out,
        "| PRISM batch, Beam Router's choice (last run: {mode}) | {routed:.2} | **{:.2}x** |\n",
        html5ever / routed
    );

    // Finding what changed after one edit, on the page with the most
    // elements.
    let (big_name, big) = pages
        .iter()
        .max_by_key(|(_, t)| html::count(&html::read(t)).elements)
        .unwrap();
    let theirs_tree = their_tree(big);
    let walk_all = median(rounds, || {
        std::hint::black_box(their_counts(&theirs_tree));
    });
    let mut dom = html::read(big);
    let target = dom
        .descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == prism_turbo::NodeKind::Element)
        .nth(dom.node_count() / 3)
        .unwrap_or(Dom::ROOT);
    dom.take_changes();
    let mut flip = false;
    let change_list = median(rounds, || {
        flip = !flip;
        dom.set_attr(target, "class", if flip { "on" } else { "off" });
        std::hint::black_box(dom.take_changes());
    });
    let _ = writeln!(out, "### Find what changed after one edit ({big_name})\n");
    let _ = writeln!(out, "| Way | Microseconds | Speed-up |");
    let _ = writeln!(out, "|---|---:|---:|");
    let _ = writeln!(
        out,
        "| html5ever: walk the whole tree | {:.1} | 1.00x |",
        walk_all * 1000.0
    );
    let _ = writeln!(
        out,
        "| PRISM: edit, then read the change list | {:.1} | **{:.0}x** |",
        change_list * 1000.0,
        walk_all / change_list
    );

    out.push('\n');
    style::section(&pages, rounds, &mut out);

    print!("{out}");
    if let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY") {
        let _ = std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, out.as_bytes()));
    }
}

/// Every `.html` file in the folder, by name, with its text.
pub(crate) fn load(folder: &Path) -> Vec<(String, String)> {
    let mut pages: Vec<(String, String)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "html"))
        .filter_map(|p| {
            let name = p.file_stem()?.to_string_lossy().into_owned();
            Some((name, std::fs::read_to_string(&p).ok()?))
        })
        .collect();
    pages.sort();
    pages
}

/// The median time of `rounds` runs, in milliseconds, after two warm-ups.
pub(crate) fn median(rounds: usize, mut run: impl FnMut()) -> f64 {
    run();
    run();
    let mut times: Vec<f64> = (0..rounds.max(1))
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// html5ever's tree, with scripts off, as PRISM reads.
fn their_tree(html: &str) -> RcDom {
    let opts = ParseOpts {
        tree_builder: TreeBuilderOpts {
            scripting_enabled: false,
            ..TreeBuilderOpts::default()
        },
        ..ParseOpts::default()
    };
    parse_document(RcDom::default(), opts).one(html)
}

/// Visits every node of html5ever's tree, templates' contents included,
/// the way [`html::count`] does for PRISM's.
fn their_counts(dom: &RcDom) -> Counts {
    fn visit(node: &Handle, counts: &mut Counts) {
        match &node.data {
            NodeData::Element {
                template_contents, ..
            } => {
                counts.elements += 1;
                if let Some(content) = template_contents.borrow().as_ref() {
                    visit(content, counts);
                }
            }
            NodeData::Text { contents } => {
                counts.texts += 1;
                counts.text_bytes += contents.borrow().len() as u64;
            }
            NodeData::Comment { .. } => counts.comments += 1,
            _ => {}
        }
        for child in node.children.borrow().iter() {
            visit(child, counts);
        }
    }
    let mut counts = Counts::default();
    visit(&dom.document, &mut counts);
    counts
}

fn differences(theirs: &Counts, ours: &Counts) -> String {
    let mut parts = Vec::new();
    for (what, a, b) in [
        (
            "elements",
            u64::from(theirs.elements),
            u64::from(ours.elements),
        ),
        ("texts", u64::from(theirs.texts), u64::from(ours.texts)),
        (
            "comments",
            u64::from(theirs.comments),
            u64::from(ours.comments),
        ),
        ("text bytes", theirs.text_bytes, ours.text_bytes),
    ] {
        if a != b {
            parts.push(format!("{what} {a} vs {b}"));
        }
    }
    parts.join(", ")
}
