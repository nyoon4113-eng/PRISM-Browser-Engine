// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Opens a page as a browser does, lets its scripts work for some seconds,
//! and says what came of it: `site ADDRESS [SECONDS] [SCRIPT]`.

use prism_engine::{Engine, Parts, glow};
use prism_net::{Fetcher, typed};
use prism_text::TextShaper;
use std::sync::Arc;

#[global_allocator]
static MEMORY: mimalloc::MiMalloc = mimalloc::MiMalloc;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let url = typed(&args[0]).expect("an address");
    let seconds = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(8.0);
    let parts = Parts {
        shaper: Arc::new(TextShaper::default()),
        beams: false,
        script: Some(glow()),
    };
    let mut engine = Engine::new(parts, [1280.0, 800.0]);
    let start = Instant::now();
    let net = Fetcher::new();
    if let Err(e) = engine.open(&net, &url) {
        return println!("did not open: {e}");
    }
    println!(
        "opened in {:?}, {} bytes of words",
        start.elapsed(),
        engine.text(1 << 20).len()
    );
    // A script to run before the page's own timers and files.
    if let Ok(first) = std::env::var("FIRST") {
        let _ = engine.run_script(&first);
    }
    let start = Instant::now();
    let (mut turns, mut longest) = (0, Duration::ZERO);
    let (mut words, mut looked) = (engine.text(1 << 20).len(), 0.0);
    let mut coming = engine.fetch_pictures(&net);
    while start.elapsed().as_secs_f64() < seconds {
        if let Some(some) = &mut coming {
            engine.take_pictures(some, Duration::ZERO);
        }
        if coming.as_ref().is_none_or(|c| c.done()) {
            coming = engine.fetch_pictures(&net);
        }
        let now = start.elapsed().as_secs_f64() * 1000.0;
        let Some(next) = engine.next_tick().or(coming.as_ref().map(|_| now + 10.0)) else {
            break;
        };
        if next > now {
            std::thread::sleep(Duration::from_secs_f64(((next - now) / 1000.0).min(0.05)));
            continue;
        }
        let turn = Instant::now();
        engine.tick(now);
        if engine.changed() {
            engine.frame();
        }
        if now > looked + 100.0 {
            looked = now;
            let now_there = engine.text(1 << 20).len();
            if now_there != std::mem::replace(&mut words, now_there) {
                println!("  after {now:.0} ms: {now_there} bytes of words");
            }
        }
        turns += 1;
        longest = longest.max(turn.elapsed());
    }
    if let Some(script) = args.get(2) {
        let _ = engine.run_script(script);
    }
    let console = engine.take_console();
    println!(
        "ran {:?}: {turns} turns, the longest {longest:?}",
        start.elapsed()
    );
    println!("wants {:?}", engine.take_wants());
    println!("--- console, {} lines", console.len());
    for line in console.iter().take(40) {
        println!(
            "{}",
            line.chars()
                .take(if line.contains("URLdata") {
                    usize::MAX
                } else {
                    600
                })
                .collect::<String>()
        );
    }
    let words = engine.text(1 << 20);
    println!("--- {} bytes of words", words.len());
    println!("{}", words.chars().take(1500).collect::<String>());
}
