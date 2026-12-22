// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use prism_core::*;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use CoreClass::{Efficiency as E, Performance as P};
use Priority::*;

/// Every range a kind was run with, in run order.
type Log = Arc<Mutex<Vec<Range<u32>>>>;

/// A kind that logs its ranges and spins `spin` per item.
fn kind(guess_ns: f64, gpu: bool, spin: Duration) -> (Kind, Log) {
    let log = Log::default();
    let seen = log.clone();
    let run: Handler = Arc::new(move |items: Range<u32>| {
        let until = Instant::now() + spin * items.len() as u32;
        while Instant::now() < until {}
        seen.lock().unwrap().push(items);
    });
    (
        Kind {
            name: "test",
            guess_ns,
            gpu,
            run,
            simd: None,
        },
        log,
    )
}

/// Beams that hold their lane: beam `i` waits until `go[i]` is set.
struct Blocker {
    /// Which lane (thread name) each blocking beam started on.
    started: Mutex<Vec<(u32, String)>>,
    go: [AtomicBool; 2],
}

impl Blocker {
    fn kind() -> (Kind, Arc<Blocker>) {
        let b = Arc::new(Blocker {
            started: Mutex::default(),
            go: Default::default(),
        });
        let me = b.clone();
        let run: Handler = Arc::new(move |items: Range<u32>| {
            let lane = std::thread::current()
                .name()
                .unwrap_or_default()
                .to_string();
            me.started.lock().unwrap().push((items.start, lane));
            while !me.go[items.start as usize].load(SeqCst) {
                std::thread::yield_now();
            }
        });
        (
            Kind {
                name: "blocker",
                guess_ns: 1e9,
                gpu: false,
                run,
                simd: None,
            },
            b,
        )
    }

    fn wait_started(&self, n: usize) {
        while self.started.lock().unwrap().len() < n {
            std::thread::yield_now();
        }
    }

    /// The lane number blocking beam `i` runs on.
    fn lane_of(&self, i: u32) -> u16 {
        let started = self.started.lock().unwrap();
        let name = &started.iter().find(|s| s.0 == i).unwrap().1;
        name.trim_start_matches("prism-lane-").parse().unwrap()
    }
}

/// Every beam becomes exactly one task: no merging, no splitting.
const WHOLE: Policy = Policy {
    beam_ns: f64::MAX,
    merge_below_ns: 0.0,
    gpu_min_items: 4096,
    max_split: 1,
    subtree_share: 8,
    groups_per_lane: 4,
    fork_ns: 20_000.0,
};

fn sorted(log: &Log) -> Vec<u32> {
    let mut items: Vec<u32> = log.lock().unwrap().iter().flat_map(|r| r.clone()).collect();
    items.sort();
    items
}

fn ran(router: &mut Router) -> Vec<Event> {
    let events = router.take_events().unwrap();
    router.wait();
    events.try_iter().filter(|e| e.lane != NO_LANE).collect()
}

#[test]
fn skip_cached_and_empty_beams() {
    let (k, log) = kind(1000.0, false, Duration::ZERO);
    let mut router = Router::new(vec![k]);
    assert_eq!(
        router.submit(Beam::new(0, Now, 0..500).with(CACHED)),
        Route::Skip
    );
    assert_eq!(router.submit(Beam::new(0, Now, 7..7)), Route::Skip);
    router.wait();
    assert!(log.lock().unwrap().is_empty());
}

#[test]
fn skip_is_asked_before_delay() {
    let (k, _) = kind(1000.0, false, Duration::ZERO);
    let router = Router::new(vec![k]);
    assert_eq!(
        router.decide(&Beam::new(0, Now, 0..500).with(CACHED).with(OFFSCREEN)),
        Route::Skip
    );
}

#[test]
fn delay_offscreen_beams_until_released() {
    let (k, log) = kind(1000.0, false, Duration::ZERO);
    let mut router = Router::new(vec![k]);
    assert_eq!(
        router.submit(Beam::new(0, Soon, 0..500).with(OFFSCREEN)),
        Route::Delay
    );
    router.wait();
    assert!(log.lock().unwrap().is_empty());
    assert_eq!(router.release_delayed(), 1);
    router.wait();
    assert_eq!(sorted(&log), (0..500).collect::<Vec<_>>());
    assert_eq!(router.route_counts()[Route::Cpu as usize], 1);
}

#[test]
fn merge_tiny_beams_into_one() {
    let (k, log) = kind(10.0, false, Duration::ZERO); // 3 items: 30 ns, far below 20 µs
    let mut router = Router::new(vec![k]);
    for i in 0..100 {
        assert_eq!(
            router.submit(Beam::new(0, Now, i * 3..i * 3 + 3)),
            Route::Merge
        );
    }
    let events = ran(&mut router);
    assert_eq!(sorted(&log), (0..300).collect::<Vec<_>>());
    assert_eq!(events.len(), 1, "100 tiny beams should run as one");
    assert_eq!((events[0].route, events[0].parts), (Route::Merge, 100));
}

#[test]
fn full_merges_run_without_waiting_for_flush() {
    let (k, log) = kind(1000.0, false, Duration::ZERO); // 10 items: 10 µs each
    let mut router = Router::new(vec![k]);
    for i in 0..40 {
        router.submit(Beam::new(0, Now, i * 10..i * 10 + 10));
    }
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !log.lock().unwrap().is_empty(),
        "a full merge should already be queued"
    );
    router.wait();
    assert_eq!(sorted(&log).len(), 400);
}

#[test]
fn cpu_splits_big_beams_across_lanes() {
    let (k, log) = kind(1000.0, false, Duration::ZERO); // 10,000 items: 10 ms
    let mut router = Router::new(vec![k]);
    assert_eq!(router.submit(Beam::new(0, Now, 0..10_000)), Route::Cpu);
    let events = ran(&mut router);
    assert_eq!(events.len(), 50, "10 ms of work in 0.2 ms beams");
    assert!(
        events
            .iter()
            .all(|e| e.route == Route::Cpu && e.parts == 50)
    );
    assert_eq!(sorted(&log), (0..10_000).collect::<Vec<_>>());
}

#[test]
fn gpu_capable_beams_go_to_the_gpu_lane() {
    let (k, log) = kind(1000.0, true, Duration::ZERO);
    let mut router = Router::new(vec![k]);
    assert_eq!(
        router.submit(Beam::new(0, Now, 0..100)),
        Route::Cpu,
        "too small for the GPU"
    );
    assert_eq!(router.submit(Beam::new(0, Now, 0..8192)), Route::Gpu);
    let events = ran(&mut router);
    let gpu_lane = router
        .lanes()
        .iter()
        .position(|c| c.class == CoreClass::Gpu)
        .unwrap();
    let on_gpu = events.iter().filter(|e| e.route == Route::Gpu);
    assert!(on_gpu.clone().count() > 1 && on_gpu.clone().all(|e| usize::from(e.lane) == gpu_lane));
    assert_eq!(
        log.lock().unwrap().iter().map(|r| r.len()).sum::<usize>(),
        8292
    );
}

#[test]
fn each_lane_class_takes_its_queues_in_order() {
    // One P-core runs visible work first; one E-core runs background work first.
    let expected = [(P, [0, 100, 200, 300]), (E, [200, 300, 100, 0])];
    for (class, order) in expected {
        let (k, log) = kind(1000.0, false, Duration::ZERO);
        let (b, blocker) = Blocker::kind();
        let mut router = Router::with(vec![k, b], WHOLE, &Topology::with_classes(&[class]));
        router.submit(Beam::new(1, Now, 0..1));
        blocker.wait_started(1);
        for (p, start) in [(Junk, 300), (Background, 200), (Soon, 100), (Now, 0)] {
            router.submit(Beam::new(0, p, start..start + 10));
        }
        blocker.go[0].store(true, SeqCst);
        router.wait();
        let starts: Vec<u32> = log.lock().unwrap().iter().map(|r| r.start).collect();
        assert_eq!(starts, order, "{class:?} lane order");
    }
}

#[test]
fn background_work_starts_on_e_cores_and_visible_work_on_p_cores() {
    let (k, _) = kind(1000.0, false, Duration::ZERO);
    let (b, blocker) = Blocker::kind();
    let mut router = Router::with(vec![k, b], WHOLE, &Topology::with_classes(&[P, E]));
    let events = router.take_events().unwrap();
    // Hold both lanes, then queue one background and one visible beam.
    router.submit(Beam::new(1, Now, 0..1));
    router.submit(Beam::new(1, Now, 1..2));
    blocker.wait_started(2);
    router.submit(Beam::new(0, Background, 0..10));
    router.submit(Beam::new(0, Now, 10..20));
    // Free the E-core: it runs its own background beam, then steals the visible one.
    let e_blocker = (0..2).find(|&i| blocker.lane_of(i) == 1).unwrap();
    blocker.go[e_blocker as usize].store(true, SeqCst);
    let next = || events.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut work = std::iter::from_fn(|| Some(next())).filter(|e| e.kind == 0);
    let (first, second) = (work.next().unwrap(), work.next().unwrap());
    blocker.go[1 - e_blocker as usize].store(true, SeqCst);
    router.wait();
    assert_eq!(
        (first.priority, first.lane, first.stolen),
        (Background, 1, false)
    );
    assert_eq!(
        (second.priority, second.lane, second.stolen),
        (Now, 1, true)
    );
}

/// Splits a job on four P-cores and returns how many beams it became.
fn beams_on_four_lanes(items: u32) -> usize {
    beams_on(&[P, P, P, P], items)
}

/// Splits a job on cores of these classes and returns how many beams it became.
fn beams_on(classes: &[CoreClass], items: u32) -> usize {
    let (k, log) = kind(1000.0, false, Duration::ZERO); // 1 µs per item
    let topology = Topology::with_classes(classes);
    let mut router = Router::with(vec![k], Policy::default(), &topology);
    router.submit(Beam::new(0, Now, 0..items));
    let events = ran(&mut router);
    assert_eq!(sorted(&log), (0..items).collect::<Vec<_>>());
    events.len()
}

#[test]
fn small_jobs_still_use_every_lane() {
    assert_eq!(beams_on_four_lanes(120), 4, "120 µs: one beam per lane");
    assert_eq!(beams_on_four_lanes(30), 1, "30 µs: too small to share");
}

#[test]
fn only_cpu_lanes_share_split_work() {
    let gpu = CoreClass::Gpu;
    assert_eq!(
        beams_on(&[P, P, P, P, gpu], 120),
        4,
        "the GPU is not a CPU lane"
    );
}

#[test]
fn few_beams_round_up_to_fill_every_lane() {
    assert_eq!(
        beams_on_four_lanes(900),
        8,
        "5 beams would leave 3 lanes idle"
    );
}

#[test]
fn idle_lanes_steal_from_a_busy_lane() {
    // Visible beams all start on the only P-core; the E-cores must steal them.
    let (k, log) = kind(1000.0, false, Duration::from_micros(2));
    let mut router = Router::with(
        vec![k],
        Policy::default(),
        &Topology::with_classes(&[P, E, E, E]),
    );
    router.submit(Beam::new(0, Now, 0..20_000));
    let events = ran(&mut router);
    let mut lanes: Vec<u16> = events.iter().map(|e| e.lane).collect();
    lanes.sort();
    lanes.dedup();
    assert!(lanes.len() >= 2, "only lanes {lanes:?} ran beams");
    assert!(events.iter().any(|e| e.stolen));
    assert_eq!(sorted(&log), (0..20_000).collect::<Vec<_>>());
}

#[test]
fn the_cost_model_learns_from_runs() {
    let (k, _) = kind(5000.0, false, Duration::ZERO); // guesses 5 µs, really ~0
    let mut router = Router::new(vec![k]);
    for _ in 0..20 {
        router.submit(Beam::new(0, Now, 0..1000));
        router.wait();
    }
    assert!(router.cost_model().per_item(0) < 1000.0);
}

/// A kind that spins `spin` per item, `slow_lanes` times longer on the
/// router's lanes than on the calling thread, with a SIMD form that
/// spins half as long; both log their ranges.
fn spinner(spin: Duration, slow_lanes: u32, simd: bool) -> (Kind, Log) {
    let log = Log::default();
    let handler = |spin: Duration| -> Handler {
        let seen = log.clone();
        Arc::new(move |items: Range<u32>| {
            let on_lane = std::thread::current()
                .name()
                .is_some_and(|n| n.starts_with("prism-lane"));
            let per = if on_lane { spin * slow_lanes } else { spin };
            let until = Instant::now() + per * items.len() as u32;
            while Instant::now() < until {}
            seen.lock().unwrap().push(items);
        })
    };
    let kind = Kind {
        name: "spinner",
        guess_ns: spin.as_nanos() as f64,
        gpu: false,
        run: handler(spin),
        simd: simd.then(|| handler(spin / 2)),
    };
    (kind, log)
}

fn four_lanes(kind: Kind) -> Router {
    Router::with(
        vec![kind],
        Policy::default(),
        &Topology::with_classes(&[P; 4]),
    )
}

#[test]
fn tiny_jobs_run_on_the_calling_thread_and_big_ones_as_beams() {
    let (k, log) = spinner(Duration::from_micros(1), 1, false);
    let mut router = four_lanes(k);
    // 10 µs of work: waking four cores would cost more than the work.
    assert_eq!(router.run(Beam::new(0, Now, 0..10), 10), Mode::One);
    // 20 ms of work: worth all four.
    assert_eq!(
        router.run(Beam::new(0, Now, 0..20_000), 20_000),
        Mode::Beams
    );
    assert_eq!(sorted(&log).len(), 20_010);
    assert_eq!(router.mode_counts(), [1, 0, 1, 0]);
}

#[test]
fn kinds_with_a_simd_form_try_all_four_modes() {
    let (k, log) = spinner(Duration::from_micros(1), 1, true);
    let mut router = four_lanes(k);
    let mut modes: Vec<Mode> = (0..8)
        .map(|_| router.run(Beam::new(0, Now, 0..4_000), 4_000))
        .collect();
    modes.sort_by_key(|&m| m as usize);
    let twice: Vec<Mode> = Mode::ALL.into_iter().flat_map(|m| [m, m]).collect();
    assert_eq!(modes, twice, "each mode is tried twice, once to warm up");
    assert_eq!(sorted(&log).len(), 8 * 4_000);
}

#[test]
fn picks_the_mode_its_timings_say_is_fastest_for_the_size() {
    let (k, _) = spinner(Duration::from_micros(1), 1, true);
    let mut router = four_lanes(k);
    // Made-up timings: SIMD halves the cost of each item, beams split it
    // four ways but cost 40 µs to start.
    for items in [100, 1_000, 10_000] {
        let n = f64::from(items);
        router.learn(0, Mode::One, items, 100.0 * n);
        router.learn(0, Mode::Simd, items, 50.0 * n);
        router.learn(0, Mode::Beams, items, 40_000.0 + 25.0 * n);
        router.learn(0, Mode::SimdBeams, items, 40_000.0 + 12.5 * n);
    }
    let mut pick = |items| router.choose(&Beam::new(0, Now, 0..items), items);
    assert_eq!(pick(200), Mode::Simd);
    assert_eq!(pick(5_000), Mode::SimdBeams);
}

#[test]
fn learns_that_beams_do_not_pay_for_a_kind() {
    // Three times slower on the lanes: beams lose even with four of them.
    let (k, _) = spinner(Duration::from_micros(1), 3 * 4, false);
    let mut router = four_lanes(k);
    let beam = Beam::new(0, Now, 0..2_000);
    let first: Vec<Mode> = (0..4).map(|_| router.run(beam, 2_000)).collect();
    let count = |m| first.iter().filter(|&&f| f == m).count();
    assert_eq!((count(Mode::One), count(Mode::Beams)), (2, 2));
    for _ in 0..5 {
        assert_eq!(router.run(beam, 2_000), Mode::One);
    }
}

#[test]
fn a_job_of_one_item_is_never_shared_out() {
    let (k, _) = spinner(Duration::from_micros(1), 1, false);
    let mut router = four_lanes(k);
    for _ in 0..3 {
        assert_eq!(router.run(Beam::new(0, Now, 0..1), 50_000), Mode::One);
    }
}

#[test]
fn a_job_inside_chosen_work_runs_in_the_mode_given() {
    let (k, log) = spinner(Duration::from_micros(1), 1, false);
    let mut router = four_lanes(k);
    assert_eq!(
        router.run_in(Beam::new(0, Now, 0..10), 10, Mode::Beams),
        Mode::Beams
    );
    assert_eq!(
        router.run_in(Beam::new(0, Now, 0..1), 1, Mode::Beams),
        Mode::One
    );
    assert_eq!(sorted(&log).len(), 11);
    assert_eq!(router.mode_counts(), [1, 0, 1, 0]);
}

#[test]
fn a_forced_mode_runs_whatever_the_predictions() {
    let (k, log) = spinner(Duration::from_micros(1), 1, false);
    let mut router = four_lanes(k);
    router.force(Some(Mode::SimdBeams));
    // No SIMD form: beams without it.
    assert_eq!(router.run(Beam::new(0, Now, 0..10), 10), Mode::Beams);
    router.force(None);
    assert_eq!(router.run(Beam::new(0, Now, 0..10), 10), Mode::One);
    assert_eq!(sorted(&log).len(), 20);
}

#[test]
fn a_new_router_starts_from_saved_timings() {
    let (k, _) = spinner(Duration::from_micros(1), 3 * 4, false);
    let mut router = four_lanes(k);
    let beam = Beam::new(0, Now, 0..2_000);
    for _ in 0..4 {
        router.run(beam, 2_000);
    }
    let mut timings = Timings::default();
    router.timings(&mut timings);
    let timings = Timings::parse(&timings.to_text());

    // A new router would try beams first: its guess is a quarter of the
    // time plus waking the lanes. With the saved timings it knows better.
    let (k, _) = spinner(Duration::from_micros(1), 3 * 4, false);
    let mut fresh = four_lanes(k);
    assert_eq!(fresh.choose(&beam, 2_000), Mode::Beams);
    let (k, _) = spinner(Duration::from_micros(1), 3 * 4, false);
    let mut taught = four_lanes(k);
    taught.use_timings(&timings);
    assert_eq!(taught.run(beam, 2_000), Mode::One);
}

#[test]
fn panic_does_not_strand_merged_ranges_or_waiters() {
    let (mut k, log) = kind(1.0, false, Duration::ZERO);
    let record = k.run.clone();
    k.run = Arc::new(move |items| {
        assert_ne!(items.start, 0);
        record(items);
    });
    let mut router = Router::new(vec![k]);
    for i in 0..2 {
        router.submit(Beam::new(0, Now, i..i + 1));
    }
    router.wait();
    assert_eq!(router.failed_ranges(), 1);
    assert_eq!(sorted(&log), vec![1]);
}

#[test]
fn crashed_beams_still_show_up() {
    let (mut k, _) = kind(1.0, false, Duration::ZERO);
    k.run = Arc::new(|items| assert_ne!(items.start, 0));
    let mut router = Router::with(vec![k], WHOLE, &Topology::with_classes(&[P, P]));
    router.submit(Beam::new(0, Now, 0..1));
    router.submit(Beam::new(0, Now, 1..2));
    let events = ran(&mut router);
    assert_eq!(events.len(), 2);
    assert_eq!(events.iter().filter(|e| e.failed).count(), 1);
}

#[test]
fn discarding_offscreen_work_preserves_visible_work() {
    let (k, log) = kind(1.0, false, Duration::ZERO);
    let mut router = Router::new(vec![k]);
    router.submit(Beam::new(0, Now, 0..1));
    router.submit(Beam::new(0, Soon, 1..100).with(OFFSCREEN));
    assert_eq!(router.discard_delayed(), 1);
    assert_eq!(router.release_delayed(), 0);
    router.wait();
    assert_eq!(sorted(&log), vec![0]);
}

#[test]
fn zero_cost_batches_are_bounded_and_lossless() {
    let (k, log) = kind(0.0, false, Duration::ZERO);
    let mut router = Router::new(vec![k]);
    for i in 0..3000 {
        router.submit(Beam::new(0, Now, i..i + 1));
    }
    let events = ran(&mut router);
    assert!(events.iter().all(|e| e.parts <= 1024));
    assert_eq!(sorted(&log), (0..3000).collect::<Vec<_>>());
}

#[test]
fn missing_cpu_and_zero_split_limit_keep_the_job_whole() {
    for classes in [&[][..], &[CoreClass::Gpu][..]] {
        let (k, log) = kind(500.0, false, Duration::ZERO);
        let policy = Policy {
            max_split: 0,
            ..WHOLE
        };
        let mut router = Router::with(vec![k], policy, &Topology::with_classes(classes));
        router.submit(Beam::new(0, Now, 10..50));
        router.wait();
        assert_eq!(router.lanes().len(), 2);
        assert_eq!(sorted(&log), (10..50).collect::<Vec<_>>());
        assert_eq!(log.lock().unwrap().len(), 1);
    }
}

#[test]
fn merging_keeps_each_priority_and_range() {
    let (k, log) = kind(1.0, false, Duration::ZERO);
    let mut router = Router::new(vec![k]);
    router.submit(Beam::new(0, Background, 0..3));
    router.submit(Beam::new(0, Now, 3..5));
    let events = ran(&mut router);
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .any(|e| e.priority == Background && e.items == 3)
    );
    assert!(events.iter().any(|e| e.priority == Now && e.items == 2));
    assert_eq!(sorted(&log), (0..5).collect::<Vec<_>>());
}

#[test]
fn one_thread_runs_every_beam_on_the_caller() {
    let threads = Arc::new(Mutex::new(Vec::new()));
    let seen = threads.clone();
    let (mut k, log) = kind(1.0, false, Duration::ZERO);
    let logged = k.run.clone();
    k.run = Arc::new(move |items| {
        seen.lock().unwrap().push(std::thread::current().id());
        logged(items);
    });
    let small = Policy {
        beam_ns: 1.0,
        max_split: 8,
        ..WHOLE
    };
    let mut router = Router::with(vec![k], small, &Topology::one_thread());
    assert_eq!(router.lanes().len(), 2, "one CPU lane and the GPU lane");
    router.submit(Beam::new(0, Background, 0..10));
    router.submit(Beam::new(0, Now, 10..100));
    let events = ran(&mut router);
    assert!(events.len() > 1, "the work was split into beams");
    assert_eq!(sorted(&log), (0..100).collect::<Vec<_>>());
    let me = std::thread::current().id();
    assert!(threads.lock().unwrap().iter().all(|&t| t == me));
    // Visible work runs before background work.
    assert_eq!(log.lock().unwrap()[0].start, 10);
}
