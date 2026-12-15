// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Runs every html5lib tree-construction test against PRISM's HTML reader
//! and prints how many pass, of all the tests and of those it can run.
//!
//! `prism-html5lib <folder of .dat files>`; CI passes the
//! `tree-construction` folder of github.com/html5lib/html5lib-tests at a
//! pinned commit. Set `PRISM_HTML5LIB_FAILS` to print each failing test's
//! page and both trees; give it part of a test's name (like `tests1.dat`)
//! to print only those. Set `PRISM_SCORES` to a file to add the scores to
//! it, one `name value` line each, for the CI ratchet.

use prism_dom::Dom;
use prism_html5lib::{Skip, Test, dump, parse};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

fn main() {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: prism-html5lib <folder of .dat files>");
        std::process::exit(2);
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", dir.display()))
        .map(|e| e.expect("a directory entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "dat"))
        .collect();
    files.sort();
    let fails = std::env::var("PRISM_HTML5LIB_FAILS").ok();
    // A panic counts as a failure; keep its message out of the table.
    std::panic::set_hook(Box::new(|_| {}));

    let (mut total, mut pass) = (0, 0);
    let mut skipped: BTreeMap<Skip, u32> = BTreeMap::new();
    for path in &files {
        let file = path.file_name().and_then(|f| f.to_str()).unwrap_or("?");
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("could not read {}: {e}", path.display()));
        for test in parse(file, &text) {
            total += 1;
            if let Some(why) = test.skip() {
                *skipped.entry(why).or_default() += 1;
                continue;
            }
            let ours = std::panic::catch_unwind(|| dump(&Dom::from_html(&test.data)))
                .unwrap_or_else(|_| "(the reader panicked)".to_owned());
            if ours == test.document {
                pass += 1;
            } else if fails.as_deref().is_some_and(|f| test.name.contains(f)) {
                show(&test, &ours);
            }
        }
    }

    let runnable = total - skipped.values().sum::<u32>();
    let pct = |n: u32, of: u32| 100.0 * n as f64 / of.max(1) as f64;
    println!(
        "html5lib tree-construction tests, {} files from {}",
        files.len(),
        dir.display()
    );
    println!(
        "pass             {pass} of {runnable} runnable ({:.1}%)",
        pct(pass, runnable)
    );
    println!(
        "pass of all      {pass} of {total} ({:.1}%)",
        pct(pass, total)
    );
    for (why, n) in &skipped {
        println!("can't run        {n:>5}  {}", why.name());
    }
    record(&[
        ("html5lib.pass", pass),
        ("html5lib.runnable", runnable),
        ("html5lib.total", total),
    ]);
}

fn show(test: &Test, ours: &str) {
    println!("fail: {}\n  page: {:?}", test.name, test.data);
    println!("  want:\n{}", indent(&test.document));
    println!("  got:\n{}", indent(ours));
}

fn indent(tree: &str) -> String {
    tree.lines()
        .map(|l| format!("    | {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Adds `name value` lines to the file `PRISM_SCORES` names, if set.
fn record(scores: &[(&str, u32)]) {
    let Some(path) = std::env::var_os("PRISM_SCORES").filter(|p| !p.is_empty()) else {
        return;
    };
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("a scores file");
    for (name, value) in scores {
        writeln!(file, "{name} {value}").expect("room in the scores file");
    }
}
