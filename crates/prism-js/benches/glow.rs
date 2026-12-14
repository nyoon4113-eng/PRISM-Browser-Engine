// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Gate G4, the Glow half: times the benchmark scripts in `benches/js`
//! with Rainbow typing on and off, and with Light Trail off and in summary
//! mode. Run it with `cargo bench -p prism-js --bench glow`.
//! The comparison with Boa and QuickJS lives in `bench/js-compare`.

use prism_js::{BufferHost, Engine, Options, TrailLevel};
use std::time::{Duration, Instant};

/// Each script and the value its last line must give.
const SCRIPTS: &[(&str, &str, &str)] = &[
    ("fib(30)", include_str!("js/fib.js"), "832040"),
    ("loops", include_str!("js/loops.js"), "49999995000000"),
    ("strings", include_str!("js/strings.js"), "2577772"),
    ("properties", include_str!("js/props.js"), "996000000"),
];

/// The settings to compare, as (name, feedback, trail).
const SETTINGS: &[(&str, bool, TrailLevel)] = &[
    ("feedback on", true, TrailLevel::Off),
    ("feedback off", false, TrailLevel::Off),
    ("trail summary", true, TrailLevel::Summary),
];

/// Runs a script a few times and keeps the fastest run.
fn time(source: &str, expect: &str, feedback: bool, trail: TrailLevel) -> Duration {
    (0..5)
        .map(|_| {
            let opts = Options {
                feedback,
                trail,
                ..Options::default()
            };
            let start = Instant::now();
            let mut vm = Engine::new(Box::new(BufferHost::default()), opts);
            let v = vm.run(source).expect("the benchmark runs");
            let took = start.elapsed();
            assert_eq!(vm.display(v), expect, "wrong answer");
            took
        })
        .min()
        .expect("runs")
}

fn main() {
    let [a, b, c] = [SETTINGS[0].0, SETTINGS[1].0, SETTINGS[2].0];
    println!("{:<12}{a:>15}{b:>15}{c:>15}", "script");
    for (name, source, expect) in SCRIPTS {
        let ms: Vec<f64> = SETTINGS
            .iter()
            .map(|&(_, f, t)| time(source, expect, f, t).as_secs_f64() * 1000.0)
            .collect();
        println!(
            "{name:<12}{:>13.1}ms{:>13.1}ms{:>13.1}ms",
            ms[0], ms[1], ms[2]
        );
    }
    println!("(Light Trail is off in the first two columns.)");
}
