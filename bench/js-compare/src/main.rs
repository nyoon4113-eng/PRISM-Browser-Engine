// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Gate G4: runs the same scripts on PRISM JS (Glow), Boa and QuickJS,
//! checks that all three give the same answer, and prints the times.
//! The goal for this stage is the first rung of the speed ladder: beat Boa.

use prism_js::{BufferHost, Engine, Options, TrailLevel};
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

fn glow(trail: TrailLevel) -> impl Fn(&str) -> String {
    move |source| {
        let opts = Options {
            trail,
            ..Options::default()
        };
        let mut vm = Engine::new(Box::new(BufferHost::default()), opts);
        let v = vm.run(source).expect("PRISM runs the script");
        vm.display(v)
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

fn time(run: &dyn Fn(&str) -> String, source: &str, expect: &str, engine: &str) -> Duration {
    (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            let got = run(source);
            let took = start.elapsed();
            assert_eq!(got, expect, "{engine} gave the wrong answer");
            took
        })
        .min()
        .expect("runs")
}

fn main() {
    let off = glow(TrailLevel::Off);
    let summary = glow(TrailLevel::Summary);
    let engines: [(&str, &dyn Fn(&str) -> String); 4] = [
        ("Glow", &off),
        ("Glow+trail", &summary),
        ("Boa", &(boa as Runner)),
        ("QuickJS", &(quickjs as Runner)),
    ];
    print!("{:<12}", "script");
    for (name, _) in &engines {
        print!("{name:>13}");
    }
    println!("{:>13}", "Glow vs Boa");
    for (name, source, expect) in SCRIPTS {
        let ms: Vec<f64> = engines
            .iter()
            .map(|(e, run)| time(*run, source, expect, e).as_secs_f64() * 1000.0)
            .collect();
        print!("{name:<12}");
        for t in &ms {
            print!("{t:>11.1}ms");
        }
        println!("{:>12.2}x", ms[2] / ms[0]);
    }
    println!("(Glow vs Boa above 1 means Glow is faster.)");
}
