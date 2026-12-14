// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Gate G3: random programs. Each one must run without a panic or a hang,
//! give the same result with Light Trail and Rainbow typing on or off, and
//! replay exactly from its trail.
//!
//! `PRISM_FUZZ_COUNT` sets how many programs to run (CI runs 100,000), and
//! `PRISM_FUZZ_START` the first program number. Program `n` is always the
//! same, so a failure can be run again on its own.

use prism_js::{Options, TrailFile, TrailLevel, record, replay};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// A small, fast random number generator (xorshift64*).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

const VARS: &[&str] = &["a", "b", "c", "o", "arr", "s"];
const BINARY: &[&str] = &[
    "+", "-", "*", "/", "%", "**", "==", "!=", "===", "!==", "<", "<=", ">", ">=", "&&", "||",
    "??", "&", "|", "^", "<<", ">>", ">>>",
];
const ASSIGN: &[&str] = &[
    "=", "+=", "-=", "*=", "/=", "%=", "**=", "&=", "|=", "^=", "<<=", ">>=", ">>>=", "&&=", "||=",
    "??=",
];
const LITERALS: &[&str] = &[
    "0",
    "1",
    "-1",
    "2",
    "7",
    "0.5",
    "-0",
    "1e21",
    "NaN",
    "Infinity",
    "2147483647",
    "4294967296",
    "''",
    "'x'",
    "'12'",
    "' 3 '",
    "'abc'",
    "true",
    "false",
    "null",
    "undefined",
];
const METHODS: &[&str] = &[
    "Math.abs",
    "Math.floor",
    "Math.ceil",
    "Math.round",
    "Math.min",
    "Math.max",
    "Math.sqrt",
    "parseInt",
    "parseFloat",
    "Number",
    "String",
    "Boolean",
    "isNaN",
];
const STRING_METHODS: &[&str] = &["charAt", "indexOf", "slice"];
const ARRAY_METHODS: &[&str] = &["push", "pop", "indexOf"];

/// Builds one random program.
struct Gen {
    rng: Rng,
    out: String,
    funcs: usize,
}

impl Gen {
    fn expr(&mut self, depth: usize) -> String {
        if depth == 0 || self.rng.chance(25) {
            return if self.rng.chance(50) {
                self.rng.pick(LITERALS).to_string()
            } else {
                self.rng.pick(VARS).to_string()
            };
        }
        let d = depth - 1;
        match self.rng.below(16) {
            0..=2 => format!(
                "({} {} {})",
                self.expr(d),
                self.rng.pick(BINARY),
                self.expr(d)
            ),
            3 => format!(
                "{}({})",
                self.rng.pick(&["-", "+", "!", "~", "typeof "]),
                self.expr(d)
            ),
            4 => format!("({} ? {} : {})", self.expr(d), self.expr(d), self.expr(d)),
            5 => format!("{}({})", self.rng.pick(METHODS), self.args(d)),
            6 => format!(
                "String({}).{}({})",
                self.expr(d),
                self.rng.pick(STRING_METHODS),
                self.args(d)
            ),
            7 => format!("arr.{}({})", self.rng.pick(ARRAY_METHODS), self.args(d)),
            8 => format!("o.{}", self.rng.pick(&["x", "y", "z", "length"])),
            9 => format!("arr[{}]", self.expr(d)),
            10 => format!("`t${{{}}}u${{{}}}`", self.expr(d), self.expr(d)),
            11 if self.funcs > 0 => {
                let f = self.rng.below(self.funcs);
                format!("f{f}({})", self.args(d))
            }
            12 => format!("[{}]", self.args(d)),
            13 => format!("{{ x: {}, y: {} }}", self.expr(d), self.expr(d)),
            14 => format!(
                "((p) => p {} {})({})",
                self.rng.pick(BINARY),
                self.expr(d),
                self.expr(d)
            ),
            _ => format!(
                "({} {} {})",
                self.rng.pick(VARS),
                self.rng.pick(ASSIGN),
                self.expr(d)
            ),
        }
    }

    fn args(&mut self, depth: usize) -> String {
        let n = self.rng.below(3);
        (0..n)
            .map(|_| self.expr(depth))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn line(&mut self, indent: usize, text: &str) {
        self.out.push_str(&"  ".repeat(indent));
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn stmt(&mut self, indent: usize, depth: usize) {
        let e = self.expr(3);
        let (v, field, k) = (
            self.rng.pick(VARS),
            self.rng.pick(&["x", "y", "z", "w"]),
            self.rng.below(5),
        );
        let choice = if depth == 0 {
            self.rng.below(4)
        } else {
            self.rng.below(11)
        };
        match choice {
            0 => self.line(indent, &format!("console.log({e});")),
            1 => self.line(indent, &format!("{v} = {e};")),
            2 => self.line(indent, &format!("o.{field} = {e};")),
            3 => self.line(indent, &format!("arr[{k}] = {e};")),
            4 => {
                self.line(indent, &format!("if ({e}) {{"));
                self.body(indent + 1, depth - 1);
                self.line(indent, "} else {");
                self.body(indent + 1, depth - 1);
                self.line(indent, "}");
            }
            5 => {
                self.line(indent, &format!("for (let i = 0; i < {k}; i++) {{"));
                self.body(indent + 1, depth - 1);
                if self.rng.chance(30) {
                    let jump = self.rng.pick(&["break", "continue"]);
                    self.line(indent + 1, &format!("if ({e}) {jump};"));
                }
                self.line(indent, "}");
            }
            6 => {
                self.line(indent, "{ let k = 0;");
                self.line(indent, &format!("  while (k++ < {k}) {{"));
                self.body(indent + 2, depth - 1);
                self.line(indent, "  }");
                self.line(indent, "}");
            }
            7 => {
                self.line(indent, "try {");
                self.body(indent + 1, depth - 1);
                if self.rng.chance(50) {
                    self.line(indent + 1, &format!("throw {e};"));
                }
                self.line(indent, "} catch (err) {");
                self.line(indent + 1, "console.log('caught', typeof err);");
                self.line(indent, "} finally {");
                self.body(indent + 1, depth - 1);
                self.line(indent, "}");
            }
            8 => {
                let f = self.funcs;
                self.funcs += 1;
                self.line(indent, &format!("function f{f}(p, q) {{"));
                self.body(indent + 1, depth - 1);
                let r = self.expr(3);
                self.line(indent + 1, &format!("return {r};"));
                self.line(indent, "}");
            }
            9 => {
                // A closure that counts, kept in a variable.
                self.line(indent, &format!("{v} = ((n) => () => n += 1)({e});"));
            }
            _ => self.line(indent, &format!("{e};")),
        }
    }

    fn body(&mut self, indent: usize, depth: usize) {
        for _ in 0..1 + self.rng.below(3) {
            self.stmt(indent, depth);
        }
    }
}

/// Program number `n`. Function declarations are hoisted, so calling
/// `f3` before its line is fine; recursion is stopped by the fuel limit.
fn program(n: u64) -> String {
    let mut g = Gen {
        rng: Rng(n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
        out: String::new(),
        funcs: 0,
    };
    g.line(0, "var a = 1, b = 'two', c = null, s = 'str';");
    g.line(0, "let o = { x: 1, y: 'y' }, arr = [1, 2, 3];");
    for _ in 0..2 + g.rng.below(6) {
        g.stmt(0, 3);
    }
    g.line(0, "console.log(a, b, c, s, o, arr, Math.random());");
    g.out
}

fn limits(trail: TrailLevel, feedback: bool) -> Options {
    Options {
        seed: 42,
        feedback,
        trail,
        memory_limit: 16 << 20,
        fuel: 100_000,
        max_depth: 200,
    }
}

/// Runs a program and returns everything it did: output, then result.
fn outcome(source: &str, opts: Options) -> (String, TrailFile) {
    let (result, file) = record(source, opts);
    let result = match result {
        Ok(_) => "ok".to_string(),
        Err(e) => e.to_string(),
    };
    (format!("{}=> {result}", file.output), file)
}

fn check(n: u64) -> Result<(), String> {
    let src = program(n);
    let level = if n.is_multiple_of(2) {
        TrailLevel::Summary
    } else {
        TrailLevel::Full
    };
    let (first, file) = outcome(&src, limits(level, true));
    let (plain, _) = outcome(&src, limits(TrailLevel::Summary, false));
    if plain != first {
        return Err(format!(
            "Rainbow typing changed the result:\n{first}\n{plain}"
        ));
    }
    let saved = TrailFile::from_bytes(&file.to_bytes())?;
    if saved != file {
        return Err("the trail did not read back the same".into());
    }
    replay(&src, &saved, limits(TrailLevel::Off, true))
}

#[test]
fn random_programs_run_and_replay() {
    let env = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let (start, count) = (env("PRISM_FUZZ_START", 0), env("PRISM_FUZZ_COUNT", 1000));
    // Debug builds use big stack frames, so give the runs room.
    let worker = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(move || {
            let mut bad = Vec::new();
            for n in start..start + count {
                match catch_unwind(AssertUnwindSafe(|| check(n))) {
                    Ok(Ok(())) => {}
                    Ok(Err(why)) => bad.push(format!("program {n}: {why}")),
                    Err(_) => bad.push(format!("program {n}: PANIC\n{}", program(n))),
                }
            }
            bad
        });
    let bad = worker.expect("thread").join().expect("worker");
    println!("fuzz: {count} programs, {} problems", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(5)].join("\n\n"));
}

#[test]
fn programs_are_repeatable() {
    assert_eq!(program(7), program(7));
    assert_ne!(program(7), program(8));
}

/// Prints program `PRISM_FUZZ_START`, to look at a failure:
/// `cargo test --test fuzz show -- --ignored --nocapture`.
#[test]
#[ignore]
fn show() {
    let n = std::env::var("PRISM_FUZZ_START").map_or(0, |v| v.parse().expect("a number"));
    println!("{}", program(n));
}
