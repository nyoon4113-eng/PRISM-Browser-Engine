// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Runs the Web Platform Tests' layout checks for the layout modes PRISM
//! supports, and prints how many pass.
//!
//! Set `PRISM_WPT` to a checkout of github.com/web-platform-tests/wpt (CI
//! fetches only the folders in `FOLDERS`, `resources` and `fonts`). The
//! tests this runner reads call `checkLayout(selector)` from
//! `resources/check-layout-th.js`. That script finds the elements, reads
//! `data-expected-width`, `data-offset-x` and the like from each element,
//! its parent and everything inside it, and compares them with what the
//! browser laid out, to within one pixel. This runner does the same with
//! PRISM: one test per element the selector finds, passing when every
//! check on it passes.
//!
//! Files that need what PRISM does not do yet are skipped and counted:
//! those that change the page with script before checking (PRISM runs no
//! script yet) and those that use a feature in `UNSUPPORTED`.
//!
//! Set `PRISM_WPT_FAILS` too to print every failing check; give it part
//! of a path (like `flex-wrap`) to print only those files' failures.

use prism_css::{Sheet, Styler};
use prism_dom::{Dom, NodeId, NodeKind};
use prism_layout::{Layout, Page};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The test folders and the share of tests each must pass, in percent.
const FOLDERS: [(&str, f64); 7] = [
    ("css/CSS2/normal-flow", 65.0),
    ("css/css-align", 5.0),
    ("css/css-flexbox", 65.0),
    ("css/css-grid", 25.0),
    ("css/css-position", 35.0),
    ("css/css-sizing", 30.0),
    ("css/css-tables", 35.0),
];

/// Text that marks a test as needing a feature PRISM does not have yet:
/// vertical writing, masonry, subgrid, size containment, and script that
/// changes the page.
const UNSUPPORTED: [&str; 12] = [
    "writing-mode",
    "grid-lanes",
    "masonry",
    "subgrid",
    "contain-intrinsic",
    "contain:",
    ".style.",
    "classList",
    "setAttribute",
    "appendChild",
    "innerHTML",
    "removeChild",
];

const VIEWPORT: [f32; 2] = [800.0, 600.0];

fn main() {
    let Ok(root) = std::env::var("PRISM_WPT") else {
        println!("PRISM_WPT is not set: no Web Platform Tests to run.");
        return;
    };
    let root = PathBuf::from(root);
    let fails = std::env::var("PRISM_WPT_FAILS").ok();
    // Panics are counted as failures; keep their messages out of the table.
    std::panic::set_hook(Box::new(|_| {}));
    // Passed, run and skipped tests, per folder.
    let mut tallies: BTreeMap<&str, [u32; 3]> = BTreeMap::new();
    let mut low = Vec::new();
    println!("Web Platform Tests, layout checks (checkLayout)");
    println!(
        "{:<22} {:>11} {:>7} {:>8}",
        "folder", "tests", "pass", "skipped"
    );
    for (folder, floor) in FOLDERS {
        let mut files = Vec::new();
        collect(&root.join(folder), &mut files);
        let tally = tallies.entry(folder).or_default();
        for path in &files {
            let Ok(html) = std::fs::read_to_string(path) else {
                continue;
            };
            if !html.contains("checkLayout(") {
                continue;
            }
            if UNSUPPORTED.iter().any(|u| html.contains(u)) {
                tally[2] += 1;
                continue;
            }
            let show = fails
                .as_deref()
                .filter(|f| path.to_string_lossy().contains(f));
            let selectors = selectors(&html);
            let run = std::panic::catch_unwind(|| run_file(&root, path, &html, &selectors));
            let results = run.unwrap_or_else(|_| vec![vec!["layout panicked".into()]]);
            for failures in results {
                tally[1] += 1;
                if failures.is_empty() {
                    tally[0] += 1;
                } else if show.is_some() {
                    let name = path.strip_prefix(&root).unwrap_or(path).display();
                    println!("fail: {name}: {}", failures.join("; "));
                }
            }
        }
        let [pass, total, skipped] = *tally;
        let pct = 100.0 * pass as f64 / total.max(1) as f64;
        let short = folder.trim_start_matches("css/");
        println!(
            "{short:<22} {:>11} {pct:>6.1}% {skipped:>8}",
            format!("{pass}/{total}")
        );
        if pct < floor {
            low.push(format!("{short} ({pct:.1}% < {floor}%)"));
        }
    }
    let (pass, total) = tallies
        .values()
        .fold((0, 0), |(p, t), v| (p + v[0], t + v[1]));
    println!(
        "total: {pass} of {total} tests pass ({:.1}%)",
        100.0 * pass as f64 / total.max(1) as f64
    );
    let mut scores: Vec<(String, u32)> = tallies
        .iter()
        .map(|(folder, t)| {
            (
                format!("layout.{}.pass", folder.trim_start_matches("css/")),
                t[0],
            )
        })
        .collect();
    scores.push(("layout.wpt.pass".into(), pass));
    scores.push(("layout.wpt.tests".into(), total));
    record(&scores);
    if !low.is_empty() {
        println!("below the floor: {}", low.join(", "));
        std::process::exit(1);
    }
}

/// Adds `name value` lines to the file `PRISM_SCORES` names, if set, for
/// the CI ratchet (`bench/ratchet`).
fn record(scores: &[(String, u32)]) {
    let Some(path) = std::env::var_os("PRISM_SCORES").filter(|p| !p.is_empty()) else {
        return;
    };
    let lines: String = scores.iter().map(|(n, v)| format!("{n} {v}\n")).collect();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("a scores file");
    std::io::Write::write_all(&mut file, lines.as_bytes()).expect("room in the scores file");
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "support") {
                collect(&path, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| e == "html" || e == "htm" || e == "xht")
        {
            out.push(path);
        }
    }
}

/// The selectors given to `checkLayout('…')` in the page's script.
fn selectors(html: &str) -> Vec<String> {
    html.split("checkLayout(")
        .skip(1)
        .filter_map(|rest| {
            let rest = rest.trim_start();
            let quote = rest.chars().next().filter(|&c| c == '\'' || c == '"')?;
            let body = &rest[1..];
            Some(body[..body.find(quote)?].to_string())
        })
        .collect()
}

/// Lays out one test page and checks the elements its selectors find:
/// the failures for each one.
fn run_file(root: &Path, path: &Path, html: &str, selectors: &[String]) -> Vec<Vec<String>> {
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.set_viewport(VIEWPORT[0], VIEWPORT[1]);
    let sheets = sheets(root, path, &dom)
        .iter()
        .map(|text| Sheet::parse(text, VIEWPORT[0]))
        .collect();
    styler.style_with(&mut dom, sheets);
    let mut layout = Layout::new(false);
    layout.set_images(images(root, path, &dom));
    let (page, _) = layout.layout(&dom, &styler, VIEWPORT);
    let cx = Check {
        dom: &dom,
        styler: &styler,
        page: &page,
    };
    selectors
        .iter()
        .flat_map(|s| prism_css::select(&dom, s))
        .map(|node| {
            let mut failures = Vec::new();
            if let Some(parent) = dom.parent(node) {
                cx.check(parent, &mut failures);
            }
            for n in std::iter::once(node).chain(dom.descendants(node)) {
                cx.check(n, &mut failures);
            }
            failures
        })
        .collect()
}

/// The text of the page's `<style>` elements and linked style sheets, in
/// page order. Links to files that are not there are left out.
fn sheets(root: &Path, path: &Path, dom: &Dom) -> Vec<String> {
    let dir = path.parent().unwrap_or(root);
    let element = |n: NodeId, name: &str| dom.kind(n) == NodeKind::Element && dom.name(n) == name;
    dom.descendants(Dom::ROOT)
        .filter_map(|n| {
            if element(n, "style") {
                return Some(dom.children(n).map(|c| dom.name(c)).collect());
            }
            let link = element(n, "link")
                && dom
                    .attr(n, "rel")
                    .is_some_and(|r| r.eq_ignore_ascii_case("stylesheet"));
            let href = dom.attr(n, "href").filter(|_| link)?;
            let file = match href.strip_prefix('/') {
                Some(from_root) => root.join(from_root),
                None => dir.join(href),
            };
            std::fs::read_to_string(file).ok()
        })
        .collect()
}

/// The natural sizes of the page's `<img>` pictures, read from the
/// headers of the files they name (PNG, GIF, JPEG and SVG).
fn images(root: &Path, path: &Path, dom: &Dom) -> prism_layout::Images {
    let dir = path.parent().unwrap_or(root);
    dom.descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "img")
        .filter_map(|n| {
            let src = dom.attr(n, "src")?;
            let file = match src.strip_prefix('/') {
                Some(from_root) => root.join(from_root),
                None => dir.join(src),
            };
            Some((n, picture_size(&std::fs::read(file).ok()?)?))
        })
        .collect()
}

/// The width and height a picture file says it has.
fn picture_size(b: &[u8]) -> Option<[f32; 2]> {
    let be = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as f32);
    let be16 = |i: usize| Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?) as f32);
    let le16 = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as f32);
    if b.starts_with(b"\x89PNG") {
        return Some([be(16)?, be(20)?]);
    }
    if b.starts_with(b"GIF8") {
        return Some([le16(6)?, le16(8)?]);
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        // Walk the JPEG's segments to the frame header (SOF0 to SOF15,
        // leaving out DHT, JPG and DAC).
        let mut i = 2;
        while i + 9 < b.len() {
            let (marker, len) = (b[i + 1], be16(i + 2)? as usize);
            if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
                return Some([be16(i + 7)?, be16(i + 5)?]);
            }
            i += 2 + len;
        }
        return None;
    }
    // An SVG with a width and height on its root.
    let text = std::str::from_utf8(b).ok()?;
    let root = &text[text.find("<svg")?..];
    let root = &root[..root.find('>')?];
    let attr = |name: &str| {
        let at = root.find(&format!(" {name}=\""))? + name.len() + 3;
        root[at..]
            .split('"')
            .next()?
            .trim_end_matches("px")
            .parse::<f32>()
            .ok()
    };
    Some([attr("width")?, attr("height")?])
}

struct Check<'a> {
    dom: &'a Dom,
    styler: &'a Styler,
    page: &'a Page,
}

impl Check<'_> {
    /// Compares every `data-expected-*` and `data-offset-*` attribute on
    /// `node` with the layout, adding a line for each that differs.
    fn check(&self, node: NodeId, failures: &mut Vec<String>) {
        if self.dom.kind(node) != NodeKind::Element {
            return;
        }
        for (name, want) in self.dom.attrs(node) {
            let Some(what) = name
                .strip_prefix("data-expected-")
                .or_else(|| name.strip_prefix("data-").filter(|w| w.contains('-')))
            else {
                continue;
            };
            let got = match what {
                "display" | "padding-top" | "padding-right" | "padding-bottom" | "padding-left"
                | "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
                    let got = self.computed(node, what);
                    if got != want {
                        let tag = self.dom.name(node);
                        failures.push(format!("<{tag}> {what} {got} (want {want})"));
                    }
                    continue;
                }
                _ => match self.number(node, what) {
                    Some(got) => got,
                    None => continue,
                },
            };
            let Ok(want) = want.trim().parse::<f32>() else {
                continue;
            };
            if (got - want).abs() >= 1.0 {
                let tag = self.dom.name(node);
                failures.push(format!("<{tag}> {what} {got} (want {want})"));
            }
        }
    }

    /// A computed value as `getComputedStyle` gives it (lengths without
    /// their unit).
    fn computed(&self, node: NodeId, what: &str) -> String {
        if what == "display" {
            let style = self.styler.style_of(self.dom, node);
            return style.and_then(|s| s.value("display")).unwrap_or_default();
        }
        let Some(o) = self.page.out_of(node) else {
            return "0".into();
        };
        let side = ["top", "right", "bottom", "left"]
            .iter()
            .position(|s| what.ends_with(s))
            .unwrap_or(0);
        let v = if what.starts_with("padding") {
            o.padding[side]
        } else {
            o.margin[side]
        };
        // `check-layout-th.js` drops the "px".
        format!("{}", (v * 100.0).round() / 100.0)
    }

    /// One of the numbers `check-layout-th.js` reads from the DOM.
    fn number(&self, node: NodeId, what: &str) -> Option<f32> {
        let Some(o) = self.page.out_of(node) else {
            return Some(0.0);
        };
        let [x, y] = self.offset(node, o.page);
        let client = [
            o.w - o.border[1] - o.border[3],
            o.h - o.border[0] - o.border[2],
        ];
        Some(match what {
            "width" | "bounding-client-rect-width" => o.w,
            "height" | "bounding-client-rect-height" => o.h,
            "offset-x" => x,
            "offset-y" => y,
            "total-x" => x + o.border[3],
            "total-y" => y + o.border[0],
            "client-width" => client[0],
            "client-height" => client[1],
            "scroll-width" => self.scroll(node, 0).max(client[0]),
            "scroll-height" => self.scroll(node, 1).max(client[1]),
            _ => return None,
        })
    }

    /// `offsetLeft` and `offsetTop`: from the padding edge of the offset
    /// parent, or from the page when that is the body or there is none. A
    /// transformed ancestor counts as positioned, and is the only kind a
    /// fixed box can have, as in Chrome.
    fn offset(&self, node: NodeId, at: [f32; 2]) -> [f32; 2] {
        let value = |n, name| {
            self.styler
                .style_of(self.dom, n)
                .and_then(|s| s.value(name))
                .unwrap_or_default()
        };
        let own = value(node, "position");
        let transformed = |a| !matches!(value(a, "transform").as_str(), "none" | "");
        let parent = std::iter::successors(self.dom.parent(node), |&a| self.dom.parent(a))
            .filter(|&a| self.dom.kind(a) == NodeKind::Element)
            .find(|&a| {
                let name = self.dom.name(a);
                if own == "fixed" {
                    return transformed(a);
                }
                name == "body"
                    || value(a, "position") != "static"
                    || transformed(a)
                    || (own == "static" && matches!(name, "td" | "th" | "table"))
            });
        match parent.filter(|&p| self.dom.name(p) != "body") {
            Some(p) => match self.page.out_of(p) {
                Some(po) => [
                    at[0] - po.page[0] - po.border[3],
                    at[1] - po.page[1] - po.border[0],
                ],
                None => at,
            },
            None => at,
        }
    }

    /// How far the content of `node` reaches past its padding edge, along
    /// `axis`, plus the end padding: `scrollWidth` before the clamp.
    fn scroll(&self, node: NodeId, axis: usize) -> f32 {
        let Some(o) = self.page.out_of(node) else {
            return 0.0;
        };
        let start = o.page[axis] + o.border[if axis == 0 { 3 } else { 0 }];
        let end_pad = o.padding[if axis == 0 { 1 } else { 2 }];
        self.dom
            .descendants(node)
            .filter_map(|d| self.page.out_of(d))
            .map(|d| d.page[axis] + if axis == 0 { d.w } else { d.h } - start + end_pad)
            .fold(0.0, f32::max)
    }
}
