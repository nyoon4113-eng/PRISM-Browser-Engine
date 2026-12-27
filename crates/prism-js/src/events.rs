// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Events and timers: the ways a page's code runs again after its scripts
//! have finished.
//!
//! The host says what happened ([`Engine::dispatch`]) and what time it is
//! ([`Engine::run_timers`]). The engine has no clock of its own, so a page
//! driven with the same events and times always does the same.

use crate::JsError;
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::{Atom, Kind};
use crate::host::{Answer, Ask, DOCUMENT, NodeId, Step};
use crate::value::Value;

/// Something that takes events: a node, or the window.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Window,
    Node(NodeId),
}

/// One `addEventListener`.
pub(crate) struct Listener {
    target: Target,
    kind: Atom,
    f: Value,
    capture: bool,
    once: bool,
}

/// One `setTimeout`, `setInterval` or `requestAnimationFrame`.
pub(crate) struct Timer {
    id: u32,
    /// When it runs, in milliseconds.
    at: f64,
    /// `setInterval`: how long until it runs again.
    every: Option<f64>,
    f: Value,
    args: Vec<Value>,
    /// `requestAnimationFrame`: it is given the time.
    frame: bool,
    /// How many timers set the one that set it.
    deep: u8,
}

/// The shortest time an interval may have, as in other browsers, so a page
/// cannot keep the engine busy with nothing.
const SHORTEST: f64 = 4.0;
/// A timer set by one set by one, and so on, this deep, waits that long
/// too.
const DEEP: u8 = 5;
/// How long tasks may run on end before the browser gets a turn.
const SPELL: std::time::Duration = std::time::Duration::from_millis(6);
/// The time from one animation frame to the next.
const FRAME: f64 = 1000.0 / 60.0;

/// What a page waits for.
#[derive(Default)]
pub(crate) struct Waiting {
    pub listeners: Vec<Listener>,
    pub timers: Vec<Timer>,
    /// What is to be done as soon as the running script is over.
    tasks: std::collections::VecDeque<Value>,
    now: f64,
    last_id: u32,
    /// How deep the running timer is.
    deep: u8,
}

impl Waiting {
    /// Every value in here, for the garbage collector.
    pub fn values(&self) -> impl Iterator<Item = Value> + '_ {
        let timers = self.timers.iter();
        self.listeners
            .iter()
            .map(|l| l.f)
            .chain(timers.flat_map(|t| std::iter::once(t.f).chain(t.args.iter().copied())))
            .chain(self.tasks.iter().copied())
    }
}

impl Engine {
    /// Tells the page that `kind` happened at a node, or at the window for
    /// `None`. `fields` are further numbers on the event, like `clientX`.
    /// Returns whether the page let the usual thing happen (`false` after
    /// `preventDefault`), and the errors of listeners that failed.
    pub fn dispatch(
        &mut self,
        node: Option<NodeId>,
        kind: &str,
        bubbles: bool,
        fields: &[(&str, f64)],
    ) -> (bool, Vec<JsError>) {
        self.fuel = self.opts.fuel;
        let event = self.make_event(kind, bubbles, true);
        for (name, n) in fields {
            self.set_own(event, name, Value::num(*n));
        }
        let mut errors = Vec::new();
        let target = node.map_or(Target::Window, Target::Node);
        self.send(target, event, &mut errors);
        let errors = errors.into_iter().filter_map(|e| self.finish(Err(e)).err()).collect();
        (!self.flag(event, "defaultPrevented"), errors)
    }

    /// Runs the timers that are due at `now`, in milliseconds since the
    /// page opened. Returns the errors of those that failed.
    pub fn run_timers(&mut self, now: f64) -> Vec<JsError> {
        self.fuel = self.opts.fuel;
        self.waiting.now = self.waiting.now.max(now);
        let now = self.waiting.now;
        let mut errors = Vec::new();
        // Timers set by these wait for the next time.
        let last = self.waiting.last_id;
        loop {
            let due = self.waiting.timers.iter().enumerate();
            let due = due.filter(|(_, t)| t.at <= now && t.id <= last);
            let Some((i, _)) = due
                .min_by(|a, b| (a.1.at, a.1.id).partial_cmp(&(b.1.at, b.1.id)).expect("numbers"))
            else {
                break;
            };
            let t = &mut self.waiting.timers[i];
            self.waiting.deep = t.deep;
            let (f, frame, mut args) = (t.f, t.frame, t.args.clone());
            match t.every {
                Some(every) => t.at = now + every,
                None => {
                    self.waiting.timers.remove(i);
                }
            }
            if frame {
                args.push(Value::num(now));
            }
            errors.extend(self.do_task(f, &args));
        }
        self.waiting.deep = 0;
        let start = std::time::Instant::now();
        while start.elapsed() < SPELL
            && let Some(f) = self.waiting.tasks.pop_front()
        {
            errors.extend(self.do_task(f, &[]));
        }
        errors
    }

    fn do_task(&mut self, f: Value, args: &[Value]) -> Option<JsError> {
        let held = self.temp.len();
        self.temp.push(f);
        self.temp.extend(args);
        let done = self.call_value(f, self.global, args);
        self.temp.truncate(held);
        let error = match done {
            Err(e) if self.window.open => {
                self.complain(e);
                None
            }
            done => self.finish(done).err(),
        };
        self.end_turn();
        error
    }

    /// When the next timer is due, on the clock of
    /// [`Engine::run_timers`].
    pub fn next_timer(&self) -> Option<f64> {
        if !self.waiting.tasks.is_empty() {
            return Some(self.waiting.now);
        }
        self.waiting.timers.iter().map(|t| t.at).reduce(f64::min)
    }

    /// Says how far the page has come: `loading`, `interactive` or
    /// `complete`, for `document.readyState`.
    pub fn set_ready(&mut self, state: &'static str) {
        self.ready = state;
    }

    fn set_own(&mut self, o: Value, name: &str, v: Value) {
        let atom = self.heap.atom(name);
        let i = o.as_obj().expect("an object");
        match self.heap.find(self.heap.obj(i), atom) {
            Some(at) => self.heap.obj_mut(i).slots[at] = v,
            None => self.heap.add_prop(i, atom, v),
        }
    }

    fn flag(&mut self, o: Value, name: &str) -> bool {
        let atom = self.heap.atom(name);
        let v = self.get_named(o, atom).unwrap_or(Value::UNDEFINED);
        self.truthy(v)
    }

    /// Sends an event a script made. Listeners' errors go to the console,
    /// as the script that sent it goes on.
    fn send_and_print(&mut self, target: Target, event: Value) {
        let mut errors = Vec::new();
        self.send(target, event, &mut errors);
        for e in errors {
            if let Err(e) = self.finish(Err(e)) {
                self.print(&e.to_string());
            }
        }
    }

    fn make_event(&mut self, kind: &str, bubbles: bool, cancelable: bool) -> Value {
        let event = self.heap.new_obj(self.intr.event, Kind::Plain);
        let kind = self.str_value(kind);
        let now = self.waiting.now;
        for (name, v) in [
            ("type", kind),
            ("target", Value::NULL),
            ("currentTarget", Value::NULL),
            ("bubbles", Value::bool(bubbles)),
            ("cancelable", Value::bool(cancelable)),
            ("defaultPrevented", Value::FALSE),
            ("cancelBubble", Value::FALSE),
            ("timeStamp", Value::num(now)),
        ] {
            self.set_own(event, name, v);
        }
        event
    }

    fn target_value(&mut self, target: Target) -> Value {
        match target {
            Target::Window => self.global,
            Target::Node(n) => self.node_value(n),
        }
    }

    /// Calls the listeners for `event` at `target`: on the way down to it,
    /// at it, and on the way back up if it bubbles. A listener that fails
    /// does not stop the others.
    fn send(&mut self, target: Target, event: Value, errors: &mut Vec<Throw>) {
        let held = self.temp.len();
        self.temp.push(event);
        let mut path = vec![target];
        if let Target::Node(mut n) = target {
            while let Answer::Node(up) =
                self.page(Ask::Step { node: n, step: Step::Parent, elements: false })
            {
                path.push(Target::Node(up));
                n = up;
            }
            if n == DOCUMENT {
                path.push(Target::Window);
            }
        }
        let me = self.target_value(target);
        self.set_own(event, "target", me);
        let last = path.len() - 1;
        let down = (1..=last).rev().map(|i| (i, true));
        let up = (0..=last).map(|i| (i, false));
        for (i, capture) in down.chain(up) {
            if (!capture && i > 0 && !self.flag(event, "bubbles"))
                || self.flag(event, "cancelBubble")
            {
                continue;
            }
            self.listeners_at(path[i], event, (i > 0).then_some(capture), errors);
        }
        self.set_own(event, "currentTarget", Value::NULL);
        self.temp.truncate(held);
    }

    /// Calls the listeners at one place of an event's way. `capture` says
    /// which ones: `None`, at the target itself, is both kinds.
    fn listeners_at(
        &mut self,
        at: Target,
        event: Value,
        capture: Option<bool>,
        errors: &mut Vec<Throw>,
    ) {
        let kind = self.heap.atom("type");
        let kind = self.get_named(event, kind).unwrap_or(Value::UNDEFINED);
        let kind = self.to_rust_string(kind).unwrap_or_default();
        let atom = self.heap.atom(&kind);
        let mut found: Vec<(Value, bool)> = self
            .waiting
            .listeners
            .iter()
            .filter(|l| l.target == at && l.kind == atom && capture.is_none_or(|c| c == l.capture))
            .map(|l| (l.f, l.once))
            .collect();
        let here = self.target_value(at);
        if capture != Some(true)
            && let Some(f) = self.handler(at, here, &kind, errors)
        {
            found.insert(0, (f, false));
        }
        if found.is_empty() {
            return;
        }
        let held = self.temp.len();
        self.temp.extend(found.iter().map(|f| f.0));
        self.set_own(event, "currentTarget", here);
        for (f, once) in found {
            if once {
                self.waiting.listeners.retain(|l| !(l.f == f && l.target == at && l.kind == atom));
            }
            let done = match self.is_callable(f) {
                true => self.call_value(f, here, &[event]),
                false => {
                    let name = self.heap.atom("handleEvent");
                    self.get_named(f, name).and_then(|m| self.call_value(m, f, &[event]))
                }
            };
            match done {
                // `onclick="return false"` stops the usual thing.
                Ok(v) if v == Value::FALSE && self.is_handler(here, &kind, f) => {
                    self.set_own(event, "defaultPrevented", Value::TRUE);
                }
                Ok(_) => {}
                Err(e) => errors.push(e),
            }
            if self.flag(event, "stopped") {
                break;
            }
        }
        self.temp.truncate(held);
    }

    /// `el.onclick`: the function put there, or the attribute's text read
    /// as one.
    fn handler(
        &mut self,
        at: Target,
        here: Value,
        kind: &str,
        errors: &mut Vec<Throw>,
    ) -> Option<Value> {
        let name = format!("on{kind}");
        let atom = self.heap.atom(&name);
        let i = here.as_obj()?;
        if let Some(slot) = self.heap.find(self.heap.obj(i), atom) {
            let f = self.heap.obj(i).slots[slot];
            return self.is_callable(f).then_some(f);
        }
        let Target::Node(node) = at else { return None };
        let Answer::Text(code) = self.page(Ask::Attr { node, name: &name }) else { return None };
        match self.evaluate(&format!("(function(event){{{code}\n}})")) {
            Ok(f) => {
                self.heap.add_prop(i, atom, f);
                Some(f)
            }
            Err(e) => {
                errors.push(e);
                None
            }
        }
    }

    fn is_handler(&mut self, here: Value, kind: &str, f: Value) -> bool {
        let atom = self.heap.atom(&format!("on{kind}"));
        let slot = here.as_obj().and_then(|i| {
            let o = self.heap.obj(i);
            self.heap.find(o, atom).map(|at| o.slots[at])
        });
        slot == Some(f)
    }

    /// Runs `source` inside the running page, giving its value.
    pub(crate) fn evaluate(&mut self, source: &str) -> Result<Value, Throw> {
        let read = crate::ready::script(source).and_then(|ast| {
            let first = self.funcs.len() as u32;
            crate::compiler::compile_shared(&mut self.heap, &ast, first, self.opts.share)
        });
        match read {
            Ok(main) => {
                self.register(&main);
                self.run_func(main, Value::UNDEFINED, self.global, &[], false)
            }
            Err(e) => Err(self.error(ErrKind::Syntax, &e.to_string())),
        }
    }

    fn event_target(&mut self, this: Value) -> Result<Target, Throw> {
        if this == self.global || this == Value::UNDEFINED {
            return Ok(Target::Window);
        }
        match this.as_obj().map(|i| &self.heap.obj(i).kind) {
            Some(&Kind::Node(n, crate::node::View::Itself)) => Ok(Target::Node(n)),
            _ => Err(self.error(ErrKind::Type, "this takes no events")),
        }
    }

    /// Reads option `name` of an options object.
    fn option(&mut self, options: Value, name: &str) -> Result<bool, Throw> {
        if !options.is_obj() {
            return Ok(false);
        }
        let atom = self.heap.atom(name);
        let v = self.get_named(options, atom)?;
        Ok(self.truthy(v))
    }
}

type Got = Result<Value, Throw>;

fn arg(a: &[Value], i: usize) -> Value {
    a.get(i).copied().unwrap_or(Value::UNDEFINED)
}

/// `addEventListener(type, listener, options)`
pub(crate) fn add_listener(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let target = vm.event_target(this)?;
    let kind = vm.to_rust_string(arg(a, 0))?;
    let (kind, f) = (vm.heap.atom(&kind), arg(a, 1));
    if !f.is_obj() {
        return Ok(Value::UNDEFINED);
    }
    let capture = arg(a, 2) == Value::TRUE || vm.option(arg(a, 2), "capture")?;
    let once = vm.option(arg(a, 2), "once")?;
    let same =
        |l: &Listener| l.target == target && l.kind == kind && l.f == f && l.capture == capture;
    if !vm.waiting.listeners.iter().any(same) {
        vm.waiting.listeners.push(Listener { target, kind, f, capture, once });
    }
    Ok(Value::UNDEFINED)
}

/// `removeEventListener(type, listener, options)`
pub(crate) fn remove_listener(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let target = vm.event_target(this)?;
    let kind = vm.to_rust_string(arg(a, 0))?;
    let (kind, f) = (vm.heap.atom(&kind), arg(a, 1));
    let capture = arg(a, 2) == Value::TRUE || vm.option(arg(a, 2), "capture")?;
    let same =
        |l: &Listener| l.target == target && l.kind == kind && l.f == f && l.capture == capture;
    vm.waiting.listeners.retain(|l| !same(l));
    Ok(Value::UNDEFINED)
}

/// `dispatchEvent(event)`
pub(crate) fn dispatch_event(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let target = vm.event_target(this)?;
    let event = arg(a, 0);
    let is_event = event.as_obj().is_some_and(|i| vm.heap.obj(i).proto == vm.intr.event);
    if !is_event {
        return Err(vm.error(ErrKind::Type, "dispatchEvent needs an Event"));
    }
    vm.send_and_print(target, event);
    Ok(Value::bool(!vm.flag(event, "defaultPrevented")))
}

/// `el.click()`
pub(crate) fn click(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    let target = vm.event_target(this)?;
    let event = vm.make_event("click", true, true);
    vm.send_and_print(target, event);
    Ok(Value::UNDEFINED)
}

/// `new Event(type, options)`, and `CustomEvent` with its `detail`.
pub(crate) fn new_event(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if !std::mem::take(&mut vm.constructing) {
        return Err(vm.error(ErrKind::Type, "Event needs 'new'"));
    }
    let kind = vm.to_rust_string(arg(a, 0))?;
    let options = arg(a, 1);
    let (bubbles, cancelable) = (vm.option(options, "bubbles")?, vm.option(options, "cancelable")?);
    let detail = match options.is_obj() {
        true => {
            let atom = vm.heap.atom("detail");
            vm.get_named(options, atom)?
        }
        false => Value::UNDEFINED,
    };
    let event = vm.make_event(&kind, bubbles, cancelable);
    let detail = if detail == Value::UNDEFINED { Value::NULL } else { detail };
    vm.set_own(event, "detail", detail);
    Ok(event)
}

/// `event.preventDefault()`
pub(crate) fn prevent_default(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    if this.is_obj() && vm.flag(this, "cancelable") {
        vm.set_own(this, "defaultPrevented", Value::TRUE);
    }
    Ok(Value::UNDEFINED)
}

/// `event.stopPropagation()`
pub(crate) fn stop(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    if this.is_obj() {
        vm.set_own(this, "cancelBubble", Value::TRUE);
    }
    Ok(Value::UNDEFINED)
}

/// `event.stopImmediatePropagation()`
pub(crate) fn stop_now(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    if this.is_obj() {
        vm.set_own(this, "stopped", Value::TRUE);
    }
    stop(vm, this, a)
}

/// `setTimeout`, `setInterval` (with `repeat`) and `queueMicrotask`.
fn wait(vm: &mut Engine, a: &[Value], repeat: bool) -> Got {
    let f = arg(a, 0);
    if !vm.is_callable(f) {
        return Err(vm.error(ErrKind::Type, "a timer needs a function"));
    }
    let wait = vm.to_number(arg(a, 1))?;
    let least = if vm.waiting.deep >= DEEP { SHORTEST } else { 0.0 };
    let wait = if wait.is_finite() { wait.max(least) } else { least };
    let every = repeat.then_some(wait.max(SHORTEST));
    let args = a.get(2..).unwrap_or(&[]).to_vec();
    let at = vm.waiting.now + every.unwrap_or(wait);
    Ok(vm.waiting.add(at, every, f, args, false))
}

/// For the library: `N.soon(f)` does it as soon as this script is over.
pub(crate) fn soon(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    vm.waiting.tasks.push_back(arg(a, 0));
    Ok(Value::UNDEFINED)
}

pub(crate) fn set_timeout(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    wait(vm, a, false)
}

pub(crate) fn set_interval(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    wait(vm, a, true)
}

/// `clearTimeout`, `clearInterval` and `cancelAnimationFrame`.
pub(crate) fn clear_timer(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let id = vm.to_number(arg(a, 0))?;
    vm.waiting.timers.retain(|t| f64::from(t.id) != id);
    Ok(Value::UNDEFINED)
}

/// `requestAnimationFrame(f)`: at the next frame, sixty of them a second.
pub(crate) fn next_frame(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let f = arg(a, 0);
    if !vm.is_callable(f) {
        return Err(vm.error(ErrKind::Type, "requestAnimationFrame needs a function"));
    }
    let at = ((vm.waiting.now / FRAME).floor() + 1.0) * FRAME;
    Ok(vm.waiting.add(at, None, f, Vec::new(), true))
}

impl Waiting {
    fn add(
        &mut self,
        at: f64,
        every: Option<f64>,
        f: Value,
        args: Vec<Value>,
        frame: bool,
    ) -> Value {
        self.last_id += 1;
        let id = self.last_id;
        let deep = self.deep.saturating_add(1);
        self.timers.push(Timer { id, at, every, f, args, frame, deep });
        Value::num(id.into())
    }
}
