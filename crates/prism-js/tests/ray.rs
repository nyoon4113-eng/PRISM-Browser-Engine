// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Ray blocks: machine code for hot loops must give exactly Glow's
//! results, output, fuel use and Light Trail.

mod common;

use prism_js::{BufferHost, Engine, Options, TrailFile, TrailLevel, Value, record, replay};

/// Runs `src` and returns what it printed (and how it ended) and how many
/// times machine code ran (Ray blocks and Focus calls). `warm_up: 0` lets Ray compile every loop at once.
fn run(src: &str, ray: bool, fuel: u64) -> (String, u64) {
    run_warm(src, ray, fuel, 0)
}

/// `run` with a warm-up: Glow runs each function `warm_up` times first, so
/// its inline caches are filled when Ray compiles (as in real runs).
fn run_warm(src: &str, ray: bool, fuel: u64, warm_up: u32) -> (String, u64) {
    let opts = Options { ray, warm_up, fuel, ..Options::default() };
    let (mut vm, host) = common::engine(opts);
    let end = match vm.run(src) {
        Ok(_) => String::new(),
        Err(e) => format!("{e}\n"),
    };
    let out = host.out.borrow().clone() + &end;
    (out, vm.ray_runs() + vm.focus_runs())
}

/// Did Ray run? Ray makes machine code only on x86-64 Linux; elsewhere
/// every script runs in Glow, and these tests only check the output.
fn ran(runs: u64) -> bool {
    runs > 0 || !cfg!(all(feature = "jit", target_arch = "x86_64", target_os = "linux"))
}

/// Ray on and off print the same; returns the output.
fn same(src: &str) -> String {
    let (glow, _) = run(src, false, u64::MAX);
    let (ray, _) = run(src, true, u64::MAX);
    assert_eq!(ray, glow, "Ray changed the result of:\n{src}");
    ray
}

#[test]
fn every_corpus_script_gives_the_same_output_with_ray() {
    for (name, source, expected) in common::corpus() {
        let (ray, _) = run(&source, true, u64::MAX);
        assert_eq!(ray, expected, "{name}");
    }
}

#[test]
fn number_loops_run_as_machine_code() {
    let src = "let t = 0; for (let i = 0; i < 1000; i++) { t = t + i * 2 - 1; } console.log(t)";
    let (out, runs) = run(src, true, u64::MAX);
    assert_eq!(out, "998000\n");
    assert!(ran(runs), "Ray never ran");
}

#[test]
fn edge_numbers_match_node() {
    // Printed by Node 22.
    let cases = [
        ("let x = 0; for (let i = 0; i < 5; i++) x = x / 0 - x; console.log(x)", "NaN\n"),
        ("let x = 1; for (let i = 0; i < 2000; i++) x = x * 1.5; console.log(x)", "Infinity\n"),
        ("let x = -0; for (let i = 0; i < 3; i++) x = x * 1; console.log(1 / x)", "-Infinity\n"),
        ("let n = 0; for (let i = 0; i < NaN; i++) n++; console.log(n)", "0\n"),
        (
            "let n = 0; let a = NaN; for (let i = 0; i < 10; i++) if (a < i) n++; console.log(n)",
            "0\n",
        ),
        (
            "let n = 0; let a = NaN; for (let i = 0; i < 10; i++) if (!(a >= i)) n++; console.log(n)",
            "10\n",
        ),
        ("let s = 0; for (let i = 0.5; i < 4; i++) s += i; console.log(s)", "8\n"),
        ("let s = 0; for (let i = 10; i > 0; i--) s = s + i; console.log(s)", "55\n"),
        ("let n = 0; for (let i = 0; i <= 10; i += 2) n = n + 1; console.log(n)", "6\n"),
    ];
    for (src, want) in cases {
        assert_eq!(same(src), want, "{src}");
    }
}

#[test]
fn a_value_that_is_not_a_number_hands_back_to_glow() {
    // Halfway through, `x` becomes a string; Ray must leave before the
    // `+` and let Glow join strings from there.
    let src = "let x = 0; for (let i = 0; i < 6; i++) { if (i === 3) x = 'a'; x = x + 1; } console.log(x)";
    assert_eq!(same(src), "a111\n");
    // The loop counter itself stops being a number.
    let src = "let n = 0; for (var i = 0; i < 5; i++) { n = n + 1; if (i === 2) i = '3'; } console.log(n, i)";
    assert_eq!(same(src), "4 5\n");
}

#[test]
fn ray_spends_fuel_exactly_like_glow() {
    let src = "let t = 0; for (let i = 0; i < 1000000; i++) t = t + 1; console.log(t)";
    for fuel in [0, 1, 2, 3, 500, 999, 1000] {
        let (glow, _) = run(src, false, fuel);
        let (ray, _) = run(src, true, fuel);
        assert_eq!(ray, glow, "fuel {fuel}");
    }
    // Running out on every possible turn of a short loop, the last included.
    let short = "let t = 0; for (let i = 0; i < 12; i++) t = t + i; console.log(t)";
    for fuel in 0..30 {
        assert_eq!(run(short, true, fuel).0, run(short, false, fuel).0, "fuel {fuel}");
    }
}

#[test]
fn trails_replay_the_same_with_ray() {
    let src = "function f(n) { let t = 0; for (let i = 0; i < n; i++) t = t + i; return t }
               for (let k = 0; k < 30; k++) console.log(f(k * 50))";
    for warm_up in [0, 3, 10_000] {
        let opts = Options { trail: TrailLevel::Summary, warm_up, ..Options::default() };
        let (_, with_ray) = record(src, Box::new(BufferHost::default()), opts.clone());
        let off = Options { ray: false, ..opts };
        let (_, without) = record(src, Box::new(BufferHost::default()), off);
        assert_eq!(with_ray, without, "warm_up {warm_up}");
        let saved = TrailFile::from_bytes(&with_ray.to_bytes()).expect("reads back");
        replay(src, &saved).expect("replays");
    }
}

#[test]
fn ray_is_off_with_a_full_trail() {
    let opts = Options { trail: TrailLevel::Full, warm_up: 0, ..Options::default() };
    let mut vm = Engine::new(Box::new(BufferHost::default()), opts);
    vm.run("for (let i = 0; i < 100; i++);").expect("runs");
    assert_eq!(vm.ray_runs(), 0);
}

#[test]
fn property_loops_match_glow() {
    let cases = [
        // One shape: the inline caches answer every time.
        "const ps = []; for (let i = 0; i < 50; i++) ps.push({ x: i, y: 2 * i });
         let s = 0; for (let r = 0; r < 20; r++) for (let i = 0; i < ps.length; i++) { const p = ps[i]; p.x = p.x + 1; s = s + p.x + p.y; }
         console.log(s)",
        // Shapes change halfway: Ray must hand back to Glow.
        "const ps = []; for (let i = 0; i < 40; i++) ps.push(i % 2 ? { x: i } : { y: 1, x: i });
         let s = 0; for (let i = 0; i < ps.length; i++) { const p = ps[i]; s = s + p.x; }
         console.log(s)",
        // A hole, a string and a missing property in the array.
        "const a = [1, 2, , 4, 'x', 6]; let s = ''; for (let i = 0; i < a.length; i++) s = s + a[i]; console.log(s)",
        "const a = [{ v: 1 }, { v: 2 }, { w: 3 }]; let s = 0; for (let i = 0; i < a.length; i++) s = s + a[i].v; console.log(s)",
        // The array grows while the loop reads its length.
        "const a = [1, 2, 3]; let n = 0; for (let i = 0; i < a.length && i < 10; i++) { if (i < 5) a.push(i); n++; } console.log(n, a.length)",
        // `length` on things that are not arrays.
        "const o = { length: 3 }; let n = 0; for (let i = 0; i < o.length; i++) n++; console.log(n)",
        "const s = 'abcd'; let n = 0; for (let i = 0; i < s.length; i++) n++; console.log(n)",
        // Indexes that are not whole numbers, or not always.
        "const a = [1, 2, 3, 4]; let s = 0; for (let i = 0.5; i < a.length; i++) s = s + a[i]; console.log(s)",
        "const a = [1, 2, 3, 4]; let s = 0; for (let i = -2; i < a.length; i++) s = s + a[i]; console.log(s)",
        "const a = [1, 2, 3, 4]; let s = 0; for (let i = 0; i < a.length; i += 1.5) s = s + a[i]; console.log(s)",
        "const a = [1, 2, 3, 4]; let s = 0; for (let i = 0; i < a.length; i++) { s = s + a[i]; if (s > 5) i = i - 0.5 } console.log(s)",
        "const a = [1, 2, 3, 4]; let s = 0; for (let i = -0; i < a.length; i++) s = s + a[i]; console.log(s)",
    ];
    for src in cases {
        let (glow, _) = run(src, false, u64::MAX);
        let (ray, _) = run(src, true, u64::MAX);
        assert_eq!(ray, glow, "{src}");
        // And both match Node.
        let expected = std::process::Command::new("node").arg("-e").arg(src).output();
        if let Ok(out) = expected {
            assert_eq!(ray, String::from_utf8_lossy(&out.stdout), "Node disagrees on:\n{src}");
        }
    }
}

#[test]
fn whole_number_indexes_stay_exact() {
    // Rounds of whole indexes first, then the same loops get a fractional,
    // negative or -0 start, a step that is not 1, or a change halfway.
    let src = "const a = [1, 2, 3, 4, 5]; let out = '';
               const starts = [0, 0, 0, 0, 0, 0, 0, 0, 0.5, -2, -0, 2, 0, 1.5];
               for (let r = 0; r < starts.length; r++) {
                 const st = starts[r], step = r < 12 ? 1 : 1.5, n = r === 13 ? 5 : 100;
                 let s = 0; for (let i = st; i < a.length; i++) s = s + a[i];
                 let s2 = 0; for (let i = 0; i < a.length; i = i + step) s2 = s2 + a[i];
                 let s3 = 0; for (let i = 0; i < a.length; i++) { s3 = s3 + a[i]; if (s3 > n) i = i - 0.5 }
                 out = out + s + ',' + s2 + ',' + s3 + ' ';
               }
               console.log(out)";
    let (glow, _) = run(src, false, u64::MAX);
    assert!(
        glow.contains(" NaN,15,15 NaN,15,15 15,15,15 12,15,15 15,NaN,15 NaN,NaN,NaN"),
        "{glow}"
    );
    for warm in [0, 5, 20] {
        let (ray, runs) = run_warm(src, true, u64::MAX, warm);
        assert_eq!(ray, glow, "warm_up {warm}");
        assert!(ran(runs));
    }
}

#[test]
fn calls_from_ray_match_glow() {
    let cases = [
        // Focus code takes plain fib; reading `k.v` keeps this one in Ray.
        "var k = { v: 0 }; function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2) + k.v } console.log(fib(20))",
        // A callee that leaves Ray halfway (a string appears).
        "function f(n, s) { return n < 3 ? n + s : f(n - 1, s) + 1 } console.log(f(8, 'x'))",
        // A throw deep inside Ray calls, caught by Glow code outside.
        "function boom() { throw new RangeError('bottom') } function d(n) { return n < 1 ? boom() : d(n - 1) + 1 }
         try { d(30) } catch (e) { console.log(e.name, e.message, e.stack.split('\\n').length) }",
        // Uncaught, with its stack of lines.
        "function a(n) { return n < 1 ? n.x.y : a(n - 1) }\na(5)",
        // Too deep: a RangeError either way.
        "function r(n) { return r(n + 1) + 1 } try { r(0) } catch (e) { console.log(e.name) }",
        // Calling something that is not a function, from inside Ray.
        "function g(n) { return n < 1 ? undefined() : g(n - 1) } try { g(4) } catch (e) { console.log(e.message) }",
        // Calls inside a loop.
        "function sq(x) { return x * x } let s = 0; for (let i = 0; i < 300; i++) s = s + sq(i); console.log(s)",
        // A global that changes to another function halfway.
        "function one() { return 1 } function two() { return 2 } let f = one; let s = 0;
         function h() { return f() } for (let i = 0; i < 100; i++) { if (i === 50) f = two; s = s + h() } console.log(s)",
    ];
    for src in cases {
        let (glow, _) = run(src, false, u64::MAX);
        let (ray, runs) = run(src, true, u64::MAX);
        assert_eq!(ray, glow, "{src}");
        assert!(ran(runs), "Ray never ran for:\n{src}");
    }
}

#[test]
fn calls_spend_fuel_and_trail_like_glow() {
    let src = "var k = { v: 0 }; function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2) + k.v } console.log(fib(15))";
    for fuel in [0, 1, 5, 100, 999, 1500] {
        let (glow, _) = run(src, false, fuel);
        let (ray, _) = run(src, true, fuel);
        assert_eq!(ray, glow, "fuel {fuel}");
    }
    // A throw that passes up through Ray calls must leave the same trail
    // (every function left once) as in Glow.
    let throws = "function boom() { throw new Error('x') } function d(n) { return n < 1 ? boom() : d(n - 1) + 1 }
                  for (let k = 0; k < 3; k++) { try { d(20) } catch (e) { console.log(e.message) } }";
    for src in [src, throws] {
        for warm_up in [0, 7, 100] {
            let opts = Options { trail: TrailLevel::Summary, warm_up, ..Options::default() };
            let (_, with_ray) = record(src, Box::new(BufferHost::default()), opts.clone());
            let (_, without) =
                record(src, Box::new(BufferHost::default()), Options { ray: false, ..opts });
            assert_eq!(with_ray, without, "warm_up {warm_up}: {src}");
        }
    }
}

#[test]
fn direct_calls_keep_the_frames_exact() {
    // A throw passes up through direct Ray calls, many times; afterwards a
    // new error's stack and the depth limit must be exactly as in Glow (a
    // frame left behind would show up in both).
    let src = "function boom() { throw new Error('x') }
               function d(n) { return n < 1 ? boom() : d(n - 1) + 1 }
               function deep(n) { return deep(n + 1) + 1 }
               function later() { return null.y }
               for (let k = 0; k < 50; k++) { try { d(20) } catch (e) {} }
               try { later() } catch (e) { console.log(e.stack) }
               function f3(n) {
                 if (n < 1) return null.z;
                 return f3(n - 1)
                   + 1;
               }
               try { f3(4) } catch (e) { console.log(e.stack) }
               let depth = 0; function count(n) { depth = n; return count(n + 1) + 1 }
               try { count(0) } catch (e) { console.log(e.name, depth) }";
    let (glow, _) = run(src, false, u64::MAX);
    let (ray, runs) = run(src, true, u64::MAX);
    assert_eq!(ray, glow);
    assert!(ran(runs));
}

#[test]
fn inline_caches_in_machine_code_stay_exact() {
    let cases = [
        // Objects grow while the loop reads them (their values move in memory).
        "const ps = []; for (let i = 0; i < 30; i++) ps.push({ a: i });
         let s = 0; for (let r = 0; r < 30; r++) for (let i = 0; i < ps.length; i++) {
           const p = ps[i]; s = s + p.a; if (r < 6) { if (r > 4) { if (i < 15) { p.b = 1; p.c = 2; p.d = 3; p.e = 4; p.f = 5 } } }
           p.a = p.a + 1 }
         console.log(s, ps[3].a, ps[29].a, ps[0].f)",
        // Big objects switch to dictionaries; caches must not answer for them.
        "const o = { x: 1 }; for (let k = 0; k < 70; k++) o['k' + k] = k;
         const ps = [{ x: 5 }, o, { x: 7 }]; let s = 0;
         for (let r = 0; r < 50; r++) for (let i = 0; i < ps.length; i++) s = s + ps[i].x;
         console.log(s)",
        // The collector frees objects and reuses their slots mid-loop.
        "let s = 0; for (let r = 0; r < 3000; r++) { const p = { x: r, y: 1 };
           const junk = []; for (let j = 0; j < 20; j++) junk.push({ j });
           for (let k = 0; k < 5; k++) s = s + p.x + p.y; }
         console.log(s)",
        // Writes through the cache.
        "const ps = []; for (let i = 0; i < 40; i++) ps.push({ v: 0 });
         for (let r = 0; r < 25; r++) for (let i = 0; i < ps.length; i++) { const p = ps[i]; p.v = p.v + i }
         let s = 0; for (let i = 0; i < ps.length; i++) s = s + ps[i].v; console.log(s)",
    ];
    for src in cases {
        let (glow, _) = run(src, false, u64::MAX);
        let (ray, runs) = run(src, true, u64::MAX);
        assert_eq!(ray, glow, "{src}");
        assert!(ran(runs), "{src}");
        let node = std::process::Command::new("node").arg("-e").arg(src).output();
        if let Ok(out) = node {
            assert_eq!(ray, String::from_utf8_lossy(&out.stdout), "Node disagrees on:\n{src}");
        }
    }
}

#[test]
fn array_reads_in_machine_code_match() {
    let cases = [
        // Holes, and keys that are not whole numbers inside the array.
        "const a = [1, 2, , 4]; const ks = [0, 1, 2, 3, 4, -1, 1.5, NaN, -0];
         let s = 0; let n = 0; for (let i = 0; i < ks.length; i++) { const v = a[ks[i]]; if (v > 0) s = s * 10 + v; else n = n + 1 } console.log(s, n)",
        // The array shrinks and grows between Ray loops.
        "const a = [10, 20, 30, 40, 50]; let s = 0;
         for (let r = 0; r < 60; r++) { for (let i = 0; i < a.length; i++) s = s + a[i];
           if (r < 30) { a.pop() ; a.push(r) } else { a.push(r); a.length = 5 } }
         console.log(s, a.length, a[4])",
        // Only pops: the loop must stop at the new end.
        "const a = [1, 2, 3, 4, 5, 6]; let s = 0;
         for (let r = 0; r < 6; r++) { for (let i = 0; i < a.length; i++) s = s * 2 + a[i]; a.pop() }
         console.log(s, a.length)",
        // An array written far past its end, then read.
        "const a = []; a[7] = 1; let n = 0; for (let i = 0; i < a.length; i++) { const v = a[i]; if (v < 2) n = n + 1 } console.log(n, a.length)",
        // `length` and indexes on objects that are not arrays.
        "const o = { length: 2, 0: 'a', 1: 'b' }; let s = ''; for (let i = 0; i < o.length; i++) s = s + o[i]; console.log(s)",
    ];
    for src in cases {
        let (glow, _) = run(src, false, u64::MAX);
        let (ray, runs) = run(src, true, u64::MAX);
        assert_eq!(ray, glow, "{src}");
        assert!(ran(runs), "{src}");
        let node = std::process::Command::new("node").arg("-e").arg(src).output();
        if let Ok(out) = node {
            assert_eq!(ray, String::from_utf8_lossy(&out.stdout), "Node disagrees on:\n{src}");
        }
    }
}

#[test]
fn ray_after_a_warm_up_matches_glow() {
    // After a warm-up the inline caches hold shapes, and Ray writes them
    // into its machine code; every case must still match Glow exactly.
    let cases = [
        "const ps = []; for (let i = 0; i < 300; i++) ps.push({ x: i, y: 2 * i, hits: 0 });
         function work(ps) { let s = 0; for (let i = 0; i < ps.length; i++) {
           const p = ps[i]; p.hits = p.hits + 1; s = s + p.x + p.y - p.hits } return s }
         let t = 0; for (let r = 0; r < 30; r++) t = t + work(ps); console.log(t, ps[7].hits)",
        "const ps = []; for (let i = 0; i < 300; i++) ps.push(i < 150 ? { a: i } : { b: 1, a: i });
         function work(ps) { let s = 0; for (let i = 0; i < ps.length; i++) { const p = ps[i]; s = s + p.a; p.a = p.a + 1 } return s }
         let t = 0; for (let r = 0; r < 10; r++) t = t + work(ps); console.log(t, ps[3].a, ps[200].a)",
        "var k = { v: 0 }; function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2) + k.v } console.log(fib(18))",
        "var g = 3; function h(n) { return n < 1 ? g : h(n - 1) + g } let s = 0;
         for (let i = 0; i < 400; i++) { if (i > 200) g = 5; s = s + h(3) } console.log(s)",
    ];
    for src in cases {
        let (glow, _) = run(src, false, u64::MAX);
        for warm in [50, 200] {
            let (ray, runs) = run_warm(src, true, u64::MAX, warm);
            assert_eq!(ray, glow, "warm_up {warm}: {src}");
            assert!(ran(runs), "Ray never ran (warm_up {warm}): {src}");
        }
    }
}

#[test]
fn known_numbers_start_over_where_jumps_land() {
    // Ray stops re-checking a register it has seen hold a number, but only
    // until a jump can land: here the jump brings null or true, the path
    // that falls through brings a number.
    let cases = [
        "let s = 0; for (let i = 0; i < 3000; i++) { let v = null; if (i > 1000) v = i - 1; s = s + v } console.log(s)",
        "let s = 0; for (let i = 0; i < 3000; i++) { let v = true; if (i % 3 > 0) v = i * 2; s = s - v; s = s + v + v } console.log(s)",
        "const o = { a: true }; let s = 0; for (let i = 0; i < 3000; i++) { let v = i - 1; s = s + v; v = o.a; s = s + v; v = i * 2; s = s - v; v = null; s = s + v } console.log(s)",
        "function f(n) { let v = n + 0; if (n > 5) { v = undefined } return v * 2 } let s = 0; for (let i = 0; i < 50; i++) s = s + f(i % 9); console.log(s)",
        // Where only forward jumps land, Ray keeps what every way in knew:
        // here the jump knows v is a number, the path falling in does not.
        "function f(n) { let v = n + 0; if (n > 5) { v = null } return v * 2 } let s = 0; for (let i = 0; i < 50; i++) s = s + f(i % 9); console.log(s)",
        // A loop top is reached from below too, where v is null.
        "function g(n) { let v = 1; let s = 0; for (let i = 0; i < n; i++) { s = s + v; v = null } return s } console.log(g(5), g(1))",
        "function h(n) { let v = 1; let s = 0; if (n > 100) { v = 2 } do { s = s + v; v = null; n = n - 1 } while (n > 0); return s } console.log(h(5), h(1))",
    ];
    for src in cases {
        same(src);
    }
}

#[test]
fn register_loops_keep_fuel_and_numbers_exact() {
    // Loops of plain number math keep their values and the fuel in CPU
    // registers. Every way out must put both back exactly: the printing
    // loop at the end runs until the fuel is gone, so a fuel slip shows.
    let tail = " let n = 0; while (true) { n = n + 1; console.log(n) }";
    let loops = [
        "let s = 0; for (let i = 0; i < 3000; i++) { s = s + i * 2 } console.log(s);",
        "let s = 0; for (let i = 0; i < 3000; i++) { if (s > 100000) break; s = s + i } console.log(s);",
        "let s = 0; let z = 0; for (let i = 0; i < 3000; i++) { s = (i - i) / z }
         console.log(s, Object.is(s, NaN), [s].includes(NaN), s === s);",
        "let a = 1; let b = 0; for (let i = 0; i < 3000; i++) { const t = a; a = b; b = t + b; b = b - a * 0.5 } console.log(a, b);",
    ];
    for l in loops {
        let src = l.to_string() + tail;
        for fuel in [1, 2, 500, 2999, 3001, 3020, 3100, 6050] {
            let (ray, runs) = run(&src, true, fuel);
            assert_eq!(ray, run(&src, false, fuel).0, "fuel {fuel}: {src}");
            assert!(fuel < 3000 || ran(runs), "Ray never ran: {src}");
        }
    }
}

#[test]
fn register_loops_over_properties_stay_exact() {
    // After a warm-up, loops that read and write object fields and array
    // elements keep their numbers in CPU registers too. Each case breaks
    // one thing the machine code relies on partway through, at many fuel
    // limits, and must still match Glow (and Node) exactly.
    let make = "const ps = []; const a = []; for (let i = 0; i < 300; i++) { ps.push({ x: i, y: 2 * i, hits: 0 }); a.push(i * 3) }";
    let cases = [
        // The benchmark's shape: one shape, a field written every turn.
        "let s = 0; for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) {
           const p = ps[i]; p.hits += 1; s += p.x + p.y - p.hits + r - r } console.log(s, ps[9].hits)",
        // A different shape late in the array.
        "ps[250] = { y: 1, x: 2, hits: 3 };
         let s = 0; for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) { const p = ps[i]; p.hits += 1; s += p.x } console.log(s, ps[250].hits)",
        // A field that stops holding a number, then a number element.
        "let s = 0; let t = 0; for (let r = 0; r < 40; r++) { if (r == 30) ps[7].x = 'q'; if (r == 36) ps[9] = 5;
           for (let i = 0; i < ps.length; i++) { const p = ps[i]; s = s + p.x; t = t + 1 } } console.log(s, t)",
        // A field that becomes undefined (the first value that is no number).
        "let s = 0; for (let r = 0; r < 40; r++) { if (r == 30) ps[7].x = undefined;
           for (let i = 0; i < ps.length; i++) { const p = ps[i]; s = s + p.x } if (r == 30) console.log(s) }",
        // NaN, -0 and huge numbers written into fields from registers.
        "let z = 0; for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) { const p = ps[i]; p.hits = (i - i) / z; p.y = (0 - 1) * z * i; p.x = p.x * 1e300 }
         const k = {}; k[ps[3].hits] = 1; console.log(ps[3].hits, ps[3].hits !== ps[3].hits, k.NaN, 1 / ps[3].y, ps[3].x)",
        // Two registers holding the same object.
        "let s = 0; for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) { const p = ps[i]; const q = ps[i]; p.hits = p.hits + 1; s = s + q.hits } console.log(s)",
        // An index that is not a whole number, and one past the end.
        "let s = 0; let n = 0; for (let r = 0; r < 40; r++) { const step = r == 33 ? 0.5 : 1;
           for (let i = 0; i < a.length; i = i + step) { s = s + a[i]; n = n + 1 } } console.log(s, n)",
        // ... and a hole.
        "let s = 0; for (let r = 0; r < 40; r++) { if (r == 35) a[a.length + 1] = 7; const end = r == 37 ? a.length : a.length - 1;
           for (let i = 0; i <= end; i++) s = s + a[i] } console.log(s)",
        // A read past the end after a pop (the old value is still in memory).
        "let s = 0; for (let r = 0; r < 40; r++) { if (r == 35) a.pop(); const n = a.length + 1; let t = 0;
           for (let i = 0; i < n; i++) t = t + a[i]; if (t > 0) s = s + 1 } console.log(s)",
        // A hole read into a register that is not a number.
        "const q = [ps[0], ps[1], ps[2], ps[3]]; q.pop(); q.pop(); q[3] = ps[3]; q.pop(); let last = 0; let n = 0;
         for (let r = 0; r < 40; r++) for (let i = 0; i < q.length; i++) { last = q[i]; n = n + 1 } console.log(n, last === undefined, typeof last)",
        // A field read only on one side of a branch, then one read after it.
        "let s = 0; let t = 0; for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) { const p = ps[i]; if (i < 150) t = t + p.x; s = s + p.y } console.log(s, t)",
        // One register holding two objects in turn.
        "let s = 0; for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) { let p = ps[i]; s = s + p.x; p = ps[299 - i]; s = s + p.x * 3 } console.log(s)",
        // The array swapped for an object that is not an array.
        "let s = 0; let b = a; for (let r = 0; r < 40; r++) { if (r == 30) b = { length: 2 };
           for (let i = 0; i < b.length; i++) s = s + b[i] } console.log(s)",
        "let n = 0; let b = a; for (let r = 0; r < 40; r++) { if (r == 30) b = { length: 5 }; for (let i = 0; i < b.length; i++) n = n + 1 } console.log(n)",
        // Leaving in the middle with break, and the array swapped between rounds.
        "let s = 0; let b = ps; for (let r = 0; r < 40; r++) { if (r == 20) { b = []; for (let i = 5; i < 200; i++) b.push(ps[i]) }
           for (let i = 0; i < b.length; i++) { const p = b[i]; if (p.x > 290) if (r > 30) break; s = s + p.x - p.hits } } console.log(s)",
        // A hole read and then used as an object: Glow reads it again and throws.
        "const q2 = []; for (let i = 0; i < 50; i++) q2.push(ps[i]); q2[51] = ps[7]; let s = 0;
         try { for (let r = 0; r < 40; r++) { const n = r < 35 ? 50 : 52; for (let i = 0; i < n; i++) { const p = q2[i]; s = s + p.x } } }
         catch (e) { console.log(e instanceof TypeError) } console.log(s)",
        "const q2 = []; for (let i = 0; i < 50; i++) q2.push(ps[i]); q2[51] = ps[7]; let s = 0;
         try { for (let r = 0; r < 40; r++) { const n = r < 35 ? 50 : 52; for (let i = 0; i < n; i++) { q2[i].hits = r; s = s + 1 } } }
         catch (e) { console.log(e instanceof TypeError) } console.log(s, ps[3].hits)",
        // ... kept in a variable that is still read after the throw.
        "const q2 = []; for (let i = 0; i < 50; i++) q2.push(ps[i]); q2[51] = ps[7]; let s = 0; let p = 0;
         try { for (let r = 0; r < 40; r++) { const n = r < 35 ? 50 : 52; for (let i = 0; i < n; i++) { p = q2[i]; s = s + p.y } } }
         catch (e) { console.log(e instanceof TypeError) } console.log(s, p === undefined, typeof p, [p])",
        // ... and an element read that another way skips, joining just before the use.
        "const q2 = []; for (let i = 0; i < 50; i++) q2.push(ps[i]); q2[51] = ps[7]; let s = 0; let p = 0; const o0 = ps[0];
         try { for (let r = 0; r < 40; r++) { const n = r < 35 ? 50 : 52; for (let i = 0; i < n; i++) { p = o0; if (i < 51) p = q2[i]; s = s + p.y } } }
         catch (e) { console.log(e instanceof TypeError) } console.log(s, p === undefined, typeof p, [p])",
        // A register used as an object that is then given the length.
        "let t = 0; for (let r = 0; r < 40; r++) { let o = ps[r]; for (let i = 0; i < a.length; i++) { if (o.x < 1000) t = t + 1; o = a.length } } console.log(t)",
        // A field written and read back, then the register given another object.
        "let s = 0; for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) { let p = ps[i]; p.hits = i + r; s = s + p.hits; p = ps[299 - i]; s = s + p.hits } console.log(s)",
        // ... or the same object written through another register.
        "let s = 0; for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) { const p = ps[i]; const q = ps[i]; p.hits = 1; s = s + p.hits; q.hits = r; s = s + p.hits } console.log(s)",
        // A register that held the length, then something else.
        "let s = 0; for (let r = 0; r < 40; r++) for (let i = 0; i < a.length; i++) { let n = a.length; n = n - i; s = s + n } console.log(s)",
    ];
    // Ray compiles the script after this many loop turns: after the 300
    // pushes, once the loops below have filled their inline caches.
    const WARM: u32 = 400;
    let tail = " let n = 0; while (true) { n = n + 1; console.log(n) }";
    for case in cases {
        let src = format!("{make}\n{case}");
        let (glow, _) = run(&src, false, u64::MAX);
        let (ray, runs) = run_warm(&src, true, u64::MAX, WARM);
        assert_eq!(ray, glow, "{src}");
        assert!(ran(runs), "Ray never ran: {src}");
        if let Ok(out) = std::process::Command::new("node").arg("-e").arg(&src).output() {
            assert_eq!(ray, String::from_utf8_lossy(&out.stdout), "Node disagrees on:\n{src}");
        }
        // Every way out puts the fuel and the registers back exactly.
        let src = src + tail;
        for fuel in [3_000, 9_001, 20_000, 77_777, 150_000] {
            let (ray, _) = run_warm(&src, true, fuel, WARM);
            assert_eq!(ray, run_warm(&src, false, fuel, WARM).0, "fuel {fuel}: {src}");
        }
    }
}

#[test]
fn trails_replay_property_loops_with_ray() {
    let src = "const ps = []; for (let i = 0; i < 200; i++) ps.push({ x: i, hits: 0 });
               let s = 0; for (let r = 0; r < 30; r++) { for (let i = 0; i < ps.length; i++) { const p = ps[i]; p.hits += 1; s += p.x } console.log(s) }";
    let opts = Options { trail: TrailLevel::Summary, warm_up: 300, ..Options::default() };
    let (_, with_ray) = record(src, Box::new(BufferHost::default()), opts.clone());
    let (_, without) = record(src, Box::new(BufferHost::default()), Options { ray: false, ..opts });
    assert_eq!(with_ray, without);
    let saved = TrailFile::from_bytes(&with_ray.to_bytes()).expect("reads back");
    replay(src, &saved).expect("replays");
}

#[test]
fn register_loops_store_one_nan_after_plain_math() {
    // Adding a finite constant to a number read from memory cannot make a
    // new NaN, so such a write skips the NaN fix. Each line here makes a
    // NaN some other way, which must still be stored in the one form.
    let lines = [
        "p.v = p.n + 1e309",
        "p.v = p.big - p.big",
        "p.v = p.big * p.zero",
        "w = (i - i) / z; let t = w; p.v = t",
        "p.u = (i - i) / z; p.v = p.u + 1",
        "if (i >= 150) w = (i - i) / z; else w = p.n; p.v = w",
        "p.v = 1e309 - p.big",
        "w = (i - i) / z; w++; p.v = w",
    ];
    for line in lines {
        let src = format!(
            "const ps = []; for (let i = 0; i < 300; i++) ps.push({{ v: 0, u: 0, n: -1e309, big: 1e309, zero: 0 }});
             let z = 0; let w = 1;
             for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) {{ const p = ps[i]; {line} }}; ps[200].v"
        );
        let opts = Options { warm_up: 400, ..Options::default() };
        let (mut vm, _) = common::engine(opts);
        let v = vm.run(&src).expect("runs");
        assert_eq!(v, Value::num(f64::NAN), "{line}");
        assert!(ran(vm.ray_runs()), "{line}");
    }
}

#[test]
fn register_loops_store_one_nan() {
    // 0 / 0 in a CPU register is the processor's NaN. Stored into a field
    // or left in a variable it must become `Value::num`'s one NaN, as Glow
    // would store it (scripts cannot tell, but the engine relies on it).
    let src = "const ps = []; for (let i = 0; i < 300; i++) ps.push({ v: 0 }); let z = 0; let w = 1;
               for (let r = 0; r < 40; r++) for (let i = 0; i < ps.length; i++) { const p = ps[i]; w = (i - i) / z; p.v = w }";
    for end in ["ps[7].v", "w"] {
        let opts = Options { warm_up: 400, ..Options::default() };
        let (mut vm, _) = common::engine(opts);
        let v = vm.run(&format!("{src}; {end}")).expect("runs");
        assert_eq!(v, Value::num(f64::NAN), "{end}");
        assert!(ran(vm.ray_runs()));
    }
}

/// What Ray learned to do by itself, or to leave to Glow and go on after.
const MORE: &[&str] = &[
    // A property from the prototype, one that a function gives, and changes
    // above the object after they were found.
    "class A { constructor(x) { this.x = x; this.y = 1 } get g() { return this.x } m(a) { return this.x + a } } class B extends A { m(a) { return super.m(a) * 2 } } let s = 0; for (let i = 0; i < 60; i++) { const o = i % 2 ? new A(i) : new B(i); s += o.m(1) + o.g; if (i === 30) A.prototype.m = function () { return 7 }; if (i === 40) Object.defineProperty(B.prototype, 'g', { get() { return 1000 } }); if (i === 50) Object.setPrototypeOf(B.prototype, { m() { return 5 } }) } console.log(s)",
    // Properties that come with a function which sets them.
    "function P(v) { this.a = v; this.b = v } let log = []; for (let i = 0; i < 40; i++) { if (i === 20) Object.defineProperty(P.prototype, 'b', { set(v) { log.push(v); this.c = v } }); const p = new P(i); log.push(Object.keys(p).join('')) } console.log(log.join())",
    "class S { set v(x) { this._v = x } } let t = 0; for (let i = 0; i < 30; i++) { const s = new S(); s.v = i; t += s._v + Object.keys(s).length } console.log(t)",
    "const list = [Object.freeze({}), {}, Object.preventExtensions({}), { a: 1 }]; let n = 0; for (let i = 0; i < 40; i++) { const o = list[i % 4]; o.z = i; n += Object.keys(o).length } console.log(n)",
    // What counts as true, and what is the same as what.
    "const v = [0, -0, NaN, 1, '', 'a', null, undefined, true, false, {}, [], 0n, 1n, Symbol.iterator, 'ab', 'a' + 'b', '1', 2n ** 70n, 2n ** 70n]; let out = ''; for (const a of v) { out += a ? 1 : 0; out += !a ? 1 : 0; for (const b of v) { out += a === b ? 1 : 0; out += a !== b ? 1 : 0; if (typeof a !== 'symbol' && typeof b !== 'symbol') { out += a == b ? 1 : 0; out += a != b ? 1 : 0 } } } console.log(out)",
    // Elements of arrays and typed arrays, there and not.
    "const f = new Float32Array(4), c = new Uint8ClampedArray(4), a = [1, , 3], z = Object.freeze([1, 2]); let s = ''; for (let i = -1; i < 6; i++) { f[i] = i / 3; c[i] = i * 99.5; a[i] = i; z[i] = 9; s += [f[i], c[i], a[i], z[i], f[i + 0.5]].join() + ';' } console.log(s, a.length, z.length, Object.keys(a).join())",
    // Closures, scopes and loops over things.
    "const fs = []; for (let i = 0; i < 5; i++) { let k = i; fs.push(() => k++ + i) } let s = 0; for (let j = 0; j < 20; j++) for (const f of fs) s += f(); for (const [k, v] of new Map([[1, 2], [3, 4]])) s += k * v; for (const k in { p: 1, q: 2 }) s += k; console.log(s)",
    // Arguments that are missing, too many, or taken as a list; `this`.
    "function f(a, b, c) { return [a, b, c, typeof this].join() } const g = (...r) => r.length, o = { f, h() { return (() => this === o)() } }; let s = ''; for (let i = 0; i < 12; i++) s = f() + f(1) + f(1, 2, 3, 4) + o.f(1, 2) + g(1, 2) + g(...[1, 2, 3]) + o.h() + (function () { return arguments.length })(1, 2); console.log(s)",
    // Throws, from below and from here, with somebody to catch them.
    "function bad(i) { if (i % 3 === 0) throw i; return i } function tries(i) { try { return bad(i) } catch (e) { return -e } finally { n++ } } let n = 0, s = 0; for (let i = 0; i < 50; i++) { s += tries(i); try { null.x } catch (e) { s += e.message.length } try { [1].map(() => bad(3)) } catch (e) { s += e } } console.log(s, n)",
    "let s = 0; for (let i = 0; i < 40; i++) { let t = i % 2 ? 'a' : i; t += 1; s += t.length ?? t; s = -(-s) + +'1' } console.log(s); function lets() { if (x) return 1; let x = 1 } for (let i = 0; i < 5; i++) try { lets() } catch (e) { console.log(e.name) }",
    // Generators and async functions pause and go on.
    "function* g(n) { for (let i = 0; i < n; i++) { const got = yield i * 2; if (got) i += got } return 'end' } let s = 0; for (const v of g(30)) s += v; const it = g(9); it.next(); it.next(3); console.log(s, it.next().value); (async () => { let t = 0; for (let i = 0; i < 20; i++) t += await i; console.log(t) })()",
    // A constructor may return something else, and new.target is there.
    "function N(i) { if (i % 2) return { v: -i }; this.v = i; this.t = new.target === N } let s = 0; for (let i = 0; i < 30; i++) { const n = new N(i); s += n.v + (n.t ? 100 : 0) } class D extends N { constructor(i) { super(i * 2); this.w = 1 } } for (let i = 0; i < 9; i++) s += new D(i).w; console.log(s)",
    // Functions that look the same, with and without a `prototype`.
    "const kind = (f) => typeof f.prototype; let s = ''; for (let i = 0; i < 30; i++) s += [kind(() => 1), kind(function () {}), kind({ m() {} }.m), kind(class {})].join() + ';'; console.log(s); for (let i = 0; i < 9; i++) { const f = i % 2 ? () => 1 : function () {}; f.prototype = { i }; console.log(Object.keys(f).join(), f.prototype.i) }",
    // Globals that go and come back.
    "globalThis.q = 1; function r() { return typeof q === 'undefined' ? 'gone' : q } let s = ''; for (let i = 0; i < 9; i++) { s += r(); if (i === 3) delete globalThis.q; if (i === 6) globalThis.q = 5 } console.log(s)",
    // Many objects: the collector runs between.
    "let keep; for (let i = 0; i < 60000; i++) { const o = { i, a: [i, i + 1], f: () => i }; if (i % 9999 === 0) keep = o } console.log(keep.i, keep.a[1], keep.f())",
];

#[test]
fn ray_does_more_and_the_same() {
    for src in MORE {
        for warm in [0, 7] {
            let (glow, _) = run_warm(src, false, u64::MAX, warm);
            let (ray, runs) = run_warm(src, true, u64::MAX, warm);
            assert_eq!(ray, glow, "Ray changed the result of:\n{src}");
            assert!(ran(runs), "Ray never ran for:\n{src}");
        }
    }
}
