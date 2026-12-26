// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Functions that pause: generators, `async` functions, and the promises
//! they wait for.
//!
//! Like in V8, a paused function is its registers, copied out of the
//! register stack into an object. Going on copies them back and continues
//! at the next instruction, so pausing costs no thread and no Rust stack.

use crate::ast::FnKind;
use crate::engine::{At, Engine, ErrKind, FuncRef, Go, Throw};
use crate::heap::*;
use crate::value::Value;

type Got<T = Value> = Result<T, Throw>;

impl FnKind {
    pub(crate) fn is_generator(self) -> bool {
        matches!(self, FnKind::Generator | FnKind::AsyncGenerator)
    }
}

/// How a paused function goes on: with a value, or as if there were a
/// `return` or a `throw` where it paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum How {
    Next,
    Return,
    Throw,
}

/// A paused (or running) function.
pub(crate) struct Gen {
    pub func: FuncRef,
    env: Value,
    this: Value,
    callee: Value,
    new_target: Value,
    pc: usize,
    regs: Vec<Value>,
    /// The registers that get what is sent to it, and how.
    dst: usize,
    how: Option<usize>,
    /// It is told of a `return` or `throw` in `how` instead of doing it.
    tells: bool,
    running: bool,
    done: bool,
    /// It has not run past its parameters yet.
    fresh: bool,
    /// What an async function gives its caller.
    pub promise: Value,
}

impl Gen {
    pub fn trace(&self, work: &mut Vec<Value>) {
        work.extend([self.env, self.this, self.callee, self.new_target, self.promise]);
        work.extend_from_slice(&self.regs);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Settled {
    Not,
    Kept,
    Broken,
}

/// Who hears when a promise is settled.
#[derive(Clone, Copy)]
pub(crate) enum Waiter {
    /// `then(kept, broken)`, and the promise `then` gave.
    Then { kept: Value, broken: Value, child: Value },
    /// An async function at an `await`.
    Await(Value),
}

pub(crate) struct Promise {
    pub state: Settled,
    pub value: Value,
    waiters: Vec<Waiter>,
    /// Somebody listens, so a failure is not lost.
    pub handled: bool,
}

impl Promise {
    pub fn trace(&self, work: &mut Vec<Value>) {
        work.push(self.value);
        for w in &self.waiters {
            w.trace(work);
        }
    }
}

impl Waiter {
    fn trace(&self, work: &mut Vec<Value>) {
        match self {
            Waiter::Then { kept, broken, child } => work.extend([*kept, *broken, *child]),
            Waiter::Await(g) => work.push(*g),
        }
    }
}

/// Something to do once the running code is done.
pub(crate) enum Job {
    /// Tell a waiter what its promise came to.
    Tell(Waiter, Settled, Value),
    /// A promise was kept with something that has a `then`: ask it.
    Ask {
        promise: Value,
        thenable: Value,
        then: Value,
    },
    Call(Value),
}

impl Job {
    pub fn trace(&self, work: &mut Vec<Value>) {
        match self {
            Job::Tell(w, _, v) => {
                w.trace(work);
                work.push(*v);
            }
            Job::Ask { promise, thenable, then } => work.extend([*promise, *thenable, *then]),
            Job::Call(f) => work.push(*f),
        }
    }
}

impl Engine {
    fn gen_mut(&mut self, g: Value) -> &mut Gen {
        match &mut self.heap.obj_mut(g.as_obj().expect("a generator")).kind {
            Kind::Gen(g) => g,
            _ => unreachable!("not a generator"),
        }
    }

    /// `{ value, done }`
    pub(crate) fn iter_step(&mut self, value: Value, done: bool) -> Value {
        let o = self.new_object();
        let i = o.as_obj().expect("object");
        self.heap.add_prop(i, A_VALUE, value);
        self.heap.add_prop(i, A_DONE, Value::bool(done));
        o
    }

    /// The `Begin` instruction: makes the object the running call pauses in.
    pub(crate) fn begin(&mut self) -> Got<()> {
        let f = self.frames.last().expect("frame");
        let (func, callee) = (f.func, f.callee);
        let proto = if func.kind.is_generator() {
            let p = self.get_named(callee, A_PROTOTYPE)?;
            if p.is_obj() { p } else { self.intr.gen_proto(func.kind) }
        } else {
            Value::NULL
        };
        let promise =
            if func.kind == FnKind::Async { self.new_promise() } else { Value::UNDEFINED };
        let g = Gen {
            func,
            env: Value::UNDEFINED,
            this: Value::UNDEFINED,
            callee,
            new_target: Value::UNDEFINED,
            pc: 0,
            regs: Vec::new(),
            dst: 0,
            how: None,
            tells: false,
            running: true,
            done: false,
            fresh: false,
            promise,
        };
        let g = self.heap.new_obj(proto, Kind::Gen(Box::new(g)));
        self.frames.last_mut().expect("frame").paused = g;
        Ok(())
    }

    /// Takes the running call off the stack, into its object. `pc` is where
    /// it goes on; what it is sent goes in registers `dst` and `how`.
    pub(crate) fn pause(
        &mut self,
        pc: usize,
        dst: usize,
        how: Option<usize>,
        tells: bool,
    ) -> Value {
        let f = self.frames.last().expect("frame");
        let (g, base, n) = (f.paused, f.base, f.func.regs as usize);
        let (env, this, new_target) = (f.env, f.this, f.new_target);
        let regs = self.regs[base..base + n].to_vec();
        self.heap.bytes += n * 8;
        let to = self.gen_mut(g);
        (to.env, to.this, to.new_target, to.pc, to.regs) = (env, this, new_target, pc, regs);
        (to.dst, to.how, to.tells, to.running) = (dst, how, tells, false);
        g
    }

    /// The `Pause` instruction, at the start of a generator.
    pub(crate) fn pause_fresh(&mut self, pc: usize) -> Value {
        let g = self.pause(pc, usize::MAX, None, false);
        self.gen_mut(g).fresh = true;
        g
    }

    /// Puts a paused call back on the stack.
    pub(crate) fn go_on(&mut self, at: At, g: Value, how: How, v: Value, ret: usize) -> Got<Go> {
        let Some(Kind::Gen(gen_)) = g.as_obj().map(|i| &mut self.heap.obj_mut(i).kind) else {
            return Err(self.error(ErrKind::Type, "next method called on incompatible receiver"));
        };
        if gen_.running {
            return Err(self.error(ErrKind::Type, "Generator is already running"));
        }
        if gen_.fresh && how != How::Next {
            gen_.done = true;
        }
        if gen_.done {
            return match how {
                How::Next => Ok(Go::Done(self.iter_step(Value::UNDEFINED, true))),
                How::Return => Ok(Go::Done(self.iter_step(v, true))),
                How::Throw => Err(Throw::Value(v)),
            };
        }
        let base = at.top;
        let func = gen_.func;
        if base + func.regs as usize > self.regs.len() || self.frames.is_full() {
            return Err(self.error(ErrKind::Range, "Maximum call stack size exceeded"));
        }
        let gen_ = self.gen_mut(g);
        gen_.running = true;
        gen_.fresh = false;
        let regs = std::mem::take(&mut gen_.regs);
        let (env, this, callee, new_target) = (gen_.env, gen_.this, gen_.callee, gen_.new_target);
        let (pc, dst, tell, tells) = (gen_.pc, gen_.dst, gen_.how, gen_.tells);
        self.regs[base..base + regs.len()].copy_from_slice(&regs);
        self.push_frame(func, base, env, this, ret, false);
        let f = self.frames.last_mut().expect("just pushed");
        (f.pc, f.callee, f.new_target, f.paused) = (pc, callee, new_target, g);
        if dst != usize::MAX {
            self.regs[base + dst] = v;
        }
        if let Some(r) = tell {
            self.regs[base + r] = match tells {
                true => Value::num(f64::from(how as u8)),
                false => Value::bool(how == How::Return),
            };
        }
        if how == How::Throw && !tells {
            return Ok(Go::EnterThrow(Throw::Value(v)));
        }
        Ok(Go::Enter(func, base))
    }

    /// A call that can pause returned `v`: what its caller gets.
    #[cold]
    pub(crate) fn finish_paused(&mut self, g: Value, v: Value) -> Value {
        let gen_ = self.gen_mut(g);
        (gen_.done, gen_.running) = (true, false);
        if gen_.func.kind != FnKind::Async {
            return self.iter_step(v, true);
        }
        let p = gen_.promise;
        self.resolve(p, v);
        p
    }

    /// The same for one that threw. An async function gives its broken
    /// promise; for a generator the throw goes on.
    #[cold]
    pub(crate) fn fail_paused(&mut self, g: Value, err: Value) -> Option<Value> {
        // It threw before it began: only running out of stack does that.
        g.as_obj()?;
        let gen_ = self.gen_mut(g);
        (gen_.done, gen_.running) = (true, false);
        if gen_.func.kind != FnKind::Async {
            return None;
        }
        let p = gen_.promise;
        self.settle(p, Settled::Broken, err);
        Some(p)
    }

    // ----- promises -----

    pub(crate) fn new_promise(&mut self) -> Value {
        let p = Promise {
            state: Settled::Not,
            value: Value::UNDEFINED,
            waiters: Vec::new(),
            handled: false,
        };
        self.heap.new_obj(self.intr.promise, Kind::Promise(Box::new(p)))
    }

    pub(crate) fn promise_mut(&mut self, p: Value) -> Option<&mut Promise> {
        match &mut self.heap.obj_mut(p.as_obj()?).kind {
            Kind::Promise(p) => Some(p),
            _ => None,
        }
    }

    /// Settles a promise, unless it is already.
    pub(crate) fn settle(&mut self, p: Value, state: Settled, value: Value) {
        let Some(promise) = self.promise_mut(p) else { return };
        if promise.state != Settled::Not {
            return;
        }
        (promise.state, promise.value) = (state, value);
        let (waiters, handled) = (std::mem::take(&mut promise.waiters), promise.handled);
        if state == Settled::Broken && !handled {
            self.lost.push(p);
        }
        for w in waiters {
            self.jobs.push_back(Job::Tell(w, state, value));
        }
    }

    /// Keeps a promise with `v`, or with what `v` comes to if that is a
    /// promise itself.
    pub(crate) fn resolve(&mut self, p: Value, v: Value) {
        if v == p {
            let e =
                self.make_error(ErrKind::Type, "Chaining cycle detected for promise #<Promise>");
            return self.settle(p, Settled::Broken, e);
        }
        if !v.is_obj() {
            return self.settle(p, Settled::Kept, v);
        }
        match self.get_named(v, A_THEN) {
            Ok(then) if self.is_callable(then) => {
                self.jobs.push_back(Job::Ask { promise: p, thenable: v, then });
            }
            Ok(_) => self.settle(p, Settled::Kept, v),
            Err(Throw::Value(e)) => self.settle(p, Settled::Broken, e),
            Err(_) => {}
        }
    }

    /// `v` if it is a promise, or a new one kept with it.
    pub(crate) fn promise_of(&mut self, v: Value) -> Value {
        if self.promise_mut_ref(v) {
            return v;
        }
        let p = self.new_promise();
        self.resolve(p, v);
        p
    }

    fn promise_mut_ref(&self, v: Value) -> bool {
        v.as_obj().is_some_and(|i| matches!(self.heap.obj(i).kind, Kind::Promise(_)))
    }

    pub(crate) fn wait_for(&mut self, p: Value, w: Waiter) {
        let Some(promise) = self.promise_mut(p) else { return };
        promise.handled = true;
        match promise.state {
            Settled::Not => promise.waiters.push(w),
            state => {
                let v = promise.value;
                self.jobs.push_back(Job::Tell(w, state, v));
            }
        }
    }

    /// The `Await` instruction: pauses until `v` is settled. Gives what the
    /// caller gets, the promise of the whole function.
    pub(crate) fn await_on(&mut self, pc: usize, dst: usize, v: Value) -> Value {
        let g = self.pause(pc, dst, None, false);
        let p = self.promise_of(v);
        self.wait_for(p, Waiter::Await(g));
        self.gen_mut(g).promise
    }

    /// Runs everything that waited for the running code to be done, and
    /// what that makes. Gives the errors nobody caught.
    pub(crate) fn run_jobs(&mut self) -> Vec<Throw> {
        let mut errors = Vec::new();
        if self.frames.len() > 0 {
            return errors;
        }
        while let Some(job) = self.jobs.pop_front() {
            let held = self.temp.len();
            let mut keep = Vec::new();
            job.trace(&mut keep);
            self.temp.extend(keep);
            if let Err(e) = self.do_job(job) {
                errors.push(e);
                if let Some(Throw::Abort(_)) = errors.last() {
                    self.jobs.clear();
                }
            }
            self.temp.truncate(held);
        }
        for p in std::mem::take(&mut self.lost) {
            if let Some(p) = self.promise_mut(p).filter(|p| !p.handled) {
                let v = p.value;
                errors.push(Throw::Value(v));
            }
        }
        errors
    }

    fn do_job(&mut self, job: Job) -> Got<()> {
        match job {
            Job::Call(f) => {
                self.call_value(f, Value::UNDEFINED, &[])?;
            }
            Job::Ask { promise, thenable, then } => {
                let [kept, broken] = self.settlers(promise);
                if let Err(e) = self.call_value(then, thenable, &[kept, broken]) {
                    let Throw::Value(v) = e else { return Err(e) };
                    self.call_value(broken, Value::UNDEFINED, &[v])?;
                }
            }
            Job::Tell(Waiter::Await(g), state, v) => {
                let how = if state == Settled::Kept { How::Next } else { How::Throw };
                self.go_on_nested(g, how, v)?;
            }
            Job::Tell(Waiter::Then { kept, broken, child }, state, v) => {
                let f = if state == Settled::Kept { kept } else { broken };
                if !self.is_callable(f) {
                    match state {
                        Settled::Kept => self.resolve(child, v),
                        _ => self.settle(child, Settled::Broken, v),
                    }
                    return Ok(());
                }
                match self.call_value(f, Value::UNDEFINED, &[v]) {
                    Ok(v) => self.resolve(child, v),
                    Err(Throw::Value(e)) => self.settle(child, Settled::Broken, e),
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    /// The two functions that settle a promise. Only the first call of
    /// either counts, which the promise they share remembers.
    pub(crate) fn settlers(&mut self, p: Value) -> [Value; 2] {
        let once = self.new_object();
        self.heap.add_prop(once.as_obj().expect("object"), A_VALUE, p);
        ["%resolve", "%reject"].map(|n| {
            let id = crate::builtins::native_id(n);
            self.heap.new_obj(self.intr.function, Kind::Held(id, once))
        })
    }

    /// The promise the running settler is for, the first time it is asked.
    pub(crate) fn take_settler(&mut self) -> Option<Value> {
        let once = self.held;
        let p = self.get_named(once, A_VALUE).ok().filter(|p| p.is_obj())?;
        let _ = self.set_named(once, A_VALUE, Value::UNDEFINED);
        Some(p)
    }
}
