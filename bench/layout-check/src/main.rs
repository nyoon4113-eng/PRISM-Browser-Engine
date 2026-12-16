// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Checks PRISM's layout against Chrome's on random pages of boxes.
//!
//! Three steps, because Chrome runs in Node and PRISM runs here:
//!
//! 1. `layout-check cases <file> [count] [seed]` writes `count` pages
//!    (10,000 by default) from a fixed seed, one page to a line. The
//!    pages are blocks, flex boxes, grids, tables and positioned boxes
//!    nested up to three deep (see `pages.rs`).
//! 2. `node bench/chrome/layout.mjs <cases> <rects>` opens every page in
//!    headless Chrome at 800 by 600 and writes the border box of every
//!    element with an `id`, one page to a line.
//! 3. `layout-check compare <cases> <rects>` lays out every page with
//!    PRISM and compares each box with Chrome's. A page agrees when every
//!    box's x, y, width and height are within one pixel of Chrome's, the
//!    same rule the Web Platform Tests' `checkLayout` uses.
//!
//! The compare step prints how many pages of each kind agree, writes the
//! count to the file `PRISM_SCORES` names for the CI ratchet, and writes
//! the smallest pages that differ to `layout-check-differences.txt`, each
//! with the boxes that differ, so a person can see the rule at fault.
//!
//! `layout-check prism <cases>` prints PRISM's boxes in Chrome's format,
//! to look at one page by hand.

mod pages;

use prism_css::{Sheet, Styler};
use prism_dom::{Dom, NodeKind};
use prism_layout::Layout;
use std::fmt::Write as _;

const VIEWPORT: [f32; 2] = [800.0, 600.0];

/// How many of the smallest differing pages of each kind to print.
const SHOW: usize = 4;

/// How many of the smallest differing pages to keep for a person to read.
const KEEP: usize = 40;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    match (arg(0), arg(1)) {
        (Some("cases"), Some(file)) => {
            let count = arg(2).and_then(|a| a.parse().ok()).unwrap_or(10_000);
            let seed = arg(3).and_then(|a| a.parse().ok()).unwrap_or(2026);
            std::fs::write(file, cases(count, seed)).expect("room for the cases");
        }
        (Some("prism"), Some(file)) => {
            for page in read(file).lines() {
                println!("{}", rects_line(&prism(page)));
            }
        }
        (Some("compare"), Some(file)) => match arg(2) {
            Some(chrome) => compare(&read(file), &read(chrome)),
            None => usage(),
        },
        _ => usage(),
    }
}

fn usage() {
    eprintln!("usage: layout-check cases <file> [count] [seed]");
    eprintln!("       layout-check compare <cases> <chrome rects>");
    eprintln!("       layout-check prism <cases>");
    std::process::exit(2);
}

fn read(file: &str) -> String {
    std::fs::read_to_string(file).unwrap_or_else(|e| panic!("can't read {file}: {e}"))
}

/// `count` pages, one to a line. Page `i` is of kind `pages::KINDS[i % 5]`.
fn cases(count: usize, seed: u64) -> String {
    let mut rng = pages::Rng::new(seed);
    let mut out = String::new();
    for i in 0..count {
        out.push_str(&pages::page(&mut rng, i % pages::KINDS.len()));
        out.push('\n');
    }
    out
}

/// The border box (x, y, width, height) of every element with an `id`,
/// in page order, as PRISM lays the page out. A box with no layout (like
/// `display: none`) is all zeros, as Chrome reports it.
fn prism(page: &str) -> Vec<[f32; 4]> {
    let mut dom = Dom::from_html(page);
    let mut styler = Styler::new(false);
    styler.set_viewport(VIEWPORT[0], VIEWPORT[1]);
    let sheets = dom
        .descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "style")
        .map(|n| dom.children(n).map(|c| dom.name(c)).collect::<String>())
        .map(|text| Sheet::parse(&text, VIEWPORT[0]))
        .collect();
    styler.style_with(&mut dom, sheets);
    let (laid, _) = Layout::new(false).layout(&dom, &styler, VIEWPORT);
    dom.descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id").is_some())
        .map(|n| laid.rect(n).unwrap_or_default())
        .collect()
}

fn rects_line(rects: &[[f32; 4]]) -> String {
    let mut line = String::new();
    for [x, y, w, h] in rects {
        let _ = write!(line, "{x:.2},{y:.2},{w:.2},{h:.2} ");
    }
    line.trim_end().to_string()
}

/// Reads one line of Chrome's boxes.
fn parse_rects(line: &str) -> Vec<[f32; 4]> {
    line.split_whitespace()
        .map(|r| {
            let mut v = [0.0; 4];
            for (slot, n) in v.iter_mut().zip(r.split(',')) {
                *slot = n.parse().unwrap_or(f32::NAN);
            }
            v
        })
        .collect()
}

/// The boxes of a page that differ from Chrome's by a pixel or more, as
/// lines a person can read.
fn differences(ours: &[[f32; 4]], theirs: &[[f32; 4]]) -> Vec<String> {
    if ours.len() != theirs.len() {
        return vec![format!("{} boxes, Chrome has {}", ours.len(), theirs.len())];
    }
    let names = ["x", "y", "width", "height"];
    let mut out = Vec::new();
    for (i, (a, b)) in ours.iter().zip(theirs).enumerate() {
        let wrong: Vec<String> = (0..4)
            .filter(|&k| (a[k] - b[k]).abs() >= 1.0 || b[k].is_nan())
            .map(|k| format!("{} {} (Chrome {})", names[k], a[k], b[k]))
            .collect();
        if !wrong.is_empty() {
            out.push(format!("b{}: {}", i + 1, wrong.join(", ")));
        }
    }
    out
}

fn compare(cases: &str, chrome: &str) {
    // Panics count as differences; keep their messages out of the table.
    std::panic::set_hook(Box::new(|_| {}));
    let mut agree = [0u32; pages::KINDS.len()];
    let mut total = [0u32; pages::KINDS.len()];
    let mut differing = Vec::new();
    for (i, (page, theirs)) in cases.lines().zip(chrome.lines()).enumerate() {
        let kind = i % pages::KINDS.len();
        total[kind] += 1;
        let ours = std::panic::catch_unwind(|| prism(page));
        let found = match &ours {
            Ok(ours) => differences(ours, &parse_rects(theirs)),
            Err(_) => vec!["PRISM's layout panicked".into()],
        };
        if found.is_empty() {
            agree[kind] += 1;
        } else {
            differing.push((page.len(), i, found));
        }
    }
    println!("PRISM's layout against Chrome's, page by page");
    for (k, kind) in pages::KINDS.iter().enumerate() {
        let pct = 100.0 * agree[k] as f64 / total[k].max(1) as f64;
        println!(
            "{kind:<10} {:>6} of {:>6} agree ({pct:.1}%)",
            agree[k], total[k]
        );
    }
    let (a, t) = (agree.iter().sum::<u32>(), total.iter().sum::<u32>());
    println!(
        "all        {a:>6} of {t:>6} agree ({:.1}%)",
        100.0 * a as f64 / t.max(1) as f64
    );
    let mut scores = format!("layoutcheck.agree {a}\nlayoutcheck.cases {t}\n");
    for (k, kind) in pages::KINDS.iter().enumerate() {
        let _ = writeln!(scores, "layoutcheck.{kind}.agree {}", agree[k]);
    }
    record(&scores);
    differing.sort();
    let mut report = String::new();
    for (_, i, found) in differing.iter().take(KEEP) {
        let page = cases.lines().nth(*i).unwrap_or_default();
        let _ = writeln!(report, "page {i}: {page}\n  {}\n", found.join("\n  "));
    }
    std::fs::write("layout-check-differences.txt", report).expect("room for the report");
    // The smallest few of each kind, in the log too, for anyone who cannot
    // download the file.
    for (k, kind) in pages::KINDS.iter().enumerate() {
        let few = differing.iter().filter(|d| d.1 % pages::KINDS.len() == k);
        for (_, i, found) in few.take(SHOW) {
            let page = cases.lines().nth(*i).unwrap_or_default();
            println!("{kind} page {i}: {page}\n  {}", found.join("\n  "));
        }
    }
}

/// Adds the scores to the file `PRISM_SCORES` names, if set.
fn record(scores: &str) {
    let Some(path) = std::env::var_os("PRISM_SCORES").filter(|p| !p.is_empty()) else {
        return;
    };
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("a scores file");
    std::io::Write::write_all(&mut file, scores.as_bytes()).expect("room in the scores file");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_makes_the_same_pages() {
        assert_eq!(cases(50, 7), cases(50, 7));
        assert_ne!(cases(50, 7), cases(50, 8));
    }

    #[test]
    fn every_page_lays_out_and_lists_its_boxes() {
        for page in cases(200, 3).lines() {
            let ids = page.matches(" id=b").count();
            assert_eq!(prism(page).len(), ids, "{page}");
        }
    }

    #[test]
    fn a_box_that_is_off_by_a_pixel_differs() {
        let ours = [[8.0, 8.0, 100.0, 50.0]];
        assert!(differences(&ours, &[[8.0, 8.0, 100.5, 50.0]]).is_empty());
        assert_eq!(differences(&ours, &[[8.0, 9.0, 100.0, 50.0]]).len(), 1);
        assert_eq!(differences(&ours, &[]).len(), 1);
    }

    #[test]
    fn chrome_lines_read_back() {
        let line = rects_line(&[[1.0, 2.5, 3.0, 4.0], [0.0; 4]]);
        assert_eq!(parse_rects(&line), vec![[1.0, 2.5, 3.0, 4.0], [0.0; 4]]);
    }
}
