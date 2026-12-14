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
mod builtins;
pub mod compiler;
mod convert;
mod disasm;
mod engine;
pub mod feedback;
mod heap;
pub mod host;
pub mod lexer;
pub mod ops;
pub mod parser;
pub mod trail;
pub mod value;

pub use engine::{Abort, Engine, Options};
pub use feedback::SlotFeedback;
pub use host::{BufferHost, Host, Layout, NodeId, Rect, StdHost};
pub use lexer::SyntaxError;
pub use trail::{TrailFile, TrailLevel};
pub use value::Value;

use engine::Throw;
use heap::Kind;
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
        let ast = parser::parse(source).map_err(JsError::Syntax)?;
        let main = compiler::compile(&mut self.heap, &ast, self.funcs.len() as u32)
            .map_err(JsError::Syntax)?;
        self.register(&main);
        let result = self.run_func(main, Value::UNDEFINED, self.global, &[], false);
        self.finish(result)
    }

    /// Calls a JavaScript function value from Rust.
    pub fn call(&mut self, f: Value, this: Value, args: &[Value]) -> Result<Value, JsError> {
        let result = self.call_value(f, this, args);
        self.finish(result)
    }

    fn finish(&mut self, result: Result<Value, Throw>) -> Result<Value, JsError> {
        self.regs.truncate(
            self.frames
                .last()
                .map_or(0, |f| f.base + f.func.regs as usize),
        );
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
        self.set_global_atom(a, v);
    }

    /// Makes a handle for DOM node `id`, to hand to scripts. Reading its
    /// layout properties asks the host through Refraction.
    pub fn node(&mut self, id: NodeId) -> Value {
        self.heap.new_obj(self.intr.node, Kind::Node(id))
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

    /// Changes the memory limit, in bytes.
    pub fn set_memory_limit(&mut self, bytes: usize) {
        self.opts.memory_limit = bytes;
    }

    /// Runs the garbage collector now. Returns how many objects and
    /// strings it freed.
    pub fn collect(&mut self) -> (usize, usize) {
        self.collect_garbage(self.regs.len())
    }

    /// How many objects are alive (or not yet collected).
    pub fn live_objects(&self) -> usize {
        self.heap.objs.iter().filter(|o| o.is_some()).count()
    }

    /// The names and ids of every compiled function.
    pub fn functions(&self) -> Vec<(u32, String)> {
        self.funcs.iter().map(|f| (f.id, f.name.clone())).collect()
    }

    /// The Light Trail recorded so far, ready to save.
    pub fn trail_file(&self, source: &str) -> TrailFile {
        TrailFile {
            level: self.trail.level,
            seed: self.opts.seed,
            feedback: self.feedback_on,
            source_hash: trail::source_hash(source),
            output: self.trail.output.clone(),
            events: self.trail.bytes.clone(),
        }
    }
}

/// Runs `source` with Light Trail on and returns the result and the trail.
pub fn record(source: &str, mut opts: Options) -> (Result<Value, JsError>, TrailFile) {
    if opts.trail == TrailLevel::Off {
        opts.trail = TrailLevel::Summary;
    }
    let mut vm = Engine::new(Box::new(BufferHost::default()), opts);
    let r = vm.run(source);
    (r, vm.trail_file(source))
}

/// Replays a trail: runs `source` again with the trail's settings and
/// checks that the output and every event match. `opts` gives the limits.
pub fn replay(source: &str, saved: &TrailFile, opts: Options) -> Result<(), String> {
    if saved.source_hash != trail::source_hash(source) {
        return Err("this trail was recorded for a different script".into());
    }
    let opts = Options {
        seed: saved.seed,
        feedback: saved.feedback,
        trail: saved.level,
        ..opts
    };
    let (_, again) = record(source, opts);
    if again.output != saved.output {
        return Err(format!(
            "the output differs:\n--- recorded\n{}--- replayed\n{}",
            saved.output, again.output
        ));
    }
    if again.events != saved.events {
        let (a, b) = (trail::decode(&saved.events)?, trail::decode(&again.events)?);
        let at = a
            .iter()
            .zip(&b)
            .position(|(x, y)| x != y)
            .unwrap_or(a.len().min(b.len()));
        return Err(format!(
            "the trail differs at event {at}: recorded {:?}, replayed {:?}",
            a.get(at),
            b.get(at)
        ));
    }
    Ok(())
}
