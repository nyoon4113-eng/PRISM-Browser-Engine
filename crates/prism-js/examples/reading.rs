// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How long scripts take to read, to compile and to start:
//! `reading FILE...`.

use prism_js::{BufferHost, Engine, Options};
use std::time::Instant;

fn main() {
    for file in std::env::args().skip(1) {
        let source = std::fs::read_to_string(&file).expect("a script");
        let start = Instant::now();
        let read = prism_js::parser::parse(&source);
        let parsed = start.elapsed();
        drop(read);
        let mut vm = Engine::new(
            Box::new(BufferHost::default()),
            Options { lazy: std::env::var("LAZY").is_ok(), ..Options::default() },
        );
        let start = Instant::now();
        let done = vm.run(&source);
        println!(
            "{file}: {} KB, read in {parsed:?}, in all {:?} ({})",
            source.len() / 1024,
            start.elapsed(),
            if done.is_ok() { "ran" } else { "stopped" }
        );
    }
}
