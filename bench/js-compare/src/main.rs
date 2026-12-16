// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Gate G4: runs the same scripts on PRISM JS (Glow), Boa, QuickJS and
//! V8 (through Node), checks that every engine gives the same answer, and
//! prints the times. V8 runs twice: with `--jitless`, which uses only its
//! Ignition interpreter (the fair match for Glow), and with its normal
//! compilers. Set `NODE` to pick the `node` program.

use prism_js::{BufferHost, Engine, Options, TrailLevel};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Each script and the value its last line must give.
const SCRIPTS: &[(&str, &str, &str)] = &[
    (
        "fib(30)",
        include_str!("../../../crates/prism-js/benches/js/fib.js"),
        "832040",
    ),
    (
        "loops",
        include_str!("../../../crates/prism-js/benches/js/loops.js"),
        "49999995000000",
    ),
    (
        "strings",
        include_str!("../../../crates/prism-js/benches/js/strings.js"),
        "2577772",
    ),
    (
        "properties",
        include_str!("../../../crates/prism-js/benches/js/props.js"),
        "996000000",
    ),
];

/// How many times each script runs; the fastest run counts.
const RUNS: usize = 3;

/// Runs `script` with one engine and returns the result as text.
type Runner = fn(&str) -> String;

/// Runs `script` and returns the result as text and how long it took.
type Timed = dyn Fn(&str) -> (String, Duration);

/// Node reads the script from standard input and times only the run, so
/// starting Node itself is not counted.
const NODE_TIMER: &str = "const src = require('fs').readFileSync(0, 'utf8');
const t = process.hrtime.bigint();
const v = require('vm').runInThisContext(src);
console.log(String(v));
console.log(Number(process.hrtime.bigint() - t));";

/// Runs `script` on V8 in a fresh Node process. Returns the result and
/// the time Node measured.
fn v8(source: &str, jitless: bool) -> (String, Duration) {
    let node = std::env::var("NODE").unwrap_or_else(|_| "node".into());
    let mut cmd = Command::new(node);
    if jitless {
        cmd.arg("--jitless");
    }
    let mut child = cmd
        .args(["--no-warnings", "-e", NODE_TIMER])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("Node starts (install it, or set NODE)");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(source.as_bytes())
        .expect("send the script");
    let out = child.wait_with_output().expect("Node runs the script");
    let text = String::from_utf8(out.stdout).expect("text");
    let (value, nanos) = text.trim().split_once('\n').expect("two lines");
    let nanos = nanos.parse().expect("nanoseconds");
    (value.into(), Duration::from_nanos(nanos))
}

/// Times an engine that runs inside this program.
fn local(run: Runner) -> impl Fn(&str) -> (String, Duration) {
    move |source| {
        let start = Instant::now();
        let got = run(source);
        (got, start.elapsed())
    }
}

fn glow(trail: TrailLevel) -> impl Fn(&str) -> (String, Duration) {
    move |source| {
        let start = Instant::now();
        let opts = Options {
            trail,
            ..Options::default()
        };
        let mut vm = Engine::new(Box::new(BufferHost::default()), opts);
        let v = vm.run(source).expect("PRISM runs the script");
        (vm.display(v), start.elapsed())
    }
}

fn boa(source: &str) -> String {
    use boa_engine::{Context, Source};
    let mut ctx = Context::default();
    let v = ctx
        .eval(Source::from_bytes(source))
        .expect("Boa runs the script");
    v.display().to_string()
}

fn quickjs(source: &str) -> String {
    use rquickjs::{Coerced, Context, Runtime};
    let rt = Runtime::new().expect("a QuickJS runtime");
    let ctx = Context::full(&rt).expect("a QuickJS context");
    ctx.with(|ctx| {
        let v: Coerced<String> = ctx.eval(source).expect("QuickJS runs the script");
        v.0
    })
}

fn time(run: &Timed, source: &str, expect: &str, engine: &str) -> f64 {
    (0..RUNS)
        .map(|_| {
            let (got, took) = run(source);
            assert_eq!(got, expect, "{engine} gave the wrong answer");
            took.as_secs_f64() * 1000.0
        })
        .fold(f64::INFINITY, f64::min)
}

fn main() {
    let (boa, quickjs) = (local(boa), local(quickjs));
    let jitless = |s: &str| v8(s, true);
    let jit = |s: &str| v8(s, false);
    let engines: [(&str, &Timed); 6] = [
        ("Glow", &glow(TrailLevel::Off)),
        ("Glow+trail", &glow(TrailLevel::Summary)),
        ("Boa", &boa),
        ("QuickJS", &quickjs),
        ("V8 jitless", &jitless),
        ("V8 JIT", &jit),
    ];
    print!("{:<12}", "script");
    for (name, _) in &engines {
        print!("{name:>12}");
    }
    println!("{:>9}{:>12}", "vs Boa", "vs jitless");
    for (name, source, expect) in SCRIPTS {
        let ms: Vec<f64> = engines
            .iter()
            .map(|(e, run)| time(*run, source, expect, e))
            .collect();
        print!("{name:<12}");
        for t in &ms {
            print!("{t:>10.1}ms");
        }
        println!("{:>8.2}x{:>11.2}x", ms[2] / ms[0], ms[4] / ms[0]);
    }
    println!("(Above 1x means Glow is faster: \"vs Boa\" is Boa's time over Glow's.)");
}
