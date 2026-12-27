// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The scripts in `tests/js` must print exactly what Node 22 printed
//! (saved next to each script as `.out`). Together they run every
//! instruction in the table at least once.

mod common;

use prism_js::trail::{Event, decode};
use prism_js::{BufferHost, Options, TrailLevel, ops::TABLE, record};
use std::collections::HashSet;

#[test]
fn every_script_prints_what_node_prints() {
    let mut failed = Vec::new();
    for (name, source, expected) in common::corpus() {
        let got = common::run(&source);
        if got != expected {
            failed.push(format!("{name}:\n--- got\n{got}--- expected\n{expected}"));
        }
        let late = common::run_with(&source, Options { lazy: true, ..Options::default() });
        if late != expected {
            failed.push(format!("{name}, compiled late:\n--- got\n{late}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn every_instruction_runs() {
    let mut ran = HashSet::new();
    let corpus = common::corpus().into_iter().map(|(_, source, _)| (source, false));
    // One that others follow, as on a page.
    for (source, share) in corpus.chain([("const one = 1; one".to_owned(), true)]) {
        let opts = Options { trail: TrailLevel::Full, share, ..Options::default() };
        let (mut vm, _) = common::engine(opts);
        let _ = vm.run(&source);
        let names: Vec<_> = common::instructions(&vm);
        let file = vm.trail_file(&source);
        for e in decode(&file.events).expect("trail decodes") {
            if let Event::Step { func, pc } = e {
                // The library's own functions are not listed.
                if func > 1 << 30 {
                    continue;
                }
                let at = names
                    .iter()
                    .find(|(f, p, _, _)| *f == func && *p == pc as usize)
                    .expect("step is at an instruction");
                ran.insert(at.2.clone());
            }
        }
    }
    let missing: Vec<_> = TABLE.iter().map(|i| i.name).filter(|n| !ran.contains(*n)).collect();
    assert!(missing.is_empty(), "never ran: {missing:?}");
}

#[test]
fn full_trail_has_one_step_per_instruction() {
    let (_, file) = record(
        "let a = 1; a = a + 2;",
        Box::new(BufferHost::default()),
        Options { trail: TrailLevel::Full, ..Options::default() },
    );
    let steps = decode(&file.events)
        .expect("decodes")
        .iter()
        .filter(|e| matches!(e, Event::Step { .. }))
        .count();
    // LoadInt, Add, Mov (the script's value), Ret. The 2 waits in a
    // constant register, so it needs no instruction of its own.
    assert_eq!(steps, 4);
}
