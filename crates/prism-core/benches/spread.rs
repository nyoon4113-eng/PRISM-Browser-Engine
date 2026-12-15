// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Styles 10,000 test elements on one thread, then as beams on every core,
//! and shows how the router spread the beams. Run with `cargo bench`.

use prism_core::{Beam, CoreClass, Handler, Kind, NO_LANE, Priority, Router};
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

const ELEMENTS: u32 = 10_000;
const ROUNDS: usize = 10;

/// Stand-in for styling one element: about a microsecond of arithmetic.
fn style(element: u32) -> u64 {
    let mut x = u64::from(element) | 1;
    for _ in 0..400 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    x
}

fn best(mut run: impl FnMut()) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..ROUNDS {
        let start = Instant::now();
        run();
        best = best.min(start.elapsed());
    }
    best
}

fn main() {
    let one_thread = best(|| {
        (0..ELEMENTS).for_each(|e| {
            black_box(style(e));
        })
    });

    let run: Handler = Arc::new(|items| {
        items.for_each(|e| {
            black_box(style(e));
        })
    });
    let mut router = Router::new(vec![Kind {
        name: "style",
        guess_ns: 1000.0,
        gpu: false,
        run,
        simd: None,
    }]);
    let events = router.take_events().unwrap();
    let beams = best(|| {
        router.submit(Beam::new(0, Priority::Now, 0..ELEMENTS));
        router.wait();
    });

    let lanes = router.lanes().to_vec();
    let cpu = lanes.iter().filter(|c| c.class != CoreClass::Gpu).count();
    let (mut count, mut items, mut busy) = (
        vec![0u32; lanes.len()],
        vec![0u32; lanes.len()],
        vec![0u64; lanes.len()],
    );
    for e in events.try_iter().filter(|e| e.lane != NO_LANE) {
        let lane = usize::from(e.lane);
        count[lane] += 1;
        items[lane] += e.items;
        busy[lane] += e.dur_ns;
    }
    let total: u64 = busy.iter().sum();
    let ms = |d: Duration| d.as_secs_f64() * 1e3;

    println!("PRISM Beam Router benchmark: style {ELEMENTS} elements, best of {ROUNDS}");
    println!("one thread    {:7.2} ms", ms(one_thread));
    println!(
        "beam router   {:7.2} ms   {:.1}x faster",
        ms(beams),
        one_thread.as_secs_f64() / beams.as_secs_f64()
    );
    println!();
    println!("all {ROUNDS} rounds, per lane:");
    println!("lane       class   beams    items   busy ms   share");
    for (i, core) in lanes.iter().enumerate().take(cpu) {
        let share = 100.0 * busy[i] as f64 / total.max(1) as f64;
        let name = format!("core {}", core.index);
        println!(
            "{name:<10} {:<5} {:7} {:8} {:9.2} {:6.1}%",
            core.class.name(),
            count[i],
            items[i],
            busy[i] as f64 / 1e6,
            share
        );
    }
    let used = count.iter().take(cpu).filter(|&&n| n > 0).count();
    println!();
    println!("{used} of {cpu} cores ran beams");
    println!(
        "cost model: style guessed 1000 ns per element, learned {:.0} ns",
        router.cost_model().per_item(0)
    );
    assert_eq!(used, cpu, "every core should run beams");
}
