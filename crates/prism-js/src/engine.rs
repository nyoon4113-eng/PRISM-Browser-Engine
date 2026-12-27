// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The engine: frames, calls, exceptions, scopes, properties and the
//! rules for turning one type into another.
//!
//! Glow (in [`crate::ops`]) decodes instructions; everything an
//! instruction needs that is more than a line or two lives here.

use crate::builtins::{self, NATIVES};
use crate::compiler::Func;
use crate::convert;
use crate::heap::*;
use crate::host::{Host, LAYOUT_PROPS, NodeId};
use crate::node::{ROWS, View};
use crate::ops::Op;
use crate::trail::{Trail, TrailLevel};
use crate::value::Value;
use std::cmp::Ordering;
use std::rc::Rc;

/// Why a run was stopped. These cannot be caught by `catch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Abort {
    /// The script used up its fuel (its step limit).
    OutOfFuel,
    /// The heap grew past the memory limit.
    OutOfMemory,
}

/// Something thrown: a JavaScript value, or a stop that cannot be caught.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Throw {
    Value(Value),
    Abort(Abort),
}

/// The built-in error types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrKind {
    Error,
    Type,
    Range,
    Reference,
    Syntax,
    Uri,
    Eval,
}

impl ErrKind {
    /// Every kind, in order (the number `ThrowError` uses).
    pub const ALL: [ErrKind; 7] = [
        ErrKind::Error,
        ErrKind::Type,
        ErrKind::Range,
        ErrKind::Reference,
        ErrKind::Syntax,
        ErrKind::Uri,
        ErrKind::Eval,
    ];
}

/// How deeply built-ins may call back into JavaScript.
const MAX_NESTED: usize = 200;
/// The room there always is for calls, whatever the options say, as the
/// library needs some.
pub(crate) const LEAST_DEPTH: usize = 64;
/// How many calls an error's `stack` lists (Node also shows 10).
const STACK_LIMIT: usize = 10;

/// Settings for an [`Engine`].
#[derive(Clone, Debug)]
pub struct Options {
    /// Seed for `Math.random`, so runs repeat exactly.
    pub seed: u64,
    /// Record Rainbow typing colors.
    pub feedback: bool,
    /// What Light Trail records.
    pub trail: TrailLevel,
    /// Heap size limit in bytes.
    pub memory_limit: usize,
    /// Step limit: each call and each backward jump uses one unit, and a
    /// built-in uses one unit for every 64 items it works through.
    pub fuel: u64,
    /// Deepest allowed call stack.
    pub max_depth: usize,
    /// Calls and loop turns before a function's colors settle and Ray
    /// blocks may compile it (see `compiler::WARM_UP`).
    pub warm_up: u32,
    /// Whether scripts see the `let`s, `const`s and classes of the ones
    /// before, as those of a page do.
    pub share: bool,
    /// Let Ray blocks run hot loops as machine code.
    pub ray: bool,
    /// Compile functions only when they are first called. Mistakes that
    /// only compiling finds then show later.
    pub lazy: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            seed: 0x5EED,
            feedback: true,
            trail: TrailLevel::Off,
            memory_limit: 1 << 30,
            fuel: u64::MAX,
            max_depth: 2000,
            warm_up: crate::compiler::WARM_UP,
            share: false,
            ray: true,
            lazy: false,
        }
    }
}

/// How Ray code handed back to Glow.
pub(crate) enum RayExit {
    /// It stopped in a call it had made: the frames tell where.
    Deep,
    /// Continue at this bytecode offset.
    At(usize),
    /// The function returned this value.
    Return(Value),
    /// A call inside Ray threw this.
    Throw(Throw),
}

/// Room for registers, set aside once and never moved: Ray code keeps
/// pointers into it. The memory comes zeroed straight from the system
/// (pages are only touched when used), and all-zero bits are the number
/// +0, so every register starts as a valid value.
fn new_registers(n: usize) -> Vec<Value> {
    let layout = std::alloc::Layout::array::<Value>(n).expect("register space");
    // SAFETY: `layout` is for `n` values; zeroed memory is `n` valid values
    // (`Value` is a `u64`); and `Vec` frees it with the same layout.
    unsafe {
        let p = std::alloc::alloc_zeroed(layout).cast::<Value>();
        if p.is_null() {
            std::alloc::handle_alloc_error(layout);
        }
        Vec::from_raw_parts(p, n, n)
    }
}

/// Where Ray code finds the engine's fields: offsets from the engine's
/// address, worked out by the compiler for this build.
pub(crate) mod layout {
    use super::{Engine, Frame};
    pub const HEAP_BYTES: usize = std::mem::offset_of!(Engine, heap.bytes);
    pub const NEXT_GC: usize = std::mem::offset_of!(Engine, heap.next_gc);
    pub const FRAMES_LEN: usize = std::mem::offset_of!(Engine, frames.len);
    pub const MAX_DEPTH: usize = std::mem::offset_of!(Engine, opts.max_depth);
    pub const REGS_START: usize = std::mem::offset_of!(Engine, regs_start);
    pub const REGS_END: usize = std::mem::offset_of!(Engine, regs_end);
    pub const FRAMES_START: usize = std::mem::offset_of!(Engine, frames_start);
    pub const RAY_VALUE: usize = std::mem::offset_of!(Engine, ray_value);
    pub const FAST_PTR: usize = std::mem::offset_of!(Engine, heap.fast_ptr);
    pub const FAST_SIZE: usize = size_of::<crate::heap::Fast>();
    pub const FAST_SHAPE: usize = std::mem::offset_of!(crate::heap::Fast, shape);
    pub const FAST_SLOTS: usize = std::mem::offset_of!(crate::heap::Fast, slots);
    pub const FAST_LEN: usize = std::mem::offset_of!(crate::heap::Fast, len);
    pub const FAST_ELEMS: usize = std::mem::offset_of!(crate::heap::Fast, elems);
    pub const FAST_UP: usize = std::mem::offset_of!(crate::heap::Fast, up);
    pub const FAST_MARK: usize = std::mem::offset_of!(crate::heap::Fast, mark);
    pub const TURNS: usize = std::mem::offset_of!(Engine, heap.turns);
    pub const IC_SHAPE: usize = std::mem::offset_of!((u32, u32), 0);
    pub const IC_OFF: usize = std::mem::offset_of!((u32, u32), 1);
    pub const FRAME_SIZE: usize = size_of::<Frame>();
    pub const FRAME_FUNC: usize = std::mem::offset_of!(Frame, func);
    pub const FRAME_PC: usize = std::mem::offset_of!(Frame, pc);
    pub const FRAME_BASE: usize = std::mem::offset_of!(Frame, base);
    pub const FRAME_ENV: usize = std::mem::offset_of!(Frame, env);
    pub const FRAME_THIS: usize = std::mem::offset_of!(Frame, this);
    pub const FRAME_RET: usize = std::mem::offset_of!(Frame, ret);
    pub const FRAME_CALLEE: usize = std::mem::offset_of!(Frame, callee);
    pub const FRAME_NEW_TARGET: usize = std::mem::offset_of!(Frame, new_target);
    pub const FRAME_CONSTRUCT: usize = std::mem::offset_of!(Frame, construct);
}

/// A compiled function, by pointer.
///
/// Every compiled function is kept in [`Engine::funcs`] for as long as the
/// engine lives, so a `FuncRef` made from one stays valid as long as the
/// engine does. Copying it costs nothing (no reference count to update),
/// which keeps calls light.
#[derive(Clone, Copy)]
pub(crate) struct FuncRef(std::ptr::NonNull<Func>);

impl FuncRef {
    /// `f` must be one of the engine's functions (see [`Engine::register`]).
    #[inline(always)]
    pub fn new(f: &Rc<Func>) -> FuncRef {
        FuncRef(std::ptr::NonNull::from(&**f))
    }
}

impl std::ops::Deref for FuncRef {
    type Target = Func;
    #[inline(always)]
    fn deref(&self) -> &Func {
        // SAFETY: made from a function in `Engine::funcs`, which keeps it
        // alive (and never changes it) until the engine is dropped; a
        // `FuncRef` is only used while its engine runs.
        unsafe { self.0.as_ref() }
    }
}

/// One active function call. Its layout is fixed (`repr(C)`) because Ray
/// code writes frames directly; see [`layout`].
#[repr(C)]
pub(crate) struct Frame {
    pub func: FuncRef,
    /// Where to continue in this function (saved when it calls another).
    pub pc: usize,
    /// Where this call's registers start in [`Engine::regs`].
    pub base: usize,
    /// The innermost scope of captured variables.
    pub env: Value,
    pub this: Value,
    /// The register in the caller that gets the result.
    pub ret: usize,
    pub construct: bool,
    // Ray never starts a function that reads the rest, so it leaves them.
    /// The function object called, and what `new` was used on.
    pub callee: Value,
    pub new_target: Value,
    /// The object a call that can pause does it in.
    pub paused: Value,
}

/// What a call came to.
pub(crate) enum Go {
    /// A result.
    Done(Value),
    /// A new frame: its function and base.
    Enter(FuncRef, usize),
    /// The same, but it starts with a throw where it paused.
    EnterThrow(Throw),
}

/// Where a throw ended up.
pub(crate) enum Caught {
    At(St),
    /// An async function took it: its caller, outside this run, gets this.
    Done(Value),
}

/// The stack of active calls. Popped frames keep their slot, so the next
/// call fills in fields where they are instead of building a whole frame
/// and copying it in (light "featherweight" calls). Every slot is made at
/// the start and the list never grows, so Ray code can write frames
/// directly at a fixed address.
pub(crate) struct Frames {
    all: Vec<Frame>,
    len: usize,
}

impl Frames {
    /// Room for `depth` calls (plus a few for calls from Rust).
    fn new(depth: usize) -> Frames {
        let empty = || Frame {
            // Never read: only frames below `len` are used.
            func: FuncRef(std::ptr::NonNull::dangling()),
            pc: 0,
            base: 0,
            env: Value::UNDEFINED,
            this: Value::UNDEFINED,
            ret: 0,
            construct: false,
            callee: Value::UNDEFINED,
            new_target: Value::UNDEFINED,
            paused: Value::UNDEFINED,
        };
        Frames { all: (0..depth + 8).map(|_| empty()).collect(), len: 0 }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_full(&self) -> bool {
        self.len + 4 >= self.all.len()
    }
    #[inline]
    pub fn last(&self) -> Option<&Frame> {
        self.len.checked_sub(1).map(|i| &self.all[i])
    }
    #[inline]
    pub fn last_mut(&mut self) -> Option<&mut Frame> {
        self.len.checked_sub(1).map(|i| &mut self.all[i])
    }
    /// The active frames, outermost first.
    pub fn iter(&self) -> std::slice::Iter<'_, Frame> {
        self.all[..self.len].iter()
    }
    #[inline]
    pub fn push(
        &mut self,
        func: FuncRef,
        base: usize,
        env: Value,
        this: Value,
        ret: usize,
        construct: bool,
    ) {
        let f = &mut self.all[self.len];
        (f.func, f.pc, f.base, f.env, f.this, f.ret, f.construct) =
            (func, 0, base, env, this, ret, construct);
        self.len += 1;
    }
    /// Ends the innermost call and returns its frame (still readable).
    #[inline]
    pub fn pop(&mut self) -> &Frame {
        self.len -= 1;
        &self.all[self.len]
    }
}

/// Glow's working state for the current frame, kept in local variables.
#[derive(Clone, Copy)]
pub(crate) struct St {
    pub func: FuncRef,
    pub pc: usize,
    pub base: usize,
    /// Glow returns when the frame count drops back to this.
    pub stop: usize,
}

impl St {
    pub fn load(vm: &Engine, stop: usize) -> St {
        let f = vm.frames.last().expect("a frame to run");
        St { func: f.func, pc: f.pc, base: f.base, stop }
    }
    /// Continues the innermost frame (after a return). Sets each field in
    /// place: building a new `St` and copying it made the CPU wait.
    #[inline(always)]
    pub fn resume(&mut self, vm: &Engine) {
        let f = vm.frames.last().expect("a frame to run");
        self.func = f.func;
        self.pc = f.pc;
        self.base = f.base;
    }
    /// Starts running `func` from its first instruction, at `base`.
    #[inline(always)]
    pub fn enter(&mut self, func: FuncRef, base: usize) {
        self.func = func;
        self.pc = 0;
        self.base = base;
    }
    /// The parts a call needs: `pc`, `base`, and the first free register.
    pub fn at(&self) -> At {
        At { pc: self.pc, base: self.base, top: self.base + self.func.regs as usize }
    }
}

/// Where Glow is, as plain numbers. Glow passes these, not `St` itself,
/// so `St` can stay in CPU registers.
#[derive(Clone, Copy)]
pub(crate) struct At {
    pub pc: usize,
    pub base: usize,
    pub top: usize,
}

/// Built-in objects the engine needs to find quickly.
pub(crate) struct Intrinsics {
    pub object: Value,
    pub function: Value,
    pub array: Value,
    /// The prototype of `arguments`: a plain object that can be walked.
    pub arguments: Value,
    pub string: Value,
    pub number: Value,
    pub boolean: Value,
    pub node: Value,
    /// Prototypes of `el.style` and `el.classList`.
    pub style: Value,
    pub classes: Value,
    /// The prototype of events.
    pub event: Value,
    pub symbol: Value,
    pub bigint: Value,
    pub regex: Value,
    pub promise: Value,
    pub date: Value,
    pub buffer: Value,
    /// Prototypes of generators, sync and async.
    pub generators: [Value; 2],
    /// Prototypes of Map, Set, WeakMap and WeakSet.
    pub tables: [Value; 4],
    /// Prototypes of the errors, in the order of [`ErrKind::ALL`].
    pub errors: [Value; 7],
    /// Atoms for the `typeof` results.
    pub type_names: [Atom; 8],
}

impl Intrinsics {
    pub fn gen_proto(&self, kind: crate::ast::FnKind) -> Value {
        self.generators[usize::from(kind == crate::ast::FnKind::AsyncGenerator)]
    }
}

/// A PRISM JS engine: one heap, one global object, one host.
pub struct Engine {
    pub(crate) heap: Heap,
    pub(crate) regs: Vec<Value>,
    pub(crate) frames: Frames,
    pub(crate) global: Value,
    pub(crate) intr: Intrinsics,
    /// Every compiled function, by id.
    pub(crate) funcs: Vec<Rc<Func>>,
    /// Rainbow typing shapes per (function, slot), at most
    /// [`crate::feedback::MAX_SHAPES`] each.
    pub(crate) shapes: FxMap<(u32, u16), Vec<u32>>,
    /// Record Rainbow typing colors in the running function now.
    pub(crate) feedback_on: bool,
    /// Whether Rainbow typing is on at all.
    pub(crate) feedback_wanted: bool,
    /// Ray blocks may run (off with a full Light Trail, which records
    /// every instruction Glow runs).
    pub(crate) ray_on: bool,
    /// How many times Glow has entered Ray code.
    pub(crate) ray_runs: u64,
    /// How many calls ran as Focus code.
    pub(crate) focus_runs: u64,
    /// A throw on its way out of Ray code, and where Glow continues.
    pub(crate) ray_error: Option<Throw>,
    pub(crate) ray_pc: usize,
    /// The value a Ray function returned (see `ray::RET`).
    pub(crate) ray_value: Value,
    /// Where the registers and frames start and end. They never move, so
    /// Ray code reads these to make calls itself.
    pub(crate) regs_start: usize,
    pub(crate) regs_end: usize,
    pub(crate) frames_start: usize,
    pub(crate) trail: Trail,
    /// The host's answers to give back while replaying a Light Trail.
    pub(crate) replaying: Option<crate::host::Replay>,
    pub(crate) trail_full: bool,
    pub(crate) host: Box<dyn Host>,
    pub(crate) rng: u64,
    pub(crate) fuel: u64,
    pub(crate) opts: Options,
    /// Values a built-in holds while it calls back into JavaScript.
    pub(crate) temp: Vec<Value>,
    arg_buf: Vec<Value>,
    /// The instruction Glow is running (for error line numbers).
    pub(crate) cur_pc: usize,
    /// How many Glow loops are running inside each other.
    nested: usize,
    /// Arrays being joined into strings, so a cycle gives "" (like Node).
    pub(crate) joining: Vec<u32>,
    /// True while a built-in runs as `new F()`. Built-ins read it first.
    pub(crate) constructing: bool,
    /// The properties of DOM nodes: rows of `LAYOUT_PROPS`, then of
    /// [`crate::node::ROWS`].
    pub(crate) node_atoms: FxMap<Atom, u16>,
    /// Listeners and timers.
    pub(crate) waiting: crate::events::Waiting,
    /// How far the page has come, for `document.readyState`.
    pub(crate) ready: &'static str,
    /// What to do once the running code is done, and the promises that
    /// failed with nobody to hear it.
    pub(crate) jobs: std::collections::VecDeque<crate::pause::Job>,
    pub(crate) lost: Vec<Value>,
    /// A throw to start the next run of Glow with.
    pending: Option<Throw>,
    /// What `new` was used on, and the value of a [`Kind::Held`], for the
    /// built-in that runs.
    pub(crate) new_target: Value,
    pub(crate) held: Value,
    /// The `let`s, `const`s and classes of the page's scripts: the scope and
    /// the slot of each, and whether it is a `const`.
    pub(crate) shared: crate::heap::FxMap<Atom, (Value, usize, bool)>,
    /// The script that runs may declare those again.
    pub(crate) again: bool,
    pub(crate) regexes: std::collections::HashMap<(String, String), crate::regex::Made>,
    /// The last text a regular expression was used on, as ASCII if it is.
    #[allow(clippy::type_complexity)]
    pub(crate) last_text: Option<(Units, Option<Rc<str>>)>,
    /// The last match: its text, and where each of its groups is in it.
    pub(crate) matched_in: Option<Units>,
    pub(crate) matched: Vec<Option<(usize, usize)>>,
    /// Where properties were found, for instructions that see many shapes.
    pub(crate) stubs: Box<[crate::feedback::Stub]>,
    /// Where regular expressions are matched.
    pub(crate) desk: crate::spark::Desk,
    /// The array each tagged template gives its function.
    templates: FxMap<(u32, u32), Value>,
    /// The library's functions that this engine calls itself.
    pub(crate) library: Value,
    /// Functions with a lower id are the library's.
    pub(crate) library_end: u32,
    /// Nobody changed how arrays are walked.
    pub(crate) arrays_usual: bool,
    /// The object made for each view of each node.
    pub(crate) nodes: FxMap<(NodeId, View), Value>,
    /// The window of a page, if this engine has one.
    pub(crate) window: crate::page::WindowState,
    pub(crate) wasm: crate::wasm::Wasm,
}

// The `to_*` names follow the JavaScript spec (ToNumber, ToPrimitive), and
// they take `&mut self` because a conversion can run user code.
#[allow(clippy::wrong_self_convention)]
impl Engine {
    /// Makes an engine that talks to `host`.
    pub fn new(host: Box<dyn Host>, opts: Options) -> Engine {
        let mut heap = Heap::new();
        heap.lazy = opts.lazy;
        let object = heap.new_obj(Value::NULL, Kind::Plain);
        let function = heap.new_obj(object, Kind::Plain);
        let new_proto = |h: &mut Heap| h.new_obj(object, Kind::Plain);
        let array = new_proto(&mut heap);
        let string = new_proto(&mut heap);
        let number = new_proto(&mut heap);
        let boolean = new_proto(&mut heap);
        let node = new_proto(&mut heap);
        let style = new_proto(&mut heap);
        let classes = new_proto(&mut heap);
        let event = new_proto(&mut heap);
        let error = new_proto(&mut heap);
        let mut errors = [error; 7];
        for e in errors.iter_mut().skip(1) {
            *e = heap.new_obj(error, Kind::Plain);
        }
        let arguments = heap.new_obj(object, Kind::Plain);
        let mut protos = [Value::NULL; 12];
        for p in &mut protos {
            *p = heap.new_obj(object, Kind::Plain);
        }
        let [symbol, bigint, regex, promise, date, buffer, g0, g1, t0, t1, t2, t3] = protos;
        let type_names =
            ["undefined", "object", "boolean", "number", "string", "function", "symbol", "bigint"]
                .map(|n| heap.atom(n));
        let global = heap.new_obj(object, Kind::Plain);
        heap.global = global.as_obj().expect("global");
        heap.make_dict(global.as_obj().expect("object"));
        let names = LAYOUT_PROPS.iter().map(|p| p.0).chain(ROWS.iter().map(|r| r.name));
        let node_atoms = names.zip(0..).map(|(n, at)| (heap.atom(n), at)).collect();
        let mut vm = Engine {
            heap,
            regs: new_registers(opts.max_depth.max(LEAST_DEPTH) * 256),
            frames: Frames::new(opts.max_depth.max(LEAST_DEPTH)),
            global,
            intr: Intrinsics {
                object,
                function,
                array,
                arguments,
                string,
                number,
                boolean,
                node,
                style,
                classes,
                event,
                symbol,
                bigint,
                regex,
                promise,
                date,
                buffer,
                generators: [g0, g1],
                tables: [t0, t1, t2, t3],
                errors,
                type_names,
            },
            funcs: Vec::new(),
            shapes: FxMap::default(),
            feedback_on: opts.feedback,
            feedback_wanted: opts.feedback,
            ray_on: opts.ray && opts.trail != TrailLevel::Full,
            ray_runs: 0,
            focus_runs: 0,
            ray_error: None,
            ray_pc: 0,
            ray_value: Value::UNDEFINED,
            regs_start: 0,
            regs_end: 0,
            frames_start: 0,
            trail: Trail::new(opts.trail),
            replaying: None,
            trail_full: opts.trail == TrailLevel::Full,
            host,
            rng: opts.seed,
            fuel: opts.fuel,
            opts,
            temp: Vec::new(),
            arg_buf: Vec::new(),
            cur_pc: 0,
            nested: 0,
            constructing: false,
            joining: Vec::new(),
            node_atoms,
            nodes: FxMap::default(),
            window: Default::default(),
            wasm: Default::default(),
            waiting: Default::default(),
            ready: "loading",
            jobs: Default::default(),
            lost: Vec::new(),
            pending: None,
            new_target: Value::UNDEFINED,
            held: Value::UNDEFINED,
            shared: Default::default(),
            again: false,
            regexes: Default::default(),
            matched_in: None,
            matched: Vec::new(),
            last_text: None,
            desk: Default::default(),
            stubs: crate::feedback::no_stubs(),
            templates: FxMap::default(),
            library: Value::UNDEFINED,
            library_end: 0,
            arrays_usual: true,
        };
        builtins::install(&mut vm);
        vm.regs_start = vm.regs.as_ptr() as usize;
        vm.regs_end = vm.regs_start + vm.regs.len() * size_of::<Value>();
        vm.frames_start = vm.frames.all.as_ptr() as usize;
        builtins::load_library(&mut vm);
        vm
    }

    /// The top of the register stack in use.
    pub(crate) fn reg_top(&self) -> usize {
        self.frames.last().map_or(0, |f| f.base + f.func.regs as usize)
    }

    /// Records a newly compiled function and its inner functions.
    pub(crate) fn register(&mut self, f: &Rc<Func>) {
        debug_assert_eq!(f.id as usize, self.funcs.len());
        self.funcs.push(f.clone());
        f.warm.set(self.opts.warm_up);
        for inner in &f.funcs {
            self.register(inner);
        }
    }

    /// Compiles the function of closure `i`, which was put off until now.
    #[cold]
    fn wake(&mut self, i: u32) -> Result<(), Throw> {
        let Kind::Closure { func, .. } = &self.heap.obj(i).kind else { return Ok(()) };
        let func = func.clone();
        let awake = &func.asleep.as_ref().expect("asleep").awake;
        let made = match awake.get() {
            Some(made) => made.clone(),
            None => {
                let first = self.funcs.len() as u32;
                match crate::compiler::wake(&mut self.heap, &func, first) {
                    Ok(made) => {
                        self.register(&made);
                        awake.get_or_init(|| made).clone()
                    }
                    Err(e) => return Err(self.error(ErrKind::Syntax, &e.to_string())),
                }
            }
        };
        if let Kind::Closure { func, .. } = &mut self.heap.obj_mut(i).kind {
            *func = made;
        }
        Ok(())
    }

    /// Pushes a frame for `func` and runs it to the end.
    pub(crate) fn run_func(
        &mut self,
        func: Rc<Func>,
        env: Value,
        this: Value,
        args: &[Value],
        construct: bool,
    ) -> Result<Value, Throw> {
        // Calls from JavaScript to JavaScript stay inside one Glow loop.
        // Only calls back from built-ins (like `toString` during `+`) nest
        // Rust calls, so those are limited too, to protect the Rust stack.
        if self.frames.len() >= self.opts.max_depth || self.nested >= MAX_NESTED {
            return Err(self.error(ErrKind::Range, "Maximum call stack size exceeded"));
        }
        let base = self.reg_top();
        let need = base + func.regs as usize;
        self.grow_regs(need)?;
        let (params, consts) = (func.params as usize, &func.consts);
        let frame = &mut self.regs[base..need];
        frame.fill(Value::UNDEFINED);
        let n = args.len().min(params);
        frame[..n].copy_from_slice(&args[..n]);
        frame[params..params + consts.len()].copy_from_slice(consts);
        let stop = self.frames.len();
        self.push_frame(FuncRef::new(&func), base, env, this, 0, construct);
        self.nested += 1;
        let r = self.glow(stop);
        self.nested -= 1;
        r
    }

    /// At the top of a loop: runs Ray code from here when the function has
    /// settled and Ray knows this whole loop. Returns where Glow goes on.
    #[inline(never)]
    pub(crate) fn ray(&mut self, st: &St) -> Option<RayExit> {
        if st.func.warm.get() != 0 || self.heap.bytes >= self.heap.next_gc {
            return None;
        }
        let func = st.func;
        let code = self.ray_of(&func)?;
        let at = code.enters_at(st.pc)?;
        self.ray_runs += 1;
        self.nested += 1;
        let regs = self.regs[st.base..st.base + st.func.regs as usize].as_mut_ptr();
        let vm: *mut Engine = self;
        // SAFETY: `regs` is this function's own registers, exactly
        // `func.regs` long, and they never move (see `grow_regs`). From here
        // until Ray returns the engine is used only through `vm` (Ray's
        // helpers call back through it).
        let r = unsafe { code.run(regs, &raw mut (*vm).fuel, at, vm) };
        self.nested -= 1;
        Some(match r {
            crate::ray::THROW => RayExit::Throw(self.ray_error.take().expect("a throw")),
            crate::ray::RET => RayExit::Return(self.ray_value),
            crate::ray::DEEP => RayExit::Deep,
            pc => RayExit::At(pc),
        })
    }

    /// The Ray code of a function that has settled, made if there is none
    /// yet.
    fn ray_of<'a>(&mut self, func: &'a Func) -> Option<&'a crate::ray::Ray> {
        let direct = !self.trail.on();
        let make = || crate::ray::compile(func, direct, self.global, &mut self.heap);
        func.ray.get_or_init(make).as_ref()
    }

    /// Where the global object is in the heap (it is never freed).
    pub(crate) fn global_index(&self) -> u32 {
        self.global.as_obj().expect("global")
    }

    /// Rainbow typing records colors only while the running function is
    /// still warming up.
    #[inline(always)]
    pub(crate) fn watch(&mut self, f: &Func) {
        self.feedback_on = self.feedback_wanted && f.warm.get() > 0;
    }

    /// One more call or loop turn of `f`: counts down its warm-up. Every
    /// [`SETTLE_STEP`](crate::compiler::SETTLE_STEP) turns, a function
    /// whose every feedback slot has seen a value settles at once: all its
    /// code has run, so waiting longer would only keep it in Glow.
    #[inline(always)]
    pub(crate) fn warm_tick(&mut self, f: &Func) {
        let mut w = f.warm.get();
        if w > 1 && (w - 1).is_multiple_of(crate::compiler::SETTLE_STEP) && f.slots_seen() {
            w = 1;
        }
        if w > 0 {
            f.warm.set(w - 1);
        }
        self.feedback_on = self.feedback_wanted && w > 1;
    }

    /// A function's number among those of scripts, which the Light Trail and
    /// the disassembler go by. The library's come out as very large ones.
    pub(crate) fn script_id(&self, f: &Func) -> u32 {
        f.id.wrapping_sub(self.library_end)
    }

    /// Starts a call's frame.
    #[inline(always)]
    pub(crate) fn push_frame(
        &mut self,
        func: FuncRef,
        base: usize,
        env: Value,
        this: Value,
        ret: usize,
        construct: bool,
    ) {
        self.trail_enter(self.script_id(&func));
        self.frames.push(func, base, env, this, ret, construct);
    }

    /// Calls any function value with a `this` and arguments. Built-ins use
    /// this to call back into JavaScript.
    pub(crate) fn call_value(
        &mut self,
        f: Value,
        this: Value,
        args: &[Value],
    ) -> Result<Value, Throw> {
        match self.quick(f, this, args) {
            Some(done) => done,
            None => self.nest(|vm, at| vm.call_list(at, 0, f, this, args.to_vec(), None)),
        }
    }

    /// The same for a function that has settled: straight into its Ray code.
    fn quick(&mut self, f: Value, this: Value, args: &[Value]) -> Option<Result<Value, Throw>> {
        if !self.ray_on || self.nested >= MAX_NESTED {
            return None;
        }
        let Kind::Closure { func, env, this: captured } = &self.heap.obj(f.as_obj()?).kind else {
            return None;
        };
        let (func, env) = (FuncRef::new(func), *env);
        if func.warm.get() != 0 || func.asleep.is_some() || !crate::ray::starts(&func, false) {
            return None;
        }
        let this = if func.arrow { *captured } else { this };
        let code = self.ray_of(&func)?;
        let start = code.enters_at(0)?;
        let base = self.reg_top();
        if base + func.regs as usize > self.regs.len() {
            return None;
        }
        let kept = self.temp.len();
        self.temp.extend(args.iter().copied().chain([f, this]));
        let checked = self.call_checks(base);
        self.temp.truncate(kept);
        if let Err(e) = checked {
            return Some(Err(e));
        }
        let n = args.len().min(func.params as usize);
        self.regs[base..base + n].copy_from_slice(&args[..n]);
        self.fill_frame(func, base, n);
        let depth = self.frames.len();
        self.push_frame(func, base, env, this, 0, false);
        let frame = self.frames.last_mut().expect("just pushed");
        (frame.callee, frame.new_target) = (f, Value::UNDEFINED);
        // The caller may be in the middle of anything: keep what it holds.
        let (held, pc) = ((self.new_target, self.held, self.constructing), self.cur_pc);
        self.constructing = false;
        self.nested += 1;
        let vm: *mut Engine = self;
        // SAFETY: as in `Engine::ray_call`.
        let r =
            unsafe { code.run((*vm).regs.as_mut_ptr().add(base), &raw mut (*vm).fuel, start, vm) };
        let done = match r {
            crate::ray::DEEP => self.glow(depth),
            crate::ray::THROW if self.ray_caught() => self.glow(depth),
            crate::ray::THROW => {
                self.frames.pop();
                self.trail_leave();
                Err(self.ray_error.take().expect("a throw"))
            }
            crate::ray::RET => {
                self.frames.pop();
                self.trail_leave();
                Ok(self.ray_value)
            }
            pc => {
                self.frames.last_mut().expect("callee").pc = pc;
                self.glow(depth)
            }
        };
        self.nested -= 1;
        (self.new_target, self.held, self.constructing) = held;
        self.cur_pc = pc;
        Some(done)
    }

    /// `new f(...args)`, with `new.target` being `target`.
    pub(crate) fn construct(
        &mut self,
        f: Value,
        args: &[Value],
        target: Value,
    ) -> Result<Value, Throw> {
        self.nest(|vm, at| vm.call_list(at, 0, f, Value::UNDEFINED, args.to_vec(), Some(target)))
    }

    /// Sends something to a paused function and runs it until it pauses
    /// again.
    pub(crate) fn go_on_nested(
        &mut self,
        g: Value,
        how: crate::pause::How,
        v: Value,
    ) -> Result<Value, Throw> {
        self.nest(|vm, at| vm.go_on(at, g, how, v, 0))
    }

    /// Runs a call from Rust to its end, in a Glow loop of its own.
    fn nest(
        &mut self,
        call: impl FnOnce(&mut Engine, At) -> Result<Go, Throw>,
    ) -> Result<Value, Throw> {
        if self.frames.len() >= self.opts.max_depth || self.nested >= MAX_NESTED {
            return Err(self.error(ErrKind::Range, "Maximum call stack size exceeded"));
        }
        let (stop, pc, top) = (self.frames.len(), self.cur_pc, self.reg_top());
        // The caller may be in the middle of anything: keep what it holds.
        let held = (self.new_target, self.held, self.constructing);
        self.constructing = false;
        self.nested += 1;
        let r = match call(self, At { pc, base: top, top }) {
            Ok(Go::Done(v)) => Ok(v),
            Ok(Go::Enter(..)) => self.glow(stop),
            Ok(Go::EnterThrow(e)) => {
                self.pending = Some(e);
                self.glow(stop)
            }
            Err(e) => Err(e),
        };
        self.nested -= 1;
        (self.new_target, self.held, self.constructing) = held;
        self.cur_pc = pc;
        r
    }

    /// The throw a run of Glow starts with, if there is one.
    #[inline(always)]
    pub(crate) fn take_pending(&mut self) -> Option<Throw> {
        self.pending.take()
    }

    /// Calls `f` with a list of arguments: anything that can be called, in
    /// any way. `new` is what `new` was used on.
    pub(crate) fn call_list(
        &mut self,
        st: At,
        dst: usize,
        mut f: Value,
        mut this: Value,
        mut args: Vec<Value>,
        mut new: Option<Value>,
    ) -> Result<Go, Throw> {
        loop {
            let Some(i) = f.as_obj() else { return Err(self.not_a_function(f)) };
            match &self.heap.obj(i).kind {
                Kind::Closure { func, env, this: captured } => {
                    if func.asleep.is_some() {
                        self.wake(i)?;
                        continue;
                    }
                    let (func, env, captured) = (FuncRef::new(func), *env, *captured);
                    self.can_call(&func, new.is_some())?;
                    let held = self.temp.len();
                    self.temp.extend(args.iter().copied().chain([f, this]));
                    let r = self.call_checks(st.top).and_then(|()| match new {
                        Some(_) if func.derived => Ok(Value::HOLE),
                        Some(n) => self.construct_this(n),
                        None if func.arrow => Ok(captured),
                        None => Ok(this),
                    });
                    self.temp.truncate(held);
                    let this = r?;
                    let base = st.top;
                    self.grow_regs(base + func.regs as usize)?;
                    let n = args.len().min(func.params as usize);
                    self.regs[base..base + n].copy_from_slice(&args[..n]);
                    self.fill_frame(func, base, n);
                    if let Some(r) = func.args {
                        let list = self.new_arguments(args);
                        self.regs[base + r as usize] = list;
                    }
                    self.push_frame(func, base, env, this, dst, new.is_some());
                    let frame = self.frames.last_mut().expect("just pushed");
                    (frame.callee, frame.new_target) = (f, new.unwrap_or(Value::UNDEFINED));
                    self.warm_tick(&func);
                    return Ok(Go::Enter(func, base));
                }
                Kind::Bound(b) => {
                    if new == Some(f) {
                        new = Some(b.0);
                    }
                    this = b.1;
                    args.splice(0..0, b.2.iter().copied());
                    f = b.0;
                }
                Kind::Proxy { target, .. } => {
                    let target = *target;
                    let name = if new.is_some() { "construct" } else { "apply" };
                    let Some((trap, handler, _)) = self.trap(i, name)? else {
                        if new == Some(f) {
                            new = Some(target);
                        }
                        f = target;
                        continue;
                    };
                    let list = self.new_array(args);
                    if let Some(n) = new {
                        let made = self.call_value(trap, handler, &[target, list, n])?;
                        if !made.is_obj() {
                            let what = "proxy [[Construct]] must return an object";
                            return Err(self.error(ErrKind::Type, what));
                        }
                        return Ok(Go::Done(made));
                    }
                    (args, f, this) = (vec![target, this, list], trap, handler);
                }
                Kind::Native(id) if *id < builtins::CALLS && new.is_none() => {
                    // Built-ins that only call something else do it here, so
                    // they cost no Rust stack.
                    let mut rest = args.into_iter();
                    let first = rest.next().unwrap_or(Value::UNDEFINED);
                    match *id {
                        0 => {
                            (f, this) = (this, first);
                            args = rest.collect();
                        }
                        1 => {
                            args = self.list_of(rest.next().unwrap_or(Value::UNDEFINED))?;
                            (f, this) = (this, first);
                        }
                        2 => {
                            let on = rest.next().unwrap_or(Value::UNDEFINED);
                            args = self.list_of(rest.next().unwrap_or(Value::UNDEFINED))?;
                            (f, this) = (first, on);
                        }
                        n => {
                            use crate::pause::How::*;
                            let how = [Next, Return, Throw][n as usize - 3];
                            return self.go_on(st, this, how, first, dst);
                        }
                    }
                }
                Kind::Native(id) => {
                    let id = *id;
                    return self.native(id, f, this, &args, new).map(Go::Done);
                }
                Kind::Held(id, v) => {
                    let (id, v) = (*id, *v);
                    self.held = v;
                    return self.native(id, f, this, &args, new).map(Go::Done);
                }
                _ => return Err(self.not_a_function(f)),
            }
        }
    }

    /// Runs a built-in function.
    fn native(
        &mut self,
        id: u16,
        f: Value,
        this: Value,
        args: &[Value],
        new: Option<Value>,
    ) -> Result<Value, Throw> {
        let n = &NATIVES[id as usize];
        let this = match new {
            // Only the global built-ins with capital names (Error, Number,
            // String, Boolean, Array) are constructors.
            Some(_) if !n.constructs() => {
                let what = format!("{} is not a constructor", n.name);
                return Err(self.error(ErrKind::Type, &what));
            }
            Some(t) => self.construct_this(t)?,
            None => this,
        };
        (self.constructing, self.new_target) = (new.is_some(), new.unwrap_or(Value::UNDEFINED));
        // The built-in can call back into JavaScript and collect garbage,
        // and what it was given may live nowhere else.
        let held = self.temp.len();
        self.temp.push(this);
        self.temp.push(self.held);
        self.temp.extend_from_slice(args);
        let r = (n.f)(self, this, args);
        self.temp.truncate(held);
        self.constructing = false;
        let r = r?;
        let Some(t) = new else { return Ok(r) };
        let Some(i) = r.as_obj() else { return Ok(this) };
        // `class A extends Map`: what `super()` made is an `A`.
        if t != f && r != this {
            let p = self.get_named(t, A_PROTOTYPE)?;
            if p.is_obj() {
                self.heap.set_proto(i, p);
            }
        }
        Ok(r)
    }

    /// Whether a function can be called this way.
    fn can_call(&mut self, func: &Func, new: bool) -> Result<(), Throw> {
        let what = match (func.class, func.method) {
            (true, _) if !new => {
                format!("Class constructor {} cannot be invoked without 'new'", func.name)
            }
            (_, true) if new => format!("{} is not a constructor", func.name),
            _ => return Ok(()),
        };
        Err(self.error(ErrKind::Type, &what))
    }

    fn not_a_function(&mut self, f: Value) -> Throw {
        let what = match self.callee_name() {
            Some(name) => name,
            None => self.describe(f),
        };
        self.error(ErrKind::Type, &format!("{what} is not a function"))
    }

    /// What the call that Glow is running calls, as the script writes it:
    /// `a.b` is `(...).b`. Found by reading back over the instructions.
    fn callee_name(&self) -> Option<String> {
        let f = &self.frames.last()?.func;
        let mut pc = 0;
        // The last instruction that wrote each register: its name, if it
        // read one.
        let mut wrote: FxMap<i64, Option<String>> = FxMap::default();
        while pc + crate::ops::WINDOW < f.code.len() {
            let (op, operands, next) = crate::ops::read(&f.code, pc);
            let n = |i: usize| operands.get(i).map(|o| o.1);
            if pc == self.cur_pc {
                let calls = [Op::Call as usize, Op::CallMethod as usize, Op::New as usize];
                return wrote.remove(&n(1).filter(|_| calls.contains(&op))?)?;
            }
            let name = |i: usize| self.heap.atom_text(f.atoms[n(i).unwrap_or(0) as usize]);
            if let Some(dst) = n(0) {
                let read = match op {
                    _ if op == Op::GetProp as usize => Some(format!("(...).{}", name(2))),
                    _ if op == Op::GetGlobal as usize => Some(name(1)),
                    _ => None,
                };
                wrote.insert(dst, read);
            }
            pc = next;
        }
        None
    }

    /// The `this` object for `new f()`: a fresh object whose prototype is
    /// `f.prototype`.
    fn construct_this(&mut self, f: Value) -> Result<Value, Throw> {
        let p = self.get_named(f, A_PROTOTYPE)?;
        let proto = if p.is_obj() { p } else { self.intr.object };
        Ok(self.heap.new_obj(proto, Kind::Plain))
    }

    /// What every JavaScript call checks first: fuel, the collector, and
    /// the depth of the call stack.
    #[inline(always)]
    fn call_checks(&mut self, top: usize) -> Result<(), Throw> {
        self.safepoint(top)?;
        if self.frames.len() >= self.opts.max_depth {
            return Err(self.error(ErrKind::Range, "Maximum call stack size exceeded"));
        }
        Ok(())
    }

    /// Starts a JavaScript call's frame: its registers (arguments, missing
    /// ones undefined, constants, variables undefined) at `st.top`, and
    /// the frame itself. Returns the frame's base. Glow and Ray both call
    /// this, so a call means exactly the same at both light levels.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn enter_frame(
        &mut self,
        st: At,
        dst: usize,
        func: FuncRef,
        env: Value,
        this: Value,
        argc: usize,
        args: usize,
        construct: bool,
    ) -> Result<usize, Throw> {
        let base = st.top;
        let need = base + func.regs as usize;
        self.grow_regs(need)?;
        let n = argc.min(func.params as usize);
        let from = st.base + args;
        // One value at a time: calls pass few values, and a library copy
        // costs more than the copying itself.
        for j in 0..n {
            self.regs[base + j] = self.regs[from + j];
        }
        self.fill_frame(func, base, n);
        if let Some(r) = func.args {
            let list = self.regs[from..from + argc].to_vec();
            let list = self.new_arguments(list);
            self.regs[base + r as usize] = list;
        }
        self.frames.last_mut().expect("caller").pc = st.pc;
        self.push_frame(func, base, env, this, dst, construct);
        Ok(base)
    }

    /// Fills the registers of a new call after its first `n` arguments.
    #[inline(always)]
    fn fill_frame(&mut self, func: FuncRef, base: usize, n: usize) {
        // Missing arguments and variables start undefined. Temporaries keep
        // old values: each is written before it is read, and the collector
        // allows for them.
        let k = base + func.params as usize;
        self.regs[base + n..k].fill(Value::UNDEFINED);
        for (j, &c) in func.consts.iter().enumerate() {
            self.regs[k + j] = c;
        }
        self.regs[k + func.consts.len()..base + func.vars_end as usize].fill(Value::UNDEFINED);
    }

    /// Makes room for `need` registers. The registers never move once
    /// made (Ray code holds pointers into them), so running out of the
    /// space set aside at the start is a stack overflow.
    #[inline(always)]
    fn grow_regs(&mut self, need: usize) -> Result<(), Throw> {
        if need > self.regs.len() {
            return Err(self.error(ErrKind::Range, "Maximum call stack size exceeded"));
        }
        Ok(())
    }

    /// A `Call`, `CallMethod` or `New` from Ray code. Returns 0 when done
    /// (`regs[dst]` holds the result), 1 when nothing happened and Glow must
    /// make the call, or 2 when the call threw: the throw is in `ray_error`,
    /// and the caller continues (or catches) at `ray_pc`. Anything else is
    /// where the function's machine code starts, for the frame that is made.
    ///
    /// # Safety
    /// `regs` must be the calling frame's registers (inside `self.regs`),
    /// and `pc` its call instruction.
    pub(crate) unsafe fn ray_call(
        &mut self,
        regs: *mut Value,
        call: &crate::ray::Called,
        pc: usize,
        site: Option<(&crate::ray::Ray, usize)>,
    ) -> u64 {
        // SAFETY: the caller vouches for `regs`.
        let reg = |r: usize| unsafe { *regs.add(r) };
        let &crate::ray::Called { dst, callee, this, argc, args, next, new } = call;
        let callee = reg(callee);
        let given = this.map_or(Value::UNDEFINED, reg);
        let Some(i) = callee.as_obj() else { return 1 };
        let base = (regs as usize - self.regs.as_ptr() as usize) / size_of::<Value>();
        let (func, env, captured) = match &self.heap.obj(i).kind {
            Kind::Closure { func, env, this } => (FuncRef::new(func), *env, *this),
            Kind::Native(id) if !new && *id >= builtins::CALLS => {
                self.cur_pc = pc;
                let top = self.reg_top();
                let at = At { pc: next, base, top };
                return match self.call_op(at, dst, callee, given, argc, args, false) {
                    Ok(Go::Done(v)) => {
                        // SAFETY: as above; the registers never move.
                        unsafe { *regs.add(dst) = v };
                        0
                    }
                    Ok(_) => unreachable!("a built-in has no frame"),
                    Err(e) => self.ray_throw(e, next).into(),
                };
            }
            _ => return 1,
        };
        // Nobody called it before: Glow wakes it.
        if func.asleep.is_some() {
            return 1;
        }
        // A number-only function runs as Focus code when it can.
        let top = self.reg_top();
        if !new && let Some(v) = crate::focus::call(self, &func, base + args, argc, top) {
            // SAFETY: as above.
            unsafe { *regs.add(dst) = v };
            return 0;
        }
        // A Light Trail notes where calls end, which Ray code would not.
        if func.warm.get() != 0 || !crate::ray::starts(&func, new) || self.trail.on() {
            return 1;
        }
        let Some(code) = self.ray_of(&func) else { return 1 };
        if top + func.regs as usize > self.regs.len() {
            return 1;
        }
        // From here on this is the call; it happens as in `call_op`.
        self.cur_pc = pc;
        if let Err(e) = self.call_checks(top) {
            return self.ray_throw(e, next).into();
        }
        let this = match new {
            true if func.derived => Value::HOLE,
            true => match self.construct_this(callee) {
                Ok(this) => this,
                Err(e) => return self.ray_throw(e, next).into(),
            },
            false if func.arrow => captured,
            false => given,
        };
        let at = At { pc: next, base, top };
        if let Err(e) = self.enter_frame(at, dst, func, env, this, argc, args, new) {
            return self.ray_throw(e, next).into();
        }
        let frame = self.frames.last_mut().expect("just pushed");
        frame.callee = callee;
        frame.new_target = if new { callee } else { Value::UNDEFINED };
        self.warm_tick(&func);
        // Next time, Ray code can make this call itself.
        if let Some((caller, k)) = site {
            caller.remember(k, callee, &func, env, this, code, argc);
        }
        code.begins()
    }

    /// A call that Ray code made came back in another way than with a value.
    /// `code` says how: with `THROW`, or `DEEP`, or stopped at that bytecode
    /// offset. Returns what the caller, whose next instruction is `next`,
    /// comes back with.
    pub(crate) fn ray_back(&mut self, code: usize, next: usize) -> usize {
        match code {
            crate::ray::DEEP => code,
            crate::ray::THROW if !self.ray_caught() => {
                self.frames.pop();
                self.trail_leave();
                self.ray_pc = next;
                code
            }
            crate::ray::THROW => crate::ray::DEEP,
            // Glow goes on there, and then in the callers: all that they
            // need is in their frames and registers.
            pc => {
                self.frames.last_mut().expect("callee").pc = pc;
                crate::ray::DEEP
            }
        }
    }

    /// Whether the innermost frame has somebody to catch what Ray threw. Glow
    /// throws it there then, as soon as it goes on.
    fn ray_caught(&mut self) -> bool {
        let f = self.frames.last_mut().expect("callee");
        let pc = self.ray_pc as u32;
        let there = f.func.handlers.iter().any(|h| h.start < pc && pc <= h.end);
        if there && matches!(self.ray_error, Some(Throw::Value(_))) {
            f.pc = self.ray_pc;
            self.pending = self.ray_error.take();
            return true;
        }
        false
    }

    pub(crate) fn ray_throw(&mut self, e: Throw, next: usize) -> u32 {
        self.ray_error = Some(e);
        self.ray_pc = next;
        2
    }

    /// What `new callee()` makes before the function runs, for a callee that
    /// was called so before: into `ray_value`.
    pub(crate) fn ray_new(&mut self, callee: Value) {
        let i = callee.as_obj().expect("a function");
        let derived = matches!(&self.heap.obj(i).kind, Kind::Closure { func, .. } if func.derived);
        // A function's own `prototype` is no getter, so nothing can fail.
        self.ray_value = match derived {
            true => Value::HOLE,
            false => self.construct_this(callee).unwrap_or(Value::UNDEFINED),
        };
    }

    /// Runs the instruction at `pc` of the innermost frame for Ray code.
    /// Returns where to go on, or `THROW`.
    pub(crate) fn ray_step(&mut self, pc: usize) -> usize {
        match self.glow_one(pc) {
            Ok(_) => self.ray_pc,
            Err(e) => {
                self.ray_error = Some(e);
                crate::ray::THROW
            }
        }
    }

    /// The `Call`, `CallMethod` and `New` instructions. For a JavaScript
    /// function, returns the function and the base of its new frame.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn call_op(
        &mut self,
        st: At,
        dst: usize,
        callee: Value,
        this: Value,
        argc: usize,
        args: usize,
        construct: bool,
    ) -> Result<Go, Throw> {
        let Some(i) = callee.as_obj() else {
            return Err(self.not_a_function(callee));
        };
        match &self.heap.obj(i).kind {
            Kind::Closure { func, .. } if func.asleep.is_some() => {
                self.wake(i)?;
                self.call_op(st, dst, callee, this, argc, args, construct)
            }
            Kind::Closure { func, env, this: captured } => {
                let (func, env, captured) = (FuncRef::new(func), *env, *captured);
                // A number-only function runs as Focus code when it can.
                if !construct
                    && let Some(v) = crate::focus::call(self, &func, st.base + args, argc, st.top)
                {
                    return Ok(Go::Done(v));
                }
                if func.class || (construct && func.method) {
                    self.can_call(&func, construct)?;
                }
                self.call_checks(st.top)?;
                let this = if construct {
                    if func.derived { Value::HOLE } else { self.construct_this(callee)? }
                } else if func.arrow {
                    captured
                } else {
                    this
                };
                let base = self.enter_frame(st, dst, func, env, this, argc, args, construct)?;
                let frame = self.frames.last_mut().expect("just pushed");
                frame.callee = callee;
                frame.new_target = if construct { callee } else { Value::UNDEFINED };
                self.warm_tick(&func);
                Ok(Go::Enter(func, base))
            }
            Kind::Native(id) if !construct && *id >= builtins::CALLS => {
                let id = *id;
                self.frames.last_mut().expect("caller").pc = st.pc;
                let mut buf = std::mem::take(&mut self.arg_buf);
                buf.clear();
                buf.extend_from_slice(&self.regs[st.base + args..st.base + args + argc]);
                // `this` lives only here while the native runs, and the native
                // can call back into JavaScript and collect, so keep it rooted.
                self.temp.push(this);
                let r = (NATIVES[id as usize].f)(self, this, &buf);
                self.temp.pop();
                self.arg_buf = buf;
                r.map(Go::Done)
            }
            _ => {
                self.frames.last_mut().expect("caller").pc = st.pc;
                let list = self.regs[st.base + args..st.base + args + argc].to_vec();
                self.call_list(st, dst, callee, this, list, construct.then_some(callee))
            }
        }
    }

    /// `super(...list)`: makes the object with the class's parent.
    pub(crate) fn super_call(
        &mut self,
        st: At,
        dst: usize,
        class: Value,
        list: Value,
        new: Value,
    ) -> Result<Go, Throw> {
        let parent = self.proto_of(class.as_obj().expect("a class"))?;
        if !self.is_constructor(parent) {
            return Err(self.error(ErrKind::Type, "Super constructor is not a constructor"));
        }
        let args = self.list_of(list)?;
        self.frames.last_mut().expect("caller").pc = st.pc;
        self.call_list(st, dst, parent, Value::UNDEFINED, args, Some(new))
    }

    /// The parts of a class that hold it together: `class`'s and its
    /// prototype's prototypes. `parent` is a hole when there is none.
    /// Returns the new prototype.
    pub(crate) fn class_up(&mut self, class: Value, parent: Value) -> Result<Value, Throw> {
        let c = class.as_obj().expect("a function");
        let mut above = self.intr.object;
        if parent == Value::NULL {
            above = Value::NULL;
        } else if parent != Value::HOLE {
            if !self.is_constructor(parent) {
                let what = self.describe(parent);
                let what = format!("Class extends value {what} is not a constructor or null");
                return Err(self.error(ErrKind::Type, &what));
            }
            above = self.get_named(parent, A_PROTOTYPE)?;
            if !above.is_obj() && above != Value::NULL {
                let what = "Class extends value does not have a valid prototype property";
                return Err(self.error(ErrKind::Type, what));
            }
            self.heap.set_proto(c, parent);
        }
        let home = self.heap.new_obj(above, Kind::Plain);
        self.heap.add_with(c, A_PROTOTYPE, home, 0);
        self.heap.add_with(home.as_obj().expect("object"), A_CONSTRUCTOR, class, HIDDEN);
        Ok(home)
    }

    /// The array a tagged template gives its function: made once.
    pub(crate) fn template(&mut self, f: &Func, n: usize) -> Value {
        let key = (f.id, n as u32);
        if let Some(&v) = self.templates.get(&key) {
            return v;
        }
        let (mut cooked, mut raw) = (Vec::new(), Vec::new());
        for (c, r) in &f.tagged[n] {
            cooked.push(c.as_ref().map_or(Value::UNDEFINED, |c| self.heap.string(c)));
            raw.push(self.heap.string(r));
        }
        let (cooked, raw) = (self.new_array(cooked), self.new_array(raw));
        let i = cooked.as_obj().expect("array");
        self.heap.add_with(i, A_RAW, raw, 0);
        for v in [cooked, raw] {
            let i = v.as_obj().expect("array");
            let o = self.heap.obj_mut(i);
            (o.closed, o.frozen) = (true, true);
            self.heap.sync(i);
        }
        self.templates.insert(key, cooked);
        cooked
    }

    /// The `Ret` instruction: moves `st` back to the caller, or returns the
    /// result when Glow should stop.
    pub(crate) fn ret_op(&mut self, st: &mut St, v: Value) -> Option<Value> {
        let f = self.frames.pop();
        let (ret, paused) = (f.ret, f.paused);
        let pauses = f.func.kind != crate::ast::FnKind::Plain;
        let v = if f.construct && !v.is_obj() { f.this } else { v };
        let v = if pauses { self.finish_paused(paused, v) } else { v };
        self.trail_leave();
        if self.frames.len() == st.stop {
            return Some(v);
        }
        st.resume(self);
        self.watch(&st.func);
        self.regs[st.base + ret] = v;
        None
    }

    /// A call paused, and `v` is what its caller gets.
    pub(crate) fn leave_paused(&mut self, st: &mut St, v: Value) -> Option<Value> {
        let ret = self.frames.pop().ret;
        self.trail_leave();
        if self.frames.len() == st.stop {
            return Some(v);
        }
        st.resume(self);
        self.watch(&st.func);
        self.regs[st.base + ret] = v;
        None
    }

    /// Finds the nearest `catch` or `finally` for a throw. Returns where
    /// Glow should continue, or the throw to pass outward.
    #[cold]
    pub(crate) fn catch(&mut self, mut st: St, err: Throw) -> Result<Caught, Throw> {
        loop {
            if let Throw::Value(v) = err {
                let pc = st.pc as u32;
                if let Some(h) = st.func.handlers.iter().find(|h| h.start < pc && pc <= h.end) {
                    self.regs[st.base + h.reg as usize] = v;
                    st.pc = h.target as usize;
                    return Ok(Caught::At(st));
                }
            }
            let f = self.frames.pop();
            let (ret, paused, pauses) = (f.ret, f.paused, f.func.kind != crate::ast::FnKind::Plain);
            self.trail_leave();
            let taken = match err {
                Throw::Value(v) if pauses => self.fail_paused(paused, v),
                _ => None,
            };
            if self.frames.len() == st.stop {
                return taken.map(Caught::Done).ok_or(err);
            }
            st = St::load(self, st.stop);
            self.watch(&st.func);
            if let Some(v) = taken {
                self.regs[st.base + ret] = v;
                return Ok(Caught::At(st));
            }
        }
    }

    /// Runs at calls and backward jumps: spends fuel, and collects garbage
    /// when the heap has grown.
    pub(crate) fn safepoint(&mut self, top: usize) -> Result<(), Throw> {
        if self.fuel == 0 {
            return Err(Throw::Abort(Abort::OutOfFuel));
        }
        self.fuel -= 1;
        if self.heap.bytes >= self.heap.next_gc {
            self.collect_garbage(top);
            if self.heap.bytes > self.opts.memory_limit {
                return Err(Throw::Abort(Abort::OutOfMemory));
            }
        }
        Ok(())
    }

    /// Spends fuel for a built-in that works through `items` items (array
    /// elements or characters): one unit per 64. A long `join` or `indexOf`
    /// then counts like the loop it stands for, so no script can hide
    /// unlimited work inside built-ins.
    pub(crate) fn spend(&mut self, items: usize) -> Result<(), Throw> {
        let units = (items / 64) as u64;
        if units > self.fuel {
            self.fuel = 0;
            return Err(Throw::Abort(Abort::OutOfFuel));
        }
        self.fuel -= units;
        Ok(())
    }

    /// Collects garbage. Everything in registers below `top`, every frame,
    /// the global object and the built-ins are roots.
    pub(crate) fn collect_garbage(&mut self, top: usize) -> (usize, usize) {
        // A freed closure's slot can be reused by another closure, so Ray
        // call sites forget what they called.
        for f in &self.funcs {
            if let Some(Some(r)) = f.ray.get() {
                r.clear_sites();
            }
        }
        let i = &self.intr;
        let fixed = [
            self.global,
            i.object,
            i.function,
            i.array,
            i.arguments,
            i.string,
            i.number,
            i.boolean,
            i.node,
            i.style,
            i.classes,
            i.event,
        ];
        // A node's object stays while a script keeps something on it.
        let kept = |v: &Value| v.as_obj().is_some_and(|i| !self.heap.obj(i).slots.is_empty());
        let roots = self.regs[..top.min(self.regs.len())]
            .iter()
            .copied()
            .chain(
                self.frames.iter().flat_map(|f| [f.env, f.this, f.callee, f.new_target, f.paused]),
            )
            .chain(fixed)
            .chain([i.symbol, i.bigint, i.regex, i.promise, i.date, i.buffer])
            .chain(i.generators.into_iter().chain(i.tables))
            .chain([self.held, self.new_target, self.library])
            .chain(self.lost.iter().copied())
            .chain(self.templates.values().copied())
            .chain(self.shared.values().map(|s| s.0))
            .chain(i.errors)
            .chain(self.temp.iter().copied())
            .chain(self.waiting.values())
            .chain(self.window.values())
            .chain(self.wasm.values())
            .chain(self.nodes.values().copied().filter(kept))
            .collect::<Vec<_>>();
        let mut roots = roots;
        self.jobs.iter().for_each(|j| j.trace(&mut roots));
        let freed = self.heap.collect(roots.into_iter());
        let objs = &self.heap.objs;
        self.nodes.retain(|_, v| v.as_obj().is_some_and(|i| objs[i as usize].is_some()));
        freed
    }

    // ----- scopes -----

    fn env_mut(&mut self) -> &mut Value {
        &mut self.frames.last_mut().expect("frame").env
    }

    pub(crate) fn push_scope(&mut self, n: usize) {
        let parent = *self.env_mut();
        let s = self.heap.alloc(Obj {
            slots: vec![Value::HOLE; n],
            ..Obj::new(Value::NULL, Kind::Scope { parent })
        });
        *self.env_mut() = s;
    }

    fn scope_parent(&self, s: Value) -> Value {
        match self.heap.obj(s.as_obj().expect("scope")).kind {
            Kind::Scope { parent } => parent,
            _ => unreachable!("not a scope"),
        }
    }

    pub(crate) fn pop_scope(&mut self) {
        let s = *self.env_mut();
        *self.env_mut() = self.scope_parent(s);
    }

    pub(crate) fn copy_scope(&mut self) {
        let s = *self.env_mut();
        let (parent, slots) =
            (self.scope_parent(s), self.heap.obj(s.as_obj().expect("scope")).slots.clone());
        let copy = self.heap.alloc(Obj { slots, ..Obj::new(Value::NULL, Kind::Scope { parent }) });
        *self.env_mut() = copy;
    }

    fn scope_at(&self, depth: usize) -> u32 {
        let mut s = self.frames.last().expect("frame").env;
        for _ in 0..depth {
            s = self.scope_parent(s);
        }
        s.as_obj().expect("scope")
    }

    pub(crate) fn slot(&self, depth: usize, i: usize) -> Value {
        self.heap.obj(self.scope_at(depth)).slots[i]
    }

    pub(crate) fn set_slot(&mut self, depth: usize, i: usize, v: Value) {
        let s = self.scope_at(depth);
        self.heap.obj_mut(s).slots[i] = v;
    }

    pub(crate) fn this_value(&self) -> Value {
        let t = self.frames.last().expect("frame").this;
        if t.is_nullish() { self.global } else { t }
    }

    #[inline(never)]
    pub(crate) fn closure(&mut self, func: Rc<Func>) -> Value {
        let f = self.frames.last().expect("frame");
        let (env, own) = (f.env, f.this);
        let this = match (func.arrow, func.strict || f.func.arrow) {
            (false, _) => Value::UNDEFINED,
            (_, true) => own,
            _ => self.this_value(),
        };
        self.heap.new_obj(self.intr.function, Kind::Closure { func, env, this })
    }

    // ----- globals -----

    #[inline(never)]
    pub(crate) fn get_global(&mut self, name: Atom, must_exist: bool) -> Result<Value, Throw> {
        if let Some(&(scope, slot, _)) = self.shared.get(&name) {
            return self.set_already(name, scope, slot);
        }
        let g = self.global.as_obj().expect("global");
        match self.find_prop(g, name)? {
            Some(p) if p.flags & ACCESSOR != 0 => self.get_from(g, name, self.global),
            Some(p) => Ok(p.value),
            None => match self.by_id(name) {
                Value::UNDEFINED if must_exist => {
                    let n = self.heap.atom_text(name);
                    Err(self.error(ErrKind::Reference, &format!("{n} is not defined")))
                }
                v => Ok(v),
            },
        }
    }

    #[inline(never)]
    pub(crate) fn set_global_atom(&mut self, name: Atom, v: Value) -> Result<(), Throw> {
        if let Some(&(scope, slot, fixed)) = self.shared.get(&name) {
            self.set_already(name, scope, slot)?;
            if fixed {
                return Err(self.error(ErrKind::Type, "Assignment to constant variable."));
            }
            let i = scope.as_obj().expect("scope");
            self.heap.obj_mut(i).slots[slot] = v;
            return Ok(());
        }
        let g = self.global;
        let _ = self.set_named(g, name, v);
        Ok(())
    }

    /// The `let` or `const` of a script, if its declaration ran.
    fn set_already(&mut self, name: Atom, scope: Value, slot: usize) -> Result<Value, Throw> {
        let v = self.heap.obj(scope.as_obj().expect("scope")).slots[slot];
        if v == Value::HOLE {
            let n = self.heap.atom_text(name);
            let what = format!("cannot use '{n}' before it is set");
            return Err(self.error(ErrKind::Reference, &what));
        }
        Ok(v)
    }

    /// The `Share` instruction.
    #[inline(never)]
    pub(crate) fn share(&mut self, name: Atom, slot: usize, fixed: bool) -> Result<(), Throw> {
        if self.shared.contains_key(&name) && !self.again {
            let n = self.heap.atom_text(name);
            let what = format!("Identifier '{n}' has already been declared");
            return Err(self.error(ErrKind::Syntax, &what));
        }
        let scope = *self.env_mut();
        self.shared.insert(name, (scope, slot, fixed));
        // Where functions found a global of that name is not where it is now.
        let g = self.global.as_obj().expect("global");
        if self.heap.find(self.heap.obj(g), name).is_some() {
            self.forget_globals();
        }
        Ok(())
    }

    #[inline(never)]
    pub(crate) fn def_global(&mut self, name: Atom) {
        let g = self.global.as_obj().expect("global");
        if self.heap.find(self.heap.obj(g), name).is_none() {
            self.heap.add_prop(g, name, Value::UNDEFINED);
        }
    }

    // ----- objects and properties -----

    /// Forgets where functions found globals, as one went or changed.
    pub(crate) fn forget_globals(&mut self) {
        for f in &self.funcs {
            f.globals.iter().for_each(|g| g.set(u32::MAX));
        }
    }

    /// Is `v` something `new` works on?
    pub(crate) fn is_constructor(&self, v: Value) -> bool {
        let Some(i) = v.as_obj() else { return false };
        match &self.heap.obj(i).kind {
            Kind::Closure { func, .. } => !func.method,
            Kind::Native(id) => NATIVES[*id as usize].constructs(),
            Kind::Bound(b) => self.is_constructor(b.0),
            Kind::Proxy { target, .. } => self.is_constructor(*target),
            _ => false,
        }
    }

    pub(crate) fn new_object(&mut self) -> Value {
        self.heap.new_obj(self.intr.object, Kind::Plain)
    }

    #[inline(never)]
    fn new_arguments(&mut self, items: Vec<Value>) -> Value {
        self.heap.bytes += items.len() * 8;
        let list = self.heap.new_obj(self.intr.arguments, Kind::Array(items));
        self.heap.obj_mut(list.as_obj().expect("array")).arguments = true;
        list
    }

    pub(crate) fn new_array(&mut self, items: Vec<Value>) -> Value {
        self.heap.bytes += items.len() * 8;
        self.heap.new_obj(self.intr.array, Kind::Array(items))
    }

    pub(crate) fn literal_push(&mut self, arr: Value, v: Value) {
        self.heap.bytes += 8;
        let i = arr.as_obj().expect("array");
        if let Kind::Array(e) = &mut self.heap.obj_mut(i).kind {
            e.push(v);
        }
        self.heap.sync(i);
    }

    /// Makes a string value from Rust text.
    pub(crate) fn str_value(&mut self, s: &str) -> Value {
        let units: Vec<u16> = s.encode_utf16().collect();
        self.heap.string(&units)
    }

    /// The usual `v[k]`: an array read at a whole-number index it has.
    /// Anything else returns `None` and takes the full path.
    #[inline(always)]
    pub(crate) fn array_get(&self, v: Value, k: Value) -> Option<Value> {
        let (i, n) = (v.as_obj()?, k.is_num().then(|| k.as_num())?);
        let Kind::Array(e) = &self.heap.obj(i).kind else { return None };
        let x = *e.get(n as usize)?;
        // `n as usize` also turns -1, 1.5 and NaN into indexes, so check it.
        (n as usize as f64 == n && x != Value::HOLE).then_some(x)
    }

    /// `arr.length` for a real array, or `None`.
    #[inline(always)]
    pub(crate) fn array_length(&self, v: Value) -> Option<Value> {
        match &self.heap.obj(v.as_obj()?).kind {
            Kind::Array(e) => Some(Value::num(e.len() as f64)),
            _ => None,
        }
    }

    /// Is `v` a function?
    pub(crate) fn is_callable(&self, v: Value) -> bool {
        v.as_obj().is_some_and(|i| match &self.heap.obj(i).kind {
            Kind::Closure { .. } | Kind::Native(_) | Kind::Held(..) | Kind::Bound(_) => true,
            Kind::Proxy { target, .. } => self.is_callable(*target),
            _ => false,
        })
    }

    /// `a instanceof b`
    #[inline(never)]
    pub(crate) fn instance_of(&mut self, a: Value, b: Value) -> Result<Value, Throw> {
        if b.is_obj() {
            let f = self.get_named(b, S_HAS_INSTANCE)?;
            if !f.is_nullish() && f != self.intr_has_instance() {
                let r = self.call_value(f, b, &[a])?;
                return Ok(Value::bool(self.truthy(r)));
            }
        }
        self.plain_instance_of(a, b)
    }

    fn intr_has_instance(&self) -> Value {
        let f = self.heap.obj(self.intr.function.as_obj().expect("object"));
        self.heap.find(f, S_HAS_INSTANCE).map_or(Value::UNDEFINED, |i| f.slots[i])
    }

    /// `a instanceof b` by prototypes alone.
    pub(crate) fn plain_instance_of(&mut self, a: Value, b: Value) -> Result<Value, Throw> {
        if let Some(Kind::Bound(f)) = b.as_obj().map(|i| &self.heap.obj(i).kind) {
            let f = f.0;
            return self.instance_of(a, f);
        }
        if !self.is_callable(b) {
            return Err(
                self.error(ErrKind::Type, "the right side of 'instanceof' is not a function")
            );
        }
        let proto = self.get_named(b, A_PROTOTYPE)?;
        if !a.is_obj() {
            return Ok(Value::FALSE);
        }
        if !proto.is_obj() {
            return Err(self.error(
                ErrKind::Type,
                "the right side of 'instanceof' has a 'prototype' that is not an object",
            ));
        }
        let mut cur = a;
        while let Some(i) = cur.as_obj() {
            cur = self.proto_of(i)?;
            if cur == proto {
                return Ok(Value::TRUE);
            }
        }
        Ok(Value::FALSE)
    }

    // ----- type conversion -----

    pub(crate) fn truthy(&self, v: Value) -> bool {
        if v.is_num() {
            let n = v.as_num();
            return n != 0.0 && !n.is_nan();
        }
        if let Some(s) = v.as_str() {
            return self.heap.str_len(s) > 0;
        }
        if let Some(b) = v.as_big() {
            return self.heap.bigs[b as usize] != num_bigint::BigInt::ZERO;
        }
        v == Value::TRUE || v.is_obj() || v.as_sym().is_some()
    }

    #[inline(never)]
    pub(crate) fn type_of(&mut self, v: Value) -> Value {
        let t = if v.is_num() {
            3
        } else if v.is_str() {
            4
        } else if v.is_bool() {
            2
        } else if v == Value::UNDEFINED || v == Value::HOLE {
            0
        } else if self.is_callable(v) {
            5
        } else if v.as_sym().is_some() {
            6
        } else if v.as_big().is_some() {
            7
        } else {
            1
        };
        self.heap.atom_value(self.intr.type_names[t])
    }

    /// A short description of a value for error messages.
    pub(crate) fn describe(&mut self, v: Value) -> String {
        if v.is_str() {
            let s = self.to_rust_string(v).unwrap_or_default();
            return format!("\"{s}\"");
        }
        if let Some(i) = v.as_obj() {
            return match &self.heap.obj(i).kind {
                Kind::Closure { func, .. } => format!("function {}", func.name),
                Kind::Array(_) => "an array".into(),
                _ => "an object".into(),
            };
        }
        if let Some(a) = v.as_sym() {
            return format!("Symbol({})", self.heap.atom_text(a));
        }
        self.to_rust_string(v).unwrap_or_default()
    }

    /// Turns an object into a primitive by calling its `valueOf` and
    /// `toString` methods (in that order, or the other way for strings).
    pub(crate) fn to_primitive(&mut self, v: Value, prefer_string: bool) -> Result<Value, Throw> {
        if !v.is_obj() {
            return Ok(v);
        }
        self.primitive(v, if prefer_string { "string" } else { "number" })
    }

    /// The same, with the hint `Symbol.toPrimitive` methods are given.
    pub(crate) fn primitive(&mut self, v: Value, hint: &str) -> Result<Value, Throw> {
        if !v.is_obj() {
            return Ok(v);
        }
        let f = self.get_named(v, S_TO_PRIMITIVE)?;
        if !f.is_nullish() {
            let h = self.str_value(hint);
            let r = self.call_value(f, v, &[h])?;
            if r.is_obj() {
                let what = "Cannot convert object to primitive value";
                return Err(self.error(ErrKind::Type, what));
            }
            return Ok(r);
        }
        let prefer_string = hint == "string";
        let order =
            if prefer_string { [A_TO_STRING, A_VALUE_OF] } else { [A_VALUE_OF, A_TO_STRING] };
        for key in order {
            let m = self.get_named(v, key)?;
            if self.is_callable(m) {
                self.temp.push(v);
                let r = self.call_value(m, v, &[]);
                self.temp.pop();
                let r = r?;
                if !r.is_obj() {
                    return Ok(r);
                }
            }
        }
        Err(self.error(ErrKind::Type, "Cannot convert object to primitive value"))
    }

    #[inline]
    pub(crate) fn to_number(&mut self, v: Value) -> Result<f64, Throw> {
        if v.is_num() { Ok(v.as_num()) } else { self.to_number_slow(v) }
    }

    #[inline(never)]
    fn to_number_slow(&mut self, v: Value) -> Result<f64, Throw> {
        if let Some(s) = v.as_str() {
            return Ok(convert::str_to_num(&self.heap.flat(s)));
        }
        if v.as_sym().is_some() || v.as_big().is_some() {
            let kind = if v.as_big().is_some() { "BigInt" } else { "Symbol" };
            let what = format!("Cannot convert a {kind} value to a number");
            return Err(self.error(ErrKind::Type, &what));
        }
        Ok(match v {
            Value::TRUE => 1.0,
            Value::FALSE | Value::NULL => 0.0,
            _ if v.is_obj() => {
                let p = self.to_primitive(v, false)?;
                return self.to_number(p);
            }
            _ => f64::NAN,
        })
    }

    #[inline(never)]
    pub(crate) fn to_string_value(&mut self, v: Value) -> Result<Value, Throw> {
        if v.is_str() {
            return Ok(v);
        }
        if v.is_obj() {
            let p = self.to_primitive(v, true)?;
            return self.to_string_value(p);
        }
        if v.is_num() {
            return Ok(self.str_value(&convert::num_to_string(v.as_num())));
        }
        if let Some(b) = v.as_big() {
            let text = self.heap.bigs[b as usize].to_string();
            return Ok(self.str_value(&text));
        }
        if v.as_sym().is_some() {
            return Err(self.error(ErrKind::Type, "Cannot convert a Symbol value to a string"));
        }
        Ok(self.str_value(self.type_text(v)))
    }

    /// The text of `true`, `false`, `null` or `undefined`.
    fn type_text(&self, v: Value) -> &'static str {
        match v {
            Value::TRUE => "true",
            Value::FALSE => "false",
            Value::NULL => "null",
            _ => "undefined",
        }
    }

    /// `String(v)` as a Rust string.
    pub(crate) fn to_rust_string(&mut self, v: Value) -> Result<String, Throw> {
        let s = self.to_string_value(v)?;
        Ok(String::from_utf16_lossy(&self.heap.flat(s.as_str().expect("string"))))
    }

    /// Joins two strings. Long results become ropes, so building a string
    /// piece by piece does not copy it again and again.
    pub(crate) fn concat(&mut self, a: Value, b: Value) -> Result<Value, Throw> {
        let (sa, sb) = (a.as_str().expect("string"), b.as_str().expect("string"));
        let (la, lb) = (self.heap.str_len(sa), self.heap.str_len(sb));
        if la + lb > (1 << 28) {
            return Err(self.error(ErrKind::Range, "Invalid string length"));
        }
        if self.heap.bytes + (la + lb) * 2 > self.opts.memory_limit {
            return Err(Throw::Abort(Abort::OutOfMemory));
        }
        if la == 0 {
            return Ok(b);
        }
        if lb == 0 {
            return Ok(a);
        }
        if la + lb < 64 {
            let mut u = self.heap.flat(sa).to_vec();
            u.extend_from_slice(&self.heap.flat(sb));
            return Ok(self.heap.string(&u));
        }
        Ok(Value::str(self.heap.alloc_str(Str::Rope {
            left: sa,
            right: sb,
            len: (la + lb) as u32,
        })))
    }

    /// Joins two short primitives into one flat string in a single step,
    /// without making a string for each side first. `None` when a side is
    /// a long string, which [`Engine::concat`] joins as a rope instead.
    fn short_concat(&mut self, a: Value, b: Value) -> Option<Value> {
        // A short string has at most 24 units and a printed number at most
        // 25, so both sides always fit in this buffer on the stack.
        if [a, b].iter().any(|v| v.as_sym().is_some() || v.as_big().is_some()) {
            return None;
        }
        let (mut out, mut len) = ([0u16; 64], 0);
        for v in [a, b] {
            let (flat, text, mut digits): (Units, Vec<u16>, _);
            digits = [0u16; 24];
            let units: &[u16] = if let Some(s) = v.as_str() {
                if self.heap.str_len(s) > 24 {
                    return None;
                }
                flat = self.heap.flat(s);
                &flat
            } else if let Some(d) =
                v.is_num().then_some(v.as_num()).and_then(|n| convert::whole_units(n, &mut digits))
            {
                d
            } else {
                let rust = if v.is_num() {
                    convert::num_to_string(v.as_num())
                } else {
                    self.type_text(v).into()
                };
                text = rust.encode_utf16().collect();
                &text
            };
            out[len..len + units.len()].copy_from_slice(units);
            len += units.len();
        }
        Some(self.heap.string(&out[..len]))
    }

    #[inline(never)]
    pub(crate) fn add_slow(&mut self, a: Value, b: Value) -> Result<Value, Throw> {
        let (pa, pb) = if a.is_obj() || b.is_obj() {
            let pa = self.primitive(a, "default")?;
            self.temp.push(pa);
            let pb = self.primitive(b, "default");
            self.temp.pop();
            (pa, pb?)
        } else {
            (a, b)
        };
        if pa.is_str() || pb.is_str() {
            if let Some(v) = self.short_concat(pa, pb) {
                return Ok(v);
            }
            let sa = self.to_string_value(pa)?;
            self.temp.push(sa);
            let sb = self.to_string_value(pb);
            self.temp.pop();
            return self.concat(sa, sb?);
        }
        if pa.as_big().is_some() || pb.as_big().is_some() {
            return self.big_math(pa, pb, "add_slow");
        }
        Ok(Value::num(self.to_number(pa)? + self.to_number(pb)?))
    }

    fn numbers(&mut self, a: Value, b: Value) -> Result<(f64, f64), Throw> {
        Ok((self.to_number(a)?, self.to_number(b)?))
    }

    /// Compares two values with `<` rules. `None` means a NaN was involved.
    fn compare(&mut self, a: Value, b: Value) -> Result<Option<Ordering>, Throw> {
        let pa = self.to_primitive(a, false)?;
        self.temp.push(pa);
        let pb = self.to_primitive(b, false);
        self.temp.pop();
        let pb = pb?;
        if let (Some(x), Some(y)) = (pa.as_str(), pb.as_str()) {
            let (x, y) = (self.heap.flat(x), self.heap.flat(y));
            return Ok(Some(x.cmp(&y)));
        }
        if pa.as_big().is_some() || pb.as_big().is_some() {
            return Ok(self.big_compare(pa, pb));
        }
        let (x, y) = self.numbers(pa, pb)?;
        Ok(x.partial_cmp(&y))
    }

    pub(crate) fn strict_equals(&mut self, a: Value, b: Value) -> bool {
        if a.is_num() && b.is_num() {
            return a.as_num() == b.as_num();
        }
        if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
            // Names that differ are two.
            if x == y || a.is_name() && b.is_name() {
                return x == y;
            }
            return self.heap.str_len(x) == self.heap.str_len(y)
                && self.heap.flat(x) == self.heap.flat(y);
        }
        if let (Some(x), Some(y)) = (a.as_big(), b.as_big()) {
            return self.heap.bigs[x as usize] == self.heap.bigs[y as usize];
        }
        a == b
    }

    pub(crate) fn loose_equals(&mut self, a: Value, b: Value) -> Result<bool, Throw> {
        if a.is_nullish() || b.is_nullish() {
            return Ok(a.is_nullish() && b.is_nullish());
        }
        if a.is_obj() && b.is_obj()
            || a.is_num() && b.is_num()
            || a.is_str() && b.is_str()
            || a.is_bool() && b.is_bool()
        {
            return Ok(self.strict_equals(a, b));
        }
        if a.is_obj() || b.is_obj() {
            let (pa, pb) = (self.to_primitive(a, false)?, self.to_primitive(b, false)?);
            return self.loose_equals(pa, pb);
        }
        if a.as_sym().is_some() || b.as_sym().is_some() {
            return Ok(a == b);
        }
        if a.as_big().is_some() || b.as_big().is_some() {
            return Ok(self.big_compare(a, b) == Some(Ordering::Equal));
        }
        // Mixed primitives: compare as numbers.
        let (x, y) = self.numbers(a, b)?;
        Ok(x == y)
    }

    // ----- errors -----

    /// The innermost [`STACK_LIMIT`] calls as (function name, line) pairs,
    /// innermost first.
    pub(crate) fn stack(&self) -> Vec<(String, u32)> {
        let n = self.frames.len();
        self.frames
            .iter()
            .enumerate()
            .rev()
            // The library's own functions tell a page nothing.
            .filter(|(_, f)| !f.func.library)
            .take(STACK_LIMIT)
            .map(|(k, f)| {
                let pc = if k + 1 == n { self.cur_pc } else { f.pc.saturating_sub(1) };
                (f.func.name.clone(), f.func.line_at(pc))
            })
            .collect()
    }

    /// Makes an error object of `kind` with a message and a stack.
    pub(crate) fn make_error(&mut self, kind: ErrKind, message: &str) -> Value {
        self.named_error(kind, builtins::ERROR_NAMES[kind as usize], message)
    }

    /// An error object of `kind` that goes by another name, like the
    /// `NotFoundError` of a DOM method.
    pub(crate) fn named_error(&mut self, kind: ErrKind, name: &str, message: &str) -> Value {
        let e = self.heap.new_obj(self.intr.errors[kind as usize], Kind::Plain);
        let i = e.as_obj().expect("object");
        if !message.is_empty() {
            let m = self.str_value(message);
            self.heap.add_with(i, A_MESSAGE, m, HIDDEN);
        }
        if name != builtins::ERROR_NAMES[kind as usize] {
            let n = self.str_value(name);
            self.heap.add_with(i, A_NAME, n, HIDDEN);
        }
        let mut stack =
            if message.is_empty() { name.to_string() } else { format!("{name}: {message}") };
        for (name, line) in self.stack() {
            let name = if name.is_empty() { "<anonymous>" } else { &name };
            stack.push_str(&format!("\n    at {name} (line {line})"));
        }
        let s = self.str_value(&stack);
        self.heap.add_with(i, A_STACK, s, HIDDEN);
        e
    }

    pub(crate) fn error(&mut self, kind: ErrKind, message: &str) -> Throw {
        Throw::Value(self.make_error(kind, message))
    }
}

// Slow paths for the arithmetic and comparison instructions. They stay
// out of Glow's loop, which keeps the loop small and fast.
macro_rules! slow_ops {
    ($($name:ident: |$vm:ident, $a:ident, $b:ident| $e:expr;)*) => {
        impl Engine {
            $(#[inline(never)]
            pub(crate) fn $name(&mut self, $a: Value, $b: Value) -> Result<Value, Throw> {
                let $vm = self;
                $e
            })*
        }
    };
}
macro_rules! num_ops {
    ($($name:ident: |$x:ident, $y:ident| $e:expr;)*) => {
        slow_ops! { $($name: |vm, a, b| {
            let (a, b) = (vm.to_primitive(a, false)?, vm.to_primitive(b, false)?);
            if a.as_big().is_some() || b.as_big().is_some() {
                return vm.big_math(a, b, stringify!($name));
            }
            let ($x, $y) = vm.numbers(a, b)?;
            Ok($e)
        };)* }
    };
}
num_ops! {
    sub_slow: |x, y| Value::num(x - y);
    mul_slow: |x, y| Value::num(x * y);
    div_slow: |x, y| Value::num(x / y);
    mod_slow: |x, y| Value::num(x % y);
    exp_slow: |x, y| Value::num(convert::pow(x, y));
    and_slow: |x, y| Value::num((convert::to_i32(x) & convert::to_i32(y)) as f64);
    or_slow: |x, y| Value::num((convert::to_i32(x) | convert::to_i32(y)) as f64);
    xor_slow: |x, y| Value::num((convert::to_i32(x) ^ convert::to_i32(y)) as f64);
    shl_slow: |x, y| Value::num(convert::to_i32(x).wrapping_shl(convert::to_i32(y) as u32) as f64);
    shr_slow: |x, y| Value::num(convert::to_i32(x).wrapping_shr(convert::to_i32(y) as u32) as f64);
    ushr_slow: |x, y| Value::num((convert::to_i32(x) as u32).wrapping_shr(convert::to_i32(y) as u32) as f64);
}

slow_ops! {
    loose_eq: |vm, a, b| vm.loose_equals(a, b).map(Value::bool);
    loose_ne: |vm, a, b| vm.loose_equals(a, b).map(|r| Value::bool(!r));
    strict_eq: |vm, a, b| Ok(Value::bool(vm.strict_equals(a, b)));
    strict_ne: |vm, a, b| Ok(Value::bool(!vm.strict_equals(a, b)));
    lt_slow: |vm, a, b| Ok(Value::bool(vm.compare(a, b)? == Some(Ordering::Less)));
    le_slow: |vm, a, b| Ok(Value::bool(matches!(vm.compare(a, b)?, Some(Ordering::Less | Ordering::Equal))));
    gt_slow: |vm, a, b| Ok(Value::bool(vm.compare(a, b)? == Some(Ordering::Greater)));
    ge_slow: |vm, a, b| Ok(Value::bool(matches!(vm.compare(a, b)?, Some(Ordering::Greater | Ordering::Equal))));
}
