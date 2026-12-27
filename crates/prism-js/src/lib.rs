// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM JS: PRISM's JavaScript engine.
//!
//! PRISM JS runs code at "light levels". This crate has the first one,
//! **Glow**: a register bytecode interpreter that starts instantly. Later
//! levels (Ray blocks, Focus) must give exactly the same results as Glow.
//!
//! The pipeline is: source text → [`lexer`] → [`parser`] (syntax tree)
//! → [`compiler`] (bytecode, defined by the one instruction table in
//! [`ops`]) → Glow, the interpreter generated from that same table.
//!
//! Three PRISM features are built in:
//!
//! - **Rainbow typing** ([`feedback`]): instructions record the type
//!   "colors" they see.
//! - **Light Trail** ([`trail`]): a run can be recorded, replayed
//!   exactly, and scrubbed like a video.
//! - **Refraction** ([`host`]): every layout read goes through one host
//!   function.
//!
//! ```
//! use prism_js::{BufferHost, Engine, Options};
//! let mut vm = Engine::new(Box::new(BufferHost::default()), Options::default());
//! let v = vm.run("let a = [1, 2]; a.push(3); a.length").unwrap();
//! assert_eq!(v.as_num(), 3.0);
//! ```

pub mod ast;
mod big;
mod builtins;
mod bytes;
mod collections;
pub mod compiler;
mod convert;
mod date;
mod disasm;
mod engine;
mod events;
pub mod feedback;
mod focus;
mod heap;
pub mod host;
mod iter;
mod json;
pub mod lexer;
mod node;
mod object;
pub mod ops;
mod pack;
mod page;
pub mod parser;
mod pause;
mod props;
mod ray;
pub mod ready;
mod regex;
mod spark;
mod text;
pub mod trail;
pub mod value;
#[cfg_attr(not(feature = "wasm"), path = "nowasm.rs")]
mod wasm;

pub use engine::{Abort, Engine, Options};
pub use feedback::SlotFeedback;
pub use host::{
    Answer, Ask, BufferHost, DOCUMENT, Given, Host, Layout, NodeId, Rect, StdHost, Step,
};
pub use lexer::SyntaxError;
pub use trail::{TrailFile, TrailLevel};
pub use value::Value;

use engine::Throw;
use std::fmt;

/// Why a script stopped with an error.
#[derive(Clone, Debug, PartialEq)]
pub enum JsError {
    /// The script could not be parsed or compiled.
    Syntax(SyntaxError),
    /// A value was thrown and not caught. The text is what Node would
    /// print: the error's stack, or the thrown value.
    Uncaught(String),
    /// The script ran past its fuel or memory limit.
    Aborted(Abort),
}

impl fmt::Display for JsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JsError::Syntax(e) => write!(f, "{e}"),
            JsError::Uncaught(s) => write!(f, "Uncaught {s}"),
            JsError::Aborted(Abort::OutOfFuel) => write!(f, "stopped: the script ran too long"),
            JsError::Aborted(Abort::OutOfMemory) => {
                write!(f, "stopped: the script used too much memory")
            }
        }
    }
}

impl Engine {
    /// Runs a script and returns the value of its last expression
    /// statement (or `undefined`).
    pub fn run(&mut self, source: &str) -> Result<Value, JsError> {
        let ast = ready::script(source).map_err(JsError::Syntax)?;
        let main = compiler::compile_shared(
            &mut self.heap,
            &ast,
            self.funcs.len() as u32,
            self.opts.share,
        )
        .map_err(JsError::Syntax)?;
        self.register(&main);
        // As in a browser's console, it may declare a name once more.
        self.again = true;
        let result = self.run_func(main, Value::UNDEFINED, self.global, &[], false);
        self.again = false;
        self.end_turn();
        self.finish(result)
    }

    /// Calls a JavaScript function value from Rust.
    pub fn call(&mut self, f: Value, this: Value, args: &[Value]) -> Result<Value, JsError> {
        let result = self.call_value(f, this, args);
        self.finish(result)
    }

    /// After a script, a listener or a timer: does what promises wait for.
    /// Errors nobody caught go to the console.
    pub(crate) fn end_turn(&mut self) {
        // What the page is told of can leave more to do.
        for _ in 0..100 {
            let errors = self.run_jobs();
            if errors.is_empty() {
                return;
            }
            for e in errors {
                if let Throw::Value(v) = e
                    && self.complain_of_promise(v)
                {
                    continue;
                }
                if let Err(e) = self.finish(Err(e)) {
                    self.print(&format!("{e} (in promise)"));
                }
            }
        }
    }

    pub(crate) fn finish(&mut self, result: Result<Value, Throw>) -> Result<Value, JsError> {
        match result {
            Ok(v) => Ok(v),
            Err(Throw::Abort(a)) => Err(JsError::Aborted(a)),
            Err(Throw::Value(v)) => {
                let stack = self.get_named(v, heap::A_STACK).unwrap_or(Value::UNDEFINED);
                let text = if v.is_obj() && stack.is_str() {
                    self.to_rust_string(stack).unwrap_or_default()
                } else {
                    builtins::inspect(self, v, 1, &mut Vec::new())
                };
                Err(JsError::Uncaught(text))
            }
        }
    }

    /// Reads a global variable.
    pub fn global(&mut self, name: &str) -> Value {
        let a = self.heap.atom(name);
        self.get_global(a, false).unwrap_or(Value::UNDEFINED)
    }

    /// Sets a global variable.
    pub fn set_global(&mut self, name: &str, v: Value) {
        let a = self.heap.atom(name);
        let _ = self.set_global_atom(a, v);
    }

    /// Makes a handle for DOM node `id`, to hand to scripts. Reading its
    /// layout properties asks the host through Refraction.
    pub fn node(&mut self, id: NodeId) -> Value {
        self.node_value(id)
    }

    /// Makes a string value.
    pub fn string(&mut self, s: &str) -> Value {
        self.str_value(s)
    }

    /// Formats a value the way `console.log` would.
    pub fn display(&mut self, v: Value) -> String {
        if v.is_str() {
            self.to_rust_string(v).unwrap_or_default()
        } else {
            builtins::inspect(self, v, 0, &mut Vec::new())
        }
    }

    /// Runs the garbage collector now. Returns how many objects and
    /// strings it freed.
    pub fn collect(&mut self) -> (usize, usize) {
        self.collect_garbage(self.reg_top())
    }

    /// How many objects are alive (or not yet collected).
    pub fn live_objects(&self) -> usize {
        self.heap.objs.iter().filter(|o| o.is_some()).count()
    }

    /// The names and ids of every function compiled from scripts.
    pub fn functions(&self) -> Vec<(u32, String)> {
        let own = &self.funcs[self.library_end as usize..];
        own.iter().filter(|f| !f.library).map(|f| (self.script_id(f), f.name.clone())).collect()
    }

    /// Answers questions about the page and its layout with the answers recorded in `file`, in
    /// order, instead of asking the host. Replay uses this.
    pub fn use_recorded_layout(&mut self, file: &TrailFile) -> Result<(), String> {
        let mut saved = host::Replay::default();
        for event in trail::decode(&file.events)? {
            match event {
                trail::Event::Refract { answer, .. } => {
                    saved.layout.push_back(f64::from_bits(answer));
                }
                trail::Event::Page(answer) => saved.page.push_back(answer),
                _ => {}
            }
        }
        self.replaying = Some(saved);
        Ok(())
    }

    /// How many times Glow has handed a loop to Ray code.
    pub fn ray_runs(&self) -> u64 {
        self.ray_runs
    }

    /// How many calls ran as Focus code (number-only functions).
    pub fn focus_runs(&self) -> u64 {
        self.focus_runs
    }

    /// The Light Trail recorded so far, ready to save.
    pub fn trail_file(&self, source: &str) -> TrailFile {
        TrailFile {
            level: self.trail.level,
            seed: self.opts.seed,
            feedback: self.feedback_wanted,
            source_hash: trail::source_hash(source),
            fuel: self.opts.fuel,
            memory_limit: self.opts.memory_limit as u64,
            max_depth: self.opts.max_depth as u64,
            warm_up: self.opts.warm_up as u64,
            output: self.trail.output.clone(),
            ending: String::new(),
            events: self.trail.bytes.clone(),
        }
    }
}

/// Whether `source` is written in JavaScript that PRISM JS does not have yet,
/// so none of it would run.
pub fn is_beyond(source: &str) -> bool {
    parser::parse(source).is_err_and(|e| e.message.contains("not supported yet"))
}

/// Runs `source` with Light Trail on and returns the result and the trail.
/// The host answers `console.log` and layout questions; its answers are
/// recorded, so the trail replays without it.
pub fn record(
    source: &str,
    host: Box<dyn Host>,
    mut opts: Options,
) -> (Result<Value, JsError>, TrailFile) {
    if opts.trail == TrailLevel::Off {
        opts.trail = TrailLevel::Summary;
    }
    let mut vm = Engine::new(host, opts);
    let r = vm.run(source);
    let mut file = vm.trail_file(source);
    file.ending = r.as_ref().err().map(|e| e.to_string()).unwrap_or_default();
    (r, file)
}

/// Replays a trail: runs `source` again with the trail's settings, limits
/// and layout answers, and checks that the output, the ending and every
/// event match.
pub fn replay(source: &str, saved: &TrailFile) -> Result<(), String> {
    if saved.source_hash != trail::source_hash(source) {
        return Err("this trail was recorded for a different script".into());
    }
    let opts = Options {
        seed: saved.seed,
        feedback: saved.feedback,
        trail: saved.level,
        fuel: saved.fuel,
        memory_limit: saved.memory_limit as usize,
        max_depth: saved.max_depth as usize,
        warm_up: saved.warm_up as u32,
        ray: true,
        lazy: false,
        share: false,
    };
    let events = trail::decode(&saved.events)?;
    let mut vm = Engine::new(Box::new(BufferHost::default()), opts);
    vm.use_recorded_layout(saved)?;
    let r = vm.run(source);
    let mut again = vm.trail_file(source);
    again.ending = r.err().map(|e| e.to_string()).unwrap_or_default();
    if again.output != saved.output || again.ending != saved.ending {
        return Err(format!(
            "the output differs:\n--- recorded\n{}{}\n--- replayed\n{}{}",
            saved.output, saved.ending, again.output, again.ending
        ));
    }
    if again.events != saved.events {
        let b = trail::decode(&again.events)?;
        let at =
            events.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(events.len().min(b.len()));
        return Err(format!(
            "the trail differs at event {at}: recorded {:?}, replayed {:?}",
            events.get(at),
            b.get(at)
        ));
    }
    Ok(())
}
