// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A made-up web page that asks the router for work every frame.

use prism_core::{
    Beam, CACHED, Core, CostModel, Event, Handler, Kind, OFFSCREEN, Priority, Router,
};
use std::hint::black_box;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use Priority::*;

/// One page frame: the page asks for its work this often.
const FRAME: Duration = Duration::from_millis(33);
/// Delayed (off-screen) beams are released this often, as if you scrolled.
const SCROLL_EVERY: u32 = 45;

/// The kinds of work: name, first guess in ns per item, GPU-capable,
/// and how many rounds of arithmetic one item really costs.
const KINDS: [(&str, f64, bool, u32); 7] = [
    ("parse", 400.0, false, 150),
    ("style", 1000.0, false, 300),
    ("layout", 1500.0, false, 450),
    ("paint", 2000.0, true, 300),
    ("image", 3000.0, false, 900),
    ("script", 2500.0, false, 700),
    ("event", 800.0, false, 200),
];

/// One job the page asks for: kind, queue, items, flags, every how many
/// frames, and how many copies.
type Ask = (u16, Priority, u32, u8, u32, u32);

const PAGE: [Ask; 8] = [
    (0, Now, 3000, CACHED, 1, 1), // parse: cached from the last visit, skipped
    (1, Now, 10000, 0, 1, 1),     // style the visible elements
    (2, Soon, 6000, 0, 1, 1),     // lay out what is about to scroll in
    (3, Now, 8000, 0, 2, 1),      // paint tiles: big enough for the GPU lane
    (4, Background, 3000, 0, 3, 1), // decode images
    (4, Background, 2000, OFFSCREEN, 2, 1), // images far below: delayed
    (5, Junk, 2500, 0, 4, 1),     // a tracker script
    (6, Now, 4, 0, 1, 30),        // tiny event handlers: merged
];

/// Knobs the window turns while the page runs.
pub struct Controls {
    /// Work per frame, in percent of the page above.
    pub load: AtomicU32,
    pub paused: AtomicBool,
    /// Set to release the delayed beams now.
    pub scroll: AtomicBool,
}

/// The newest finished frame: its number, and when its work began and ended.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Frame {
    pub number: u32,
    pub start_ns: u64,
    pub end_ns: u64,
}

/// What the window needs to draw the router at work.
pub struct Feed {
    pub frame: Arc<Mutex<Frame>>,
    pub events: Receiver<Event>,
    pub lanes: Vec<Core>,
    pub kinds: Vec<&'static str>,
    pub guesses: Vec<f64>,
    pub cost: Arc<CostModel>,
    pub epoch: Instant,
}

/// Starts the page on its own thread.
pub fn start(controls: Arc<Controls>) -> Feed {
    let kinds = KINDS.iter().map(|&(name, guess_ns, gpu, rounds)| {
        let run: Handler = Arc::new(move |items: Range<u32>| {
            items.for_each(|i| {
                black_box(work(i, rounds));
            })
        });
        Kind {
            name,
            guess_ns,
            gpu,
            run,
            simd: None,
        }
    });
    let mut router = Router::new(kinds.collect());
    let feed = Feed {
        frame: Arc::default(),
        events: router.take_events().expect("events are taken once"),
        lanes: router.lanes().to_vec(),
        kinds: KINDS.iter().map(|k| k.0).collect(),
        guesses: KINDS.iter().map(|k| k.1).collect(),
        cost: router.cost_model(),
        epoch: router.epoch(),
    };
    let frame = feed.frame.clone();
    std::thread::spawn(move || run(router, &controls, &frame));
    feed
}

fn run(mut router: Router, controls: &Controls, last: &Mutex<Frame>) {
    let mut frame = 0u32;
    loop {
        frame = frame.wrapping_add(1);
        let start = Instant::now();
        while controls.paused.load(Relaxed) {
            std::thread::sleep(FRAME);
        }
        let start_ns = router.epoch().elapsed().as_nanos() as u64;
        let load = f64::from(controls.load.load(Relaxed)) / 100.0;
        for &(kind, priority, items, flags, every, copies) in &PAGE {
            if !frame.is_multiple_of(every) {
                continue;
            }
            let items = ((f64::from(items) * load) as u32).max(1);
            for copy in 0..copies {
                router.submit(
                    Beam::new(kind, priority, copy * items..(copy + 1) * items).with(flags),
                );
            }
        }
        if controls.scroll.swap(false, Relaxed) || frame.is_multiple_of(SCROLL_EVERY) {
            router.release_delayed();
        }
        router.wait();
        let end_ns = router.epoch().elapsed().as_nanos() as u64;
        *last.lock().unwrap_or_else(|e| e.into_inner()) = Frame {
            number: frame,
            start_ns,
            end_ns,
        };
        std::thread::sleep(FRAME.saturating_sub(start.elapsed()));
    }
}

/// Stand-in for real engine work: a fixed amount of arithmetic per item.
fn work(item: u32, rounds: u32) -> u64 {
    let mut x = u64::from(item) | 1;
    for _ in 0..rounds {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    x
}
