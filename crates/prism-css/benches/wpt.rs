// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Runs the Web Platform Tests' CSS parsing checks for every property
//! PRISM supports, and prints how many pass.
//!
//! Set `PRISM_WPT` to a checkout of github.com/web-platform-tests/wpt (CI
//! fetches only its `css/*/parsing` folders). The tests are JavaScript,
//! but almost all of them are one-line calls like
//! `test_valid_value("width", "10px")`, so this runner reads those calls
//! and does what they ask:
//!
//! - `test_valid_value(property, value, serialized)`: the value is
//!   accepted and reads back as `serialized` (or as itself).
//! - `test_invalid_value(property, value)`: the value is refused.
//! - `test_computed_value(property, value, computed)`: on the test page's
//!   `#target` element, the value computes to `computed`.
//!
//! Calls that use JavaScript variables instead of plain strings are
//! counted as skipped.
//!
//! Set `PRISM_WPT_FAILS` too to print every check that fails.

use prism_css::{Declarations, Prop, Styler};
use prism_dom::{Dom, NodeKind};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Shorthands PRISM supports; their tests count too.
const SHORTHANDS: [&str; 19] = [
    "margin",
    "padding",
    "border-width",
    "border-style",
    "border-color",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border",
    "overflow",
    "inset",
    "flex",
    "flex-flow",
    "gap",
    "grid-row",
    "grid-column",
    "text-decoration",
    "font",
];

const KINDS: [&str; 3] = ["valid", "invalid", "computed"];

/// Passed and total checks, per kind.
#[derive(Default, Clone, Copy)]
struct Tally {
    pass: [u32; 3],
    total: [u32; 3],
    skipped: u32,
}

fn main() {
    let Ok(root) = std::env::var("PRISM_WPT") else {
        println!("PRISM_WPT is not set: no Web Platform Tests to run.");
        return;
    };
    let mut files = Vec::new();
    collect(&Path::new(&root).join("css"), &mut files);
    let names: Vec<&str> = Prop::ALL
        .iter()
        .map(|p| p.name())
        .chain(SHORTHANDS)
        .collect();
    let mut tallies: BTreeMap<&str, Tally> = BTreeMap::new();
    for path in &files {
        let file = path.file_name().and_then(|f| f.to_str()).unwrap_or("");
        for &name in &names {
            let Some(kind) = file
                .strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('-'))
                .and_then(|rest| KINDS.iter().position(|k| rest.starts_with(k)))
            else {
                continue;
            };
            // `border-top-valid.html` is not a `border` file: "top-valid"
            // does not start with a kind, so it was skipped above.
            let html = std::fs::read_to_string(path).unwrap_or_default();
            run_file(&html, name, kind, tallies.entry(name).or_default());
        }
    }

    println!(
        "Web Platform Tests, css/*/parsing, {} files read",
        files.len()
    );
    println!(
        "{:<20} {:>9} {:>9} {:>9} {:>7}  skipped",
        "property", "valid", "invalid", "computed", "all"
    );
    let mut sum = Tally::default();
    let mut weak = Vec::new();
    for (name, t) in &tallies {
        let cell = |k: usize| format!("{}/{}", t.pass[k], t.total[k]);
        let (pass, total) = (t.pass.iter().sum::<u32>(), t.total.iter().sum::<u32>());
        let pct = 100.0 * pass as f64 / total.max(1) as f64;
        println!(
            "{name:<20} {:>9} {:>9} {:>9} {pct:>6.0}%  {}",
            cell(0),
            cell(1),
            cell(2),
            t.skipped
        );
        if pct < 50.0 {
            weak.push(*name);
        }
        for k in 0..3 {
            sum.pass[k] += t.pass[k];
            sum.total[k] += t.total[k];
        }
        sum.skipped += t.skipped;
    }
    let (pass, total) = (sum.pass.iter().sum::<u32>(), sum.total.iter().sum::<u32>());
    println!(
        "total: {pass} of {total} checks pass ({:.1}%), {} skipped",
        100.0 * pass as f64 / total.max(1) as f64,
        sum.skipped
    );
    let missing: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| !tallies.contains_key(n))
        .collect();
    println!(
        "no test files for: {}",
        if missing.is_empty() {
            "-".into()
        } else {
            missing.join(", ")
        }
    );
    println!(
        "mostly failing (under 50%): {}",
        if weak.is_empty() {
            "-".into()
        } else {
            weak.join(", ")
        }
    );
    record(&[
        ("css.wpt.pass".into(), pass),
        ("css.wpt.checks".into(), total),
    ]);
    // PRISM must not claim a property whose tests mostly fail.
    if !weak.is_empty() {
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
            collect(&path, out);
        } else if path.parent().is_some_and(|p| p.ends_with("parsing"))
            && path.extension().is_some_and(|e| e == "html")
        {
            out.push(path);
        }
    }
}

/// Runs every call in one test file that is about `name`.
fn run_file(html: &str, name: &str, kind: usize, tally: &mut Tally) {
    let call = [
        "test_valid_value(",
        "test_invalid_value(",
        "test_computed_value(",
    ][kind];
    let mut rest = html;
    while let Some(at) = rest.find(call) {
        rest = &rest[at + call.len()..];
        let Some(args) = arguments(rest) else {
            tally.skipped += 1;
            continue;
        };
        let (Some(Arg::Str(prop)), Some(Arg::Str(value))) = (args.first(), args.get(1)) else {
            tally.skipped += 1;
            continue;
        };
        if prop != name {
            continue;
        }
        let want: Vec<String> = match args.get(2) {
            None => vec![value.clone()],
            Some(Arg::Str(s)) => vec![s.clone()],
            Some(Arg::List(list)) => list.clone(),
        };
        let ok = match kind {
            0 => want.contains(&declared(prop, value)),
            1 => declared(prop, value).is_empty(),
            _ => computed(html, prop, value).is_some_and(|got| want.contains(&got)),
        };
        tally.total[kind] += 1;
        tally.pass[kind] += u32::from(ok);
        if !ok && std::env::var_os("PRISM_WPT_FAILS").is_some() {
            println!("fail: {} {prop}: {value} (want {want:?})", KINDS[kind]);
        }
    }
}

fn declared(prop: &str, value: &str) -> String {
    Declarations::parse(&format!("{prop}: {value}")).value(prop)
}

/// The computed value on the test page's `#target`, with `value` set in
/// its `style` attribute.
fn computed(html: &str, prop: &str, value: &str) -> Option<String> {
    let mut dom = Dom::from_html(html);
    let target = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id") == Some("target"))?;
    let old = dom.attr(target, "style").unwrap_or("").to_owned();
    dom.set_attr(target, "style", &format!("{old}; {prop}: {value}"));
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    styler.style_of(&dom, target)?.value(prop)
}

enum Arg {
    Str(String),
    List(Vec<String>),
}

/// Reads a call's arguments up to its `)`: plain JavaScript strings, or
/// lists of them. `None` if any argument is something else.
fn arguments(text: &str) -> Option<Vec<Arg>> {
    let mut chars = text.chars().peekable();
    let mut args = Vec::new();
    loop {
        while chars.next_if(|c| c.is_whitespace() || *c == ',').is_some() {}
        match chars.peek()? {
            ')' => return Some(args),
            '[' => {
                chars.next();
                let mut list = Vec::new();
                loop {
                    while chars.next_if(|c| c.is_whitespace() || *c == ',').is_some() {}
                    if chars.next_if_eq(&']').is_some() {
                        break;
                    }
                    list.push(string(&mut chars)?);
                }
                args.push(Arg::List(list));
            }
            _ => args.push(Arg::Str(string(&mut chars)?)),
        }
    }
}

/// Reads one JavaScript string literal.
fn string(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<String> {
    let quote = chars.next().filter(|q| matches!(q, '"' | '\'' | '`'))?;
    let mut s = String::new();
    loop {
        match chars.next()? {
            c if c == quote => return Some(s),
            '$' if quote == '`' && chars.peek() == Some(&'{') => return None,
            '\\' => match chars.next()? {
                'n' => s.push('\n'),
                't' => s.push('\t'),
                'u' => {
                    let hex: String = (0..4).filter_map(|_| chars.next()).collect();
                    s.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                c => s.push(c),
            },
            c => s.push(c),
        }
    }
}
