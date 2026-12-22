// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Focus code: number-only functions compiled to plain machine calls must
//! give exactly Glow's results, fuel use, depth limit and Light Trail.

mod common;

use prism_js::{BufferHost, Options, TrailLevel, record, replay};

/// Runs `src` and returns what it printed (and how it ended) and how many
/// calls ran as Focus code.
fn run(src: &str, ray: bool, fuel: u64, max_depth: usize) -> (String, u64) {
    let opts = Options { ray, warm_up: 0, fuel, max_depth, ..Options::default() };
    let (mut vm, host) = common::engine(opts);
    let end = match vm.run(src) {
        Ok(_) => String::new(),
        Err(e) => format!("{e}\n"),
    };
    let out = host.out.borrow().clone() + &end;
    (out, vm.focus_runs())
}

const DEPTH: usize = 2000;

/// Focus makes machine code only on x86-64 Linux.
fn ran(runs: u64) -> bool {
    runs > 0 || !cfg!(all(feature = "jit", target_arch = "x86_64", target_os = "linux"))
}

/// Ray (and so Focus) on and off print the same; returns the output and
/// the Focus run count.
fn same(src: &str, fuel: u64, max_depth: usize) -> (String, u64) {
    let (glow, _) = run(src, false, fuel, max_depth);
    let (focus, runs) = run(src, true, fuel, max_depth);
    assert_eq!(
        focus, glow,
        "Focus changed the result of:\n{src}\n(fuel {fuel}, depth {max_depth})"
    );
    (focus, runs)
}

#[test]
fn number_functions_match_glow() {
    // (script, does Focus run it?)
    let cases = [
        ("function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2) } console.log(fib(20))", true),
        // Odd numbers: NaN, infinities and -0 come through untouched.
        (
            "function d(a, b) { return a / b } function m(a, b) { return a * b - a }
             console.log(d(1, 0), d(-1, 0), d(0, 0), 1 / d(-0, 1), m(1e308, 10), 1 / m(-0, 0))",
            true,
        ),
        // Every comparison with NaN is false, in both directions.
        (
            "function c(a, b) { if (a < b) return 1; if (a >= b) return 2; if (a > b) return 3; if (a <= b) return 4; return 5 }
             console.log(c(NaN, 1), c(1, NaN), c(1, 2), c(2, 1), c(2, 2))",
            true,
        ),
        (
            "function g(a, b) { return (a > b ? 1 : 0) + (a <= b ? 2 : 0) + (b > a ? 4 : 0) + (b >= a ? 8 : 0) }
             console.log(g(1, 2), g(2, 1), g(2, 2), g(NaN, 0), g(0, NaN))",
            true,
        ),
        ("function w(n) { let t = 0; while (t < n) t = t + 3; return t } console.log(w(100), w(-1), w(NaN))", true),
        ("function z(n) { let t = 0; for (;;) { if (t >= n) return t; t = t + 1 } } console.log(z(10))", true),
        ("function e(a, b) { return a === b ? 1 : a !== b ? 2 : 3 } console.log(e(NaN, NaN), e(0, -0), e(1, 2))", false),
        // A loop inside, counting up and down.
        (
            "function s(n) { let t = 0; for (let i = 0; i < n; i++) t = t + i; for (let j = n; j > 0; j--) t = t - 1; return t }
             console.log(s(1000), s(0), s(-5), s(2.5))",
            true,
        ),
        ("function f(n) { let a = n; a++; a--; a++; return a * 0.5 } console.log(f(1), f(-1.5))", true),
        // Calls to another number function.
        (
            "function sq(x) { return x * x } function h(n) { return n < 1 ? 0 : sq(n) + h(n - 1) } console.log(h(30))",
            true,
        ),
        // Two functions that call each other.
        ("function ev(n) { return n < 1 ? 1 : od(n - 1) } function od(n) { return n < 1 ? 0 : ev(n - 1) } console.log(ev(41), od(41))", false),
        // Arguments that are not numbers, and the wrong number of them.
        ("function f(a) { return a + 1 } console.log(f(1), f('x'), f(undefined), f(null), f(true))", true),
        ("function f(a, b) { return a + b } console.log(f(1), f(1, 2, 3), f(1, 2))", true),
        // A function that is not number-only stays in Glow.
        ("function f(a) { return a < 1 ? 'small' : a } console.log(f(0), f(5))", false),
        // `new` never runs as Focus code.
        ("function F(a) { return a + 1 } console.log(typeof new F(1), F(1))", true),
    ];
    for (src, focus) in cases {
        // Enough fuel for every case; a broken loop runs out instead of hanging.
        let (_, runs) = same(src, 10_000_000, DEPTH);
        if focus {
            assert!(ran(runs), "Focus never ran for:\n{src}");
        }
    }
}

#[test]
fn a_changed_global_function_is_noticed() {
    let src = "function k() { return 1 } function two() { return 2 } var g = k;
               function h(n) { return n < 1 ? 0 : g() + h(n - 1) }
               console.log(h(10)); g = two; console.log(h(10));
               function u(n) { return n < 1 ? 0 : k() + u(n - 1) }
               console.log(u(3)); k = function () { return 'a' }; console.log(u(3));
               g = 5; try { h(3) } catch (e) { console.log(e.name) }
               function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2) }
               console.log(fib(10)); const old = fib; fib = function (n) { return 100 }; console.log(old(10))";
    let (out, runs) = same(src, u64::MAX, DEPTH);
    assert_eq!(out, "10\n20\n3\naaa0\nTypeError\n55\n200\n");
    assert!(ran(runs));
}

#[test]
fn focus_spends_fuel_exactly_like_glow() {
    let fib = "function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2) } console.log(fib(15))";
    let sum = "function s(n) { let t = 0; for (let i = 0; i < n; i++) t = t + i; return t } console.log(s(100000))";
    let steps = "function w(n) { let t = 0; while (t < n) t = t + 3; for (let i = 0; i < n; i += 2) t = t - 1; for (;;) { if (t >= n) return t; t = t + 1 } }
                 console.log(w(100000))";
    for src in [fib, sum, steps] {
        for fuel in [0, 1, 2, 5, 100, 999, 1500, 5000, 10_000, 100_000, 120_000, 140_000, 200_000] {
            same(src, fuel, DEPTH);
        }
    }
}

#[test]
fn focus_stops_at_the_same_depth_as_glow() {
    let src = "function r(n) { return n < 1 ? 0 : r(n - 1) + 1 }
               const ns = [10, 40, 48, 49, 50, 51, 1990, 1997, 1998, 1999, 2000, 5000];
               for (let i = 0; i < ns.length; i++) {
                 try { console.log(r(ns[i])) } catch (e) { console.log(e.name, e.message) }
               }
               function deep(n) { return deep(n + 1) + 1 }
               try { deep(0) } catch (e) { console.log(e.name, e.stack.split('\\n').length) }
               console.log(r(5))";
    for depth in [DEPTH, 50, 3] {
        let (out, runs) = same(src, u64::MAX, depth);
        assert!(out.contains("RangeError"), "depth {depth}:\n{out}");
        // With room for only two frames every call gives up to Glow.
        assert!(depth < 50 || ran(runs), "depth {depth}");
    }
    // Running out of fuel deep inside gives Glow's error too.
    same(src, 3000, DEPTH);
}

#[test]
fn trails_record_and_replay_the_same() {
    let src = "function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2) } for (let k = 0; k < 15; k++) console.log(fib(k))";
    for warm_up in [0, 3, 100] {
        let opts = Options { trail: TrailLevel::Summary, warm_up, ..Options::default() };
        let (_, on) = record(src, Box::new(BufferHost::default()), opts.clone());
        let (_, off) = record(src, Box::new(BufferHost::default()), Options { ray: false, ..opts });
        assert_eq!(on, off, "warm_up {warm_up}");
        replay(src, &on).expect("replays");
    }
}
