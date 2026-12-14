// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Gate G2: the official ECMAScript conformance tests (test262), for the
//! parts of the language PRISM JS supports so far.
//!
//! Run it with a test262 checkout:
//!
//! ```text
//! PRISM_TEST262=path/to/test262 cargo test -p prism-js --release --test test262 -- --ignored --nocapture
//! ```
//!
//! A test is skipped (and counted) when it needs a feature tag we don't
//! support, is strict-mode only, is a module or async test, needs a
//! harness file we can't load yet, or uses syntax the parser reports as
//! "not supported yet". Every other test must pass or is counted as a
//! failure. Set `PRISM_TEST262_SHOW=n` to print the first `n` failures.

use prism_js::{Engine, JsError, Options, StdHost};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

/// The folders under `test/` that cover the supported subset.
const DIRS: &[&str] = &[
    "language/asi",
    "language/block-scope",
    "language/comments",
    "language/expressions",
    "language/function-code",
    "language/identifier-resolution",
    "language/line-terminators",
    "language/literals",
    "language/punctuators",
    "language/statements",
    "language/types",
    "language/white-space",
    "built-ins/Math/abs",
    "built-ins/Math/ceil",
    "built-ins/Math/floor",
    "built-ins/Math/max",
    "built-ins/Math/min",
    "built-ins/Math/random",
    "built-ins/Math/round",
    "built-ins/Math/sqrt",
    "built-ins/parseInt",
    "built-ins/parseFloat",
    "built-ins/isNaN",
    "built-ins/isFinite",
    "built-ins/String/prototype/charAt",
    "built-ins/String/prototype/indexOf",
    "built-ins/String/prototype/slice",
    "built-ins/Array/prototype/push",
    "built-ins/Array/prototype/pop",
    "built-ins/Array/prototype/indexOf",
];

/// Feature tags inside the supported subset. A test with any other tag
/// is skipped.
const FEATURES: &[&str] = &[
    "arrow-function",
    "coalesce-expression",
    "const",
    "exponentiation",
    "globalThis",
    "let",
    "logical-assignment-operators",
    "numeric-separator-literal",
    "template",
    "u180e",
];

/// The pass count may not drop below this. Raise it when PRISM gets better.
const BASELINE: usize = 3180;

#[derive(Default)]
struct Meta {
    flags: Vec<String>,
    features: Vec<String>,
    includes: Vec<String>,
    /// For tests that must fail: the phase (parse or runtime) and the error.
    negative: Option<(String, String)>,
}

/// Reads the YAML front matter between `/*---` and `---*/`. Only the few
/// keys the runner needs, in the two list styles test262 uses.
fn meta(src: &str) -> Meta {
    let mut m = Meta::default();
    let Some(start) = src.find("/*---") else {
        return m;
    };
    let body = &src[start + 5..src[start..].find("---*/").map_or(src.len(), |e| start + e)];
    let mut key = "";
    for line in body.lines() {
        let t = line.trim();
        if let Some(item) = t.strip_prefix("- ") {
            match key {
                "flags" => m.flags.push(item.into()),
                "features" => m.features.push(item.into()),
                "includes" => m.includes.push(item.into()),
                _ => {}
            }
            continue;
        }
        let Some((k, v)) = t.split_once(':') else {
            continue;
        };
        let v = v.trim();
        if !line.starts_with(' ') {
            key = k;
        }
        let list = || {
            v.trim_matches(|c| c == '[' || c == ']')
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        };
        match (k, key) {
            ("flags", _) => m.flags = list(),
            ("features", _) => m.features = list(),
            ("includes", _) => m.includes = list(),
            ("phase", "negative") => m.negative.get_or_insert_default().0 = v.into(),
            ("type", "negative") => m.negative.get_or_insert_default().1 = v.into(),
            _ => {}
        }
    }
    m
}

enum Outcome {
    Pass,
    Fail(String),
    Skip(&'static str),
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.map(|e| e.expect("entry").path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|x| x == "js")
            && !p.to_string_lossy().contains("_FIXTURE")
        {
            out.push(p);
        }
    }
}

fn engine() -> Engine {
    let opts = Options {
        fuel: 50_000_000,
        memory_limit: 256 << 20,
        ..Options::default()
    };
    Engine::new(Box::new(StdHost), opts)
}

fn unsupported(e: &JsError) -> bool {
    matches!(e, JsError::Syntax(s) if s.message.contains("not supported"))
}

fn run_test(root: &Path, harness: &BTreeMap<String, Option<String>>, src: &str) -> Outcome {
    let m = meta(src);
    if let Some(f) = m.features.iter().find(|f| !FEATURES.contains(&f.as_str())) {
        let _ = f;
        return Outcome::Skip("feature tag");
    }
    if m.flags
        .iter()
        .any(|f| ["onlyStrict", "module", "async", "CanBlockIsTrue"].contains(&f.as_str()))
    {
        return Outcome::Skip("strict, module or async");
    }
    let mut vm = engine();
    if !m.flags.iter().any(|f| f == "raw") {
        for name in ["assert.js", "sta.js"]
            .iter()
            .map(|s| s.to_string())
            .chain(m.includes)
        {
            let text = harness
                .get(&name)
                .cloned()
                .unwrap_or_else(|| std::fs::read_to_string(root.join("harness").join(&name)).ok());
            match text {
                Some(t) if vm.run(&t).is_ok() => {}
                _ => return Outcome::Skip("harness file"),
            }
        }
    }
    let result = vm.run(src);
    match (&m.negative, result) {
        (_, Err(e)) if unsupported(&e) => Outcome::Skip("syntax not supported yet"),
        (None, Ok(_)) => Outcome::Pass,
        (None, Err(e)) => Outcome::Fail(e.to_string()),
        (Some((phase, _)), Err(JsError::Syntax(_))) if phase != "runtime" => Outcome::Pass,
        (Some((_, kind)), Err(JsError::Uncaught(text))) if text.starts_with(kind.as_str()) => {
            Outcome::Pass
        }
        (Some((phase, kind)), r) => Outcome::Fail(format!(
            "expected a {phase} {kind}, got {}",
            r.map_or_else(|e| e.to_string(), |_| "no error".into())
        )),
    }
}

#[test]
#[ignore = "needs a test262 checkout in PRISM_TEST262"]
fn test262() {
    let root = PathBuf::from(
        std::env::var("PRISM_TEST262").expect("set PRISM_TEST262 to a test262 checkout"),
    );
    let show: usize = std::env::var("PRISM_TEST262_SHOW")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    // The default harness files are read once.
    let mut harness = BTreeMap::new();
    for name in ["assert.js", "sta.js"] {
        let text = std::fs::read_to_string(root.join("harness").join(name)).expect("harness");
        harness.insert(name.to_string(), Some(text));
    }
    let (mut pass, mut fail, mut skips) = (0, Vec::new(), BTreeMap::<&str, usize>::new());
    for dir in DIRS {
        let mut list = Vec::new();
        files(&root.join("test").join(dir), &mut list);
        assert!(!list.is_empty(), "no tests in {dir}");
        let (p0, f0) = (pass, fail.len());
        for path in list {
            let src = std::fs::read_to_string(&path).expect("readable");
            let outcome = catch_unwind(AssertUnwindSafe(|| run_test(&root, &harness, &src)))
                .unwrap_or_else(|_| Outcome::Fail("PANIC".into()));
            match outcome {
                Outcome::Pass => pass += 1,
                Outcome::Fail(why) => fail.push((path, why)),
                Outcome::Skip(why) => *skips.entry(why).or_default() += 1,
            }
        }
        println!(
            "{dir:<40} pass {:>5}  fail {:>5}",
            pass - p0,
            fail.len() - f0
        );
    }
    for (path, why) in fail.iter().take(show) {
        println!(
            "FAIL {}: {}",
            path.strip_prefix(&root).unwrap_or(path).display(),
            why.lines().next().unwrap_or("")
        );
    }
    let skipped: usize = skips.values().sum();
    println!(
        "test262: {pass} passed, {} failed, {skipped} skipped {skips:?}",
        fail.len()
    );
    let panics = fail.iter().filter(|(_, w)| w == "PANIC").count();
    assert_eq!(panics, 0, "the engine panicked");
    assert!(
        pass >= BASELINE,
        "pass count fell below the baseline {BASELINE}"
    );
}
