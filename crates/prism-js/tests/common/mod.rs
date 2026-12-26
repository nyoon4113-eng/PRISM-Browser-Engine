// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Helpers shared by the integration tests.

#![allow(dead_code)] // Each test file uses a different part of this.

use prism_js::{Answer, Ask, Engine, Host, Layout, NodeId, Options, Rect};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

/// A fake browser: it keeps what the script prints and every layout
/// question it is asked. Node `n` is `10 * n` pixels wide, and the
/// element with id `"n7"` is node 7.
#[derive(Clone, Default)]
pub struct Fake {
    pub out: Rc<RefCell<String>>,
    pub calls: Rc<RefCell<Vec<(NodeId, Layout)>>>,
}

impl Host for Fake {
    fn print(&mut self, line: &str) {
        let mut out = self.out.borrow_mut();
        out.push_str(line);
        out.push('\n');
    }
    fn refract(&mut self, node: NodeId, q: Layout) -> Rect {
        self.calls.borrow_mut().push((node, q));
        Rect { x: 1.0, y: 2.0, width: 10.0 * node as f64, height: 5.0 }
    }
    fn page(&mut self, ask: Ask) -> Answer {
        match ask {
            Ask::ById(id) => {
                let node = id.strip_prefix('n').and_then(|n| n.parse().ok());
                node.map_or(Answer::Nothing, Answer::Node)
            }
            _ => Answer::Nothing,
        }
    }
}

/// An engine with a fake host.
pub fn engine(opts: Options) -> (Engine, Fake) {
    let host = Fake::default();
    (Engine::new(Box::new(host.clone()), opts), host)
}

/// Runs a script and returns what it printed, followed by the uncaught
/// error, if there was one (the way the command line shows it).
pub fn run(source: &str) -> String {
    run_with(source, Options::default())
}

pub fn run_with(source: &str, opts: Options) -> String {
    let (mut vm, host) = engine(opts);
    let result = vm.run(source);
    let mut out = host.out.borrow().clone();
    if let Err(e) = result {
        out.push_str(&format!("{e}\n"));
    }
    out
}

/// Runs a script and formats its result the way `console.log` would.
pub fn eval(source: &str) -> String {
    let (mut vm, _) = engine(Options::default());
    match vm.run(source) {
        Ok(v) => vm.display(v),
        Err(e) => e.to_string(),
    }
}

/// The scripts in `tests/js`: (name, source, the output Node 22 printed).
pub fn corpus() -> Vec<(String, String, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/js");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("tests/js")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "js"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let read =
                |p: &PathBuf| std::fs::read_to_string(p).expect("readable").replace("\r\n", "\n");
            let name = p.file_name().expect("name").to_string_lossy().into_owned();
            (name, read(&p), read(&p.with_extension("out")))
        })
        .collect()
}

/// Reads the disassembly into (function id, byte offset, instruction name)
/// for every instruction.
pub fn instructions(vm: &Engine) -> Vec<(u32, usize, String, String)> {
    let mut out = Vec::new();
    let mut func = 0;
    for line in vm.disassemble().lines() {
        if let Some(rest) = line.strip_prefix("function ") {
            let id = rest.split("(id ").nth(1).expect("id");
            func = id[..id.find(',').expect(",")].parse().expect("number");
            continue;
        }
        let mut words = line.split_whitespace();
        if let (Some(at), Some(name)) = (words.next(), words.next())
            && let Ok(at) = at.parse::<usize>()
        {
            let colors = line.split("; ").nth(1).unwrap_or("").to_string();
            out.push((func, at, name.to_string(), colors));
        }
    }
    out
}
