// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Light Trail: recording, saving, replaying and scrubbing runs.

mod common;

use prism_js::trail::{Event, decode, scrub};
use prism_js::{BufferHost, Options, TrailFile, TrailLevel, record, replay};

fn at(level: TrailLevel) -> Options {
    Options { trail: level, ..Options::default() }
}

#[test]
fn every_corpus_script_replays_exactly() {
    for level in [TrailLevel::Summary, TrailLevel::Full] {
        for (name, source, _) in common::corpus() {
            let (_, file) = record(&source, Box::new(BufferHost::default()), at(level));
            let saved = TrailFile::from_bytes(&file.to_bytes()).expect("reads back");
            assert_eq!(saved, file, "{name}");
            replay(&source, &saved).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
}

#[test]
fn summary_records_calls_and_new_colors() {
    let src = "function sq(x) { return x * x } sq(2); sq(3); sq(0.5)";
    let (_, file) = record(src, Box::new(BufferHost::default()), at(TrailLevel::Summary));
    let events = decode(&file.events).expect("decodes");
    let enters = events.iter().filter(|e| matches!(e, Event::Enter { .. })).count();
    let leaves = events.iter().filter(|e| matches!(e, Event::Leave { .. })).count();
    assert_eq!((enters, leaves), (4, 4)); // The script and three calls.
    let colors: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Colors { func: 1, colors, .. } => Some(*colors),
            _ => None,
        })
        .collect();
    // `x * x` saw int, int on the first call, then decimal on the third.
    assert_eq!(colors, vec![1, 1, 3, 3]);
    assert!(events.iter().all(|e| !matches!(e, Event::Step { .. })));
}

#[test]
fn trail_off_records_nothing() {
    let (mut vm, _) = common::engine(Options::default());
    vm.run("function f() {} f(); console.log(1)").expect("runs");
    let file = vm.trail_file("");
    assert!(file.events.is_empty() && file.output.is_empty());
}

#[test]
fn seeded_random_repeats_and_the_seed_is_saved() {
    let src = "console.log(Math.random(), Math.random())";
    let (_, a) = record(src, Box::new(BufferHost::default()), at(TrailLevel::Summary));
    let (_, b) = record(src, Box::new(BufferHost::default()), at(TrailLevel::Summary));
    assert_eq!(a.output, b.output);
    let other = Options { seed: 7, ..at(TrailLevel::Summary) };
    let (_, c) = record(src, Box::new(BufferHost::default()), other.clone());
    assert_ne!(a.output, c.output);
    // Replaying uses the trail's seed, not the one passed in.
    replay(src, &c).expect("same run");
}

#[test]
fn replay_notices_changes() {
    let src = "function f(x) { return x + 1 } console.log(f(1))";
    let (_, file) = record(src, Box::new(BufferHost::default()), at(TrailLevel::Summary));
    let err = replay("console.log(3)", &file).unwrap_err();
    assert!(err.contains("different script"), "{err}");
    let mut wrong = file.clone();
    wrong.output = "3\n".into();
    assert!(replay(src, &wrong).unwrap_err().contains("output"));
    let mut wrong = file.clone();
    wrong.events.pop();
    assert!(replay(src, &wrong).is_err());
    assert!(TrailFile::from_bytes(b"not a trail").is_err());
}

#[test]
fn errors_and_aborts_replay_too() {
    for src in [
        "function f() { throw new Error('x') } try { f() } catch (e) { console.log(e.stack) } f()",
        "let n = 0; while (true) n++",
    ] {
        let opts = Options { fuel: 5_000, ..at(TrailLevel::Summary) };
        let (r, file) = record(src, Box::new(BufferHost::default()), opts.clone());
        assert!(r.is_err());
        replay(src, &file).expect("same run");
    }
}

#[test]
fn scrubbing_shows_the_call_stack_at_any_point() {
    let src = "function a() { b() } function b() {} a()";
    let (_, file) = record(src, Box::new(BufferHost::default()), at(TrailLevel::Summary));
    let events = decode(&file.events).expect("decodes");
    let stacks: Vec<_> = (0..=events.len()).map(|n| scrub(&events, n)).collect();
    assert!(stacks.contains(&vec![0, 1, 2]), "{stacks:?}"); // script > a > b
    assert_eq!(stacks.last(), Some(&vec![]));
}

#[test]
fn layout_answers_are_recorded_and_given_back_on_replay() {
    let src = "console.log(el.offsetWidth, el.getBoundingClientRect().height, el.scrollTop)";
    // The first run asks a host that knows the layout.
    let (mut vm, _) = common::engine(at(TrailLevel::Summary));
    let n = vm.node(8);
    vm.set_global("el", n);
    vm.run(src).expect("runs");
    let file = vm.trail_file(src);
    // The replay's host knows no layout (it answers 0), so the numbers can
    // only come from the trail.
    let mut again = prism_js::Engine::new(Box::new(BufferHost::default()), at(TrailLevel::Summary));
    let n = again.node(8);
    again.set_global("el", n);
    again.use_recorded_layout(&file).expect("decodes");
    again.run(src).expect("runs");
    let replayed = again.trail_file(src);
    assert_eq!(replayed.output, file.output);
    assert_ne!(file.output, "0 0 0\n");
    assert_eq!(replayed.events, file.events);
}

#[test]
fn replay_uses_the_saved_limits() {
    let src = "let n = 0; while (true) n++";
    let opts = Options { fuel: 5_000, ..at(TrailLevel::Summary) };
    let (_, file) = record(src, Box::new(BufferHost::default()), opts);
    let saved = TrailFile::from_bytes(&file.to_bytes()).expect("reads back");
    assert_eq!(saved.fuel, 5_000);
    assert!(saved.ending.contains("ran too long"), "{}", saved.ending);
    replay(src, &saved).expect("stops at the same point");
}

#[test]
fn many_functions_round_trip() {
    // Function ids past 15 take more than one byte in the trail.
    let src: String = (0..40).map(|k| format!("function f{k}() {{}} f{k}();")).collect();
    let (_, file) = record(&src, Box::new(BufferHost::default()), at(TrailLevel::Summary));
    let events = decode(&file.events).expect("decodes");
    let entered: Vec<u32> = events
        .iter()
        .filter_map(|e| match e {
            Event::Enter { func, .. } => Some(*func),
            _ => None,
        })
        .collect();
    assert_eq!(entered, (0..=40).collect::<Vec<u32>>());
    assert_eq!(scrub(&events, events.len()), Vec::<u32>::new());
}
