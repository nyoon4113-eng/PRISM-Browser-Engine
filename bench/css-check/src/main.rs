// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Checks PRISM's computed styles against Chrome's on random pages.
//!
//! Three steps, because Chrome runs in Node and PRISM runs here:
//!
//! 1. `css-check cases <file> [count] [seed]` writes `count` pages
//!    (10,000 by default) from a fixed seed, one page to a line, after a
//!    first line that lists the properties to read (see `pages.rs`).
//! 2. `node bench/chrome/style.mjs <cases> <styles>` opens every page in
//!    headless Chrome and writes `getComputedStyle` for those properties
//!    on every element with an `id`, one page to a line.
//! 3. `css-check compare <cases> <styles>` styles every page with PRISM
//!    and compares each value with Chrome's. A page agrees when every
//!    value of every element matches, numbers to two decimal places.
//!
//! The compare step prints how many pages of each kind agree and which
//! properties differ most, writes the counts to the file `PRISM_SCORES`
//! names for the CI ratchet, and writes the smallest pages that differ to
//! `css-check-differences.txt`.
//!
//! `css-check prism <cases>` prints PRISM's values in Chrome's format.

mod pages;

use prism_css::{Sheet, Styler};
use prism_dom::{Dom, NodeKind};
use std::collections::BTreeMap;
use std::fmt::Write as _;

const VIEWPORT: [f32; 2] = [800.0, 600.0];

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
            for page in read(file).lines().skip(1) {
                println!("{}", prism(page).join("\t"));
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
    eprintln!("usage: css-check cases <file> [count] [seed]");
    eprintln!("       css-check compare <cases> <chrome styles>");
    eprintln!("       css-check prism <cases>");
    std::process::exit(2);
}

fn read(file: &str) -> String {
    std::fs::read_to_string(file).unwrap_or_else(|e| panic!("can't read {file}: {e}"))
}

/// The property list, then `count` pages, one to a line. Page `i` is of
/// kind `pages::KINDS[i % 5]`.
fn cases(count: usize, seed: u64) -> String {
    let mut rng = pages::Rng::new(seed);
    let mut out = pages::PROPS.join(" ") + "\n";
    for i in 0..count {
        out.push_str(&pages::page(&mut rng, i % pages::KINDS.len()));
        out.push('\n');
    }
    out
}

/// Each element with an `id`, in page order, as its values of
/// `pages::PROPS` joined by `|`, as PRISM computes them.
fn prism(page: &str) -> Vec<String> {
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
    dom.descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id").is_some())
        .map(|n| {
            let style = styler.style_of(&dom, n);
            pages::PROPS
                .iter()
                .map(|p| style.as_ref().and_then(|s| s.value(p)).unwrap_or_default())
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

/// A value with every number rounded to two decimal places, so 13.3333px
/// and 13.33px read the same.
fn norm(value: &str) -> String {
    let mut out = String::new();
    let mut num = String::new();
    let flush = |num: &mut String, out: &mut String| {
        if !num.is_empty() {
            match num.parse::<f64>() {
                Ok(n) => {
                    let _ = write!(out, "{}", (n * 100.0).round() / 100.0 + 0.0);
                }
                Err(_) => out.push_str(num),
            }
            num.clear();
        }
    };
    for c in value.trim().chars() {
        let starts = num.is_empty() && !out.ends_with(|p: char| p.is_ascii_alphanumeric());
        if c.is_ascii_digit() || c == '.' || (c == '-' && starts) {
            num.push(c);
        } else {
            flush(&mut num, &mut out);
            out.push(c);
        }
    }
    flush(&mut num, &mut out);
    out
}

/// A `font-family` value as a plain list of names. Quotes are dropped,
/// because the spec writes `Fira Sans` where Chrome writes `"Fira Sans"`,
/// and `serif` reads as `Times New Roman`, the font Chrome names for it.
fn families(value: &str) -> Vec<String> {
    let name = |n: &str| match n.trim().trim_matches('"') {
        "serif" => "Times New Roman".to_string(),
        n => n.to_string(),
    };
    value.split(',').map(name).collect()
}

/// The values of a page that differ from Chrome's, as (element, property,
/// PRISM's value, Chrome's value).
fn differences(ours: &[String], theirs: &str) -> Vec<(usize, usize, String, String)> {
    let theirs: Vec<&str> = theirs.split('\t').filter(|e| !e.is_empty()).collect();
    if ours.len() != theirs.len() {
        let counts = (ours.len().to_string(), theirs.len().to_string());
        return vec![(0, usize::MAX, counts.0, counts.1)];
    }
    let mut out = Vec::new();
    for (e, (a, b)) in ours.iter().zip(theirs).enumerate() {
        for (p, (x, y)) in a.split('|').zip(b.split('|')).enumerate() {
            let same = match pages::PROPS[p] {
                "font-family" => families(x) == families(y),
                _ => norm(x) == norm(y),
            };
            if !same {
                out.push((e, p, x.to_string(), y.to_string()));
            }
        }
    }
    out
}

fn compare(cases: &str, chrome: &str) {
    // Panics count as differences; keep their messages out of the table.
    std::panic::set_hook(Box::new(|_| {}));
    let n = pages::KINDS.len();
    let (mut agree, mut total) = (vec![0u32; n], vec![0u32; n]);
    let (mut values, mut values_agree) = (0u32, 0u32);
    let mut by_prop: BTreeMap<&str, (u32, String)> = BTreeMap::new();
    let mut differing = Vec::new();
    for (i, (page, theirs)) in cases.lines().skip(1).zip(chrome.lines()).enumerate() {
        let kind = i % n;
        total[kind] += 1;
        let found = match std::panic::catch_unwind(|| prism(page)) {
            Ok(ours) => {
                let found = differences(&ours, theirs);
                let all = ours.len() * pages::PROPS.len();
                values += all as u32;
                values_agree += (all - found.len().min(all)) as u32;
                found
            }
            Err(_) => vec![(0, usize::MAX, "PRISM panicked".into(), String::new())],
        };
        for (_, p, ours, theirs) in &found {
            if let Some(name) = pages::PROPS.get(*p) {
                let slot = by_prop.entry(name).or_default();
                slot.0 += 1;
                if slot.1.is_empty() {
                    slot.1 = format!("{ours} (Chrome {theirs})");
                }
            }
        }
        match found.is_empty() {
            true => agree[kind] += 1,
            false => differing.push((page.len(), i, found)),
        }
    }
    println!("PRISM's computed styles against Chrome's, page by page");
    for (k, kind) in pages::KINDS.iter().enumerate() {
        let pct = 100.0 * agree[k] as f64 / total[k].max(1) as f64;
        println!(
            "{kind:<11} {:>6} of {:>6} agree ({pct:.1}%)",
            agree[k], total[k]
        );
    }
    let (a, t) = (agree.iter().sum::<u32>(), total.iter().sum::<u32>());
    let pct = |a: u32, t: u32| 100.0 * a as f64 / t.max(1) as f64;
    println!("all         {a:>6} of {t:>6} agree ({:.1}%)", pct(a, t));
    println!(
        "values {values_agree} of {values} agree ({:.2}%)",
        pct(values_agree, values)
    );
    let mut worst: Vec<_> = by_prop.iter().collect();
    worst.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
    println!("Properties that differ most, with an example:");
    for (name, (count, example)) in worst.iter().take(12) {
        println!("  {name:<22} {count:>6}  {example}");
    }
    let mut scores = format!(
        "csscheck.agree {a}\ncsscheck.props.agree {values_agree}\ninfo csscheck.cases {t}\n"
    );
    for (k, kind) in pages::KINDS.iter().enumerate() {
        let _ = writeln!(scores, "csscheck.{kind}.agree {}", agree[k]);
    }
    record(&scores);
    differing.sort();
    let mut report = String::new();
    for (_, i, found) in differing.iter().take(KEEP) {
        let page = cases.lines().nth(i + 1).unwrap_or_default();
        let _ = writeln!(report, "page {i}: {page}");
        for (e, p, ours, theirs) in found {
            let name = pages::PROPS.get(*p).copied().unwrap_or("elements");
            let _ = writeln!(report, "  e{} {name}: {ours} (Chrome {theirs})", e + 1);
        }
        report.push('\n');
    }
    std::fs::write("css-check-differences.txt", report).expect("room for the report");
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
    fn every_page_styles_every_element() {
        for page in cases(200, 3).lines().skip(1) {
            let ids = page.matches(" id=e").count();
            let ours = prism(page);
            assert_eq!(ours.len(), ids, "{page}");
            assert!(
                ours.iter()
                    .all(|e| e.split('|').count() == pages::PROPS.len())
            );
        }
    }

    #[test]
    fn numbers_compare_to_two_places() {
        assert_eq!(norm("13.3333px"), norm("13.33px"));
        assert_eq!(norm("rgb(0, 0, 0)"), "rgb(0, 0, 0)");
        assert_eq!(norm("-0.5px"), "-0.5px");
        assert_ne!(norm("13.4px"), norm("13.33px"));
    }

    #[test]
    fn a_value_that_differs_is_found() {
        let ours = vec!["block|red".to_string()];
        assert!(differences(&ours, "block|red").is_empty());
        assert_eq!(differences(&ours, "inline|red").len(), 1);
        assert_eq!(differences(&ours, "").len(), 1);
    }
}
