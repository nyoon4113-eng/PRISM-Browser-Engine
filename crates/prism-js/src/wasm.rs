// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! WebAssembly. Wasmtime compiles and runs it; this is the way from a
//! script there and back. What scripts see of it is in
//! `lib/page/wasm.js`, which knows functions, memories, tables and globals
//! by the numbers they have here.
//!
//! Calls go both ways: a script calls a function of a module, which calls a
//! function of the script, and so on. The store that all of it lives in is
//! lent to Wasmtime for as long as a call takes, so what a script asks in
//! the middle of one goes through what Wasmtime lent on ([`Wasm::lent`]).

use crate::builtins::{arg, native_id};
use crate::convert::to_i32;
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::{Bytes, Kind};
use crate::value::Value;
use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wasmtime as w;
use wasmtime::{AsContext, AsContextMut};

type Got<T = Value> = Result<T, Throw>;
type Context<'a> = w::StoreContextMut<'a, Crossing>;

/// How often it is asked whether something that runs may go on.
const TICK: Duration = Duration::from_millis(50);
/// The most bytes of modules that are kept compiled for the next page.
const MOST_KEPT: usize = 64 << 20;

/// What a store holds for us: whose it is, while a call is on.
struct Crossing {
    vm: *mut Engine,
    /// When the clock was first asked about this call.
    started: Option<Instant>,
}

/// A value of a script that WebAssembly holds, by its number in
/// [`Wasm::held`]; the number is free again when nothing holds it.
struct Hold(u32, Arc<Mutex<Vec<u32>>>);

impl Drop for Hold {
    fn drop(&mut self) {
        if let Ok(mut free) = self.1.lock() {
            free.push(self.0);
        }
    }
}

/// What a value must be on the other side.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ty {
    I32,
    I64,
    F32,
    F64,
    Func,
    Extern,
    /// Scripts cannot have or give one, like a `v128`.
    Other,
}

/// A value on its way over.
#[derive(Clone, Copy)]
enum Raw {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    /// By its number.
    Func(Option<u32>),
    Extern(Value),
}

struct Sig {
    takes: Vec<Ty>,
    gives: Vec<Ty>,
    /// It is only about numbers, at most this many at once: such calls need
    /// no more care.
    plain: Option<usize>,
}

impl Raw {
    /// For a function that is only about numbers.
    fn plain(self) -> w::ValRaw {
        match self {
            Raw::I32(n) => w::ValRaw::i32(n),
            Raw::I64(n) => w::ValRaw::i64(n),
            Raw::F32(n) => w::ValRaw::f32(n.to_bits()),
            Raw::F64(n) => w::ValRaw::f64(n.to_bits()),
            Raw::Func(_) | Raw::Extern(_) => unreachable!("not a number"),
        }
    }
}

/// A memory whose bytes a script has as an `ArrayBuffer`.
struct Shown {
    memory: w::Memory,
    buffer: Value,
    size: usize,
}

type Compiled = Result<w::Module, String>;

#[derive(Default)]
pub(crate) struct Wasm {
    store: Option<w::Store<Crossing>>,
    /// What compiles for this engine: things of one are nothing to the
    /// other.
    engine: Option<w::Engine>,
    /// The [`Context`] of the call that is on.
    lent: Option<NonNull<()>>,
    modules: Vec<w::Module>,
    jobs: HashMap<u32, Receiver<Compiled>>,
    last_job: u32,
    things: Vec<w::Extern>,
    /// For each function among the `things`.
    sigs: HashMap<u32, (w::Func, Rc<Sig>)>,
    /// The one called last.
    last: Option<(u32, w::Func, Rc<Sig>)>,
    /// Functions a script has, by what Wasmtime knows them by.
    funcs: HashMap<usize, u32>,
    seen: HashMap<u32, Value>,
    shown: HashMap<u32, Shown>,
    /// Functions of scripts that modules import.
    given: Vec<Value>,
    held: Vec<Value>,
    free: Arc<Mutex<Vec<u32>>>,
    /// What a script threw on its way through WebAssembly.
    thrown: Option<Throw>,
}

impl Wasm {
    pub fn values(&self) -> impl Iterator<Item = Value> + '_ {
        let thrown = match &self.thrown {
            Some(Throw::Value(v)) => Some(*v),
            _ => None,
        };
        let shown = self.shown.values().map(|s| s.buffer);
        let lists = self.given.iter().chain(&self.held).chain(self.seen.values()).copied();
        lists.chain(shown).chain(thrown)
    }

    fn engine_for(&mut self, bytes: &[u8]) -> w::Engine {
        let choose = || shared().choose(bytes).clone();
        self.engine.get_or_insert_with(choose).clone()
    }

    /// Whoever has the bytes of a memory that has grown has nothing now, as
    /// the web wants it.
    fn look_at_memories(&mut self, ctx: impl AsContext) -> Vec<Value> {
        let ctx = ctx.as_context();
        let gone = self.shown.extract_if(|_, s| s.memory.data_size(&ctx) != s.size);
        gone.map(|(_, s)| s.buffer).collect()
    }
}

/// The compilers, and the modules they made. All pages share them.
struct Shared {
    /// Makes code that runs as fast as it can, and takes long to make.
    good: w::Engine,
    /// Makes code in about a tenth of the time that runs less than half as
    /// fast. Computers of some kinds have none.
    quick: Option<w::Engine>,
    kept: Mutex<Vec<(Arc<[u8]>, w::Module)>>,
    /// Those on the way to another thread.
    sent: Mutex<Vec<w::Module>>,
}

/// Modules up to this many bytes are made well at once: that takes no longer
/// than a tenth of a second.
const SMALL: usize = 100_000;
/// How long a page has the computer for itself before one that was made
/// quickly is made well too, for the next time.
const LATER: Duration = Duration::from_secs(3);

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let config = |good: bool| {
            let mut config = w::Config::new();
            config.epoch_interruption(true).wasm_backtrace_max_frames(None);
            config.wasm_exceptions(good).wasm_tail_call(good);
            if !good {
                config.strategy(w::Strategy::Winch);
            }
            config
        };
        let good = w::Engine::new(&config(true)).expect("the settings go together");
        let quick = w::Engine::new(&config(false)).ok();
        let clocks: Vec<w::Engine> = quick.iter().chain([&good]).cloned().collect();
        let tick = move || {
            loop {
                std::thread::sleep(TICK);
                clocks.iter().for_each(w::Engine::increment_epoch);
            }
        };
        // Without it nothing is stopped, which is all it is for.
        let _ = std::thread::Builder::new().name("wasm clock".into()).spawn(tick);
        Shared { good, quick, kept: Mutex::default(), sent: Mutex::default() }
    })
}

impl Shared {
    fn kept(&self) -> std::sync::MutexGuard<'_, Vec<(Arc<[u8]>, w::Module)>> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn find(&self, bytes: &[u8], engine: &w::Engine) -> Option<w::Module> {
        let kept = self.kept();
        let mut kept = kept.iter();
        let same =
            |k: &&(Arc<[u8]>, w::Module)| w::Engine::same(k.1.engine(), engine) && *k.0 == *bytes;
        kept.find(same).map(|k| k.1.clone())
    }

    /// Which of the two a page is to use whose first module this is.
    fn choose(&self, bytes: &[u8]) -> &w::Engine {
        match &self.quick {
            Some(quick) if bytes.len() > SMALL && self.find(bytes, &self.good).is_none() => quick,
            _ => &self.good,
        }
    }

    fn make(&self, bytes: &Arc<[u8]>, engine: &w::Engine) -> Compiled {
        if let Some(module) = self.find(bytes, engine) {
            return Ok(module);
        }
        let module = w::Module::from_binary(engine, bytes).map_err(|e| format!("{e:#}"))?;
        let mut kept = self.kept();
        let mut size = bytes.len() + kept.iter().map(|k| k.0.len()).sum::<usize>();
        while size > MOST_KEPT && !kept.is_empty() {
            size -= kept.remove(0).0.len();
        }
        kept.push((bytes.clone(), module.clone()));
        Ok(module)
    }

    fn compile(&'static self, bytes: Arc<[u8]>, engine: &w::Engine) -> Compiled {
        if !bytes.starts_with(b"\0asm") {
            return Err("expected magic word 00 61 73 6d, found something else @+0".into());
        }
        if w::Engine::same(engine, &self.good) {
            return self.make(&bytes, engine);
        }
        // The quick one does not know everything.
        let Ok(module) = self.make(&bytes, engine) else {
            return self.make(&bytes, &self.good);
        };
        if self.find(&bytes, &self.good).is_none() {
            let well = move || {
                std::thread::sleep(LATER);
                // On one core, and not on all of them.
                let one = rayon::ThreadPoolBuilder::new().num_threads(1).build();
                if let Ok(one) = one {
                    let _ = one.install(|| self.make(&bytes, &self.good));
                }
            };
            let _ = std::thread::Builder::new().name("wasm".into()).spawn(well);
        }
        Ok(module)
    }
}

fn ty_of(t: &w::ValType) -> Ty {
    match t {
        w::ValType::I32 => Ty::I32,
        w::ValType::I64 => Ty::I64,
        w::ValType::F32 => Ty::F32,
        w::ValType::F64 => Ty::F64,
        w::ValType::V128 => Ty::Other,
        w::ValType::Ref(r) if r.heap_type().is_func() => Ty::Func,
        w::ValType::Ref(r) if r.heap_type().is_extern() => Ty::Extern,
        w::ValType::Ref(_) => Ty::Other,
    }
}

fn name_of(t: &w::ValType) -> &'static str {
    match ty_of(t) {
        Ty::I32 => "i32",
        Ty::I64 => "i64",
        Ty::F32 => "f32",
        Ty::F64 => "f64",
        Ty::Func => "anyfunc",
        Ty::Extern => "externref",
        Ty::Other => "v128",
    }
}

fn kind_of(t: &w::ExternType) -> &'static str {
    match t {
        w::ExternType::Func(_) => "function",
        w::ExternType::Memory(_) => "memory",
        w::ExternType::Table(_) => "table",
        w::ExternType::Global(_) => "global",
        w::ExternType::Tag(_) => "tag",
    }
}

fn sig_of(t: &w::FuncType) -> Sig {
    let list = |l: &mut dyn Iterator<Item = w::ValType>| l.map(|t| ty_of(&t)).collect();
    let (takes, gives): (Vec<Ty>, Vec<Ty>) = (list(&mut t.params()), list(&mut t.results()));
    let number = |t: &Ty| matches!(t, Ty::I32 | Ty::I64 | Ty::F32 | Ty::F64);
    let most = takes.len().max(gives.len());
    let plain = most <= 16 && gives.len() < 2 && takes.iter().chain(&gives).all(number);
    Sig { takes, gives, plain: plain.then_some(most) }
}

/// Runs `f` with the store, wherever it is now.
fn with<R>(vm: &mut Engine, f: impl FnOnce(&mut Engine, Context) -> R) -> R {
    if let Some(lent) = vm.wasm.lent {
        // SAFETY: `lent` is set only while the call it is of waits in
        // `from_wasm`, which does not touch its context meanwhile, and what
        // is made of it here does not outlive this call.
        let ctx = unsafe { lent.cast::<Context>().as_mut() };
        return f(vm, ctx.as_context_mut());
    }
    let mut store = vm.wasm.store.take().unwrap_or_else(|| {
        let crossing = Crossing { vm: std::ptr::null_mut(), started: None };
        // A script that makes a memory before its first module: whatever that
        // is, the good one knows it.
        let engine = vm.wasm.engine.get_or_insert_with(|| shared().good.clone());
        let mut store = w::Store::new(engine, crossing);
        store.epoch_deadline_callback(|mut ctx| {
            let crossing = ctx.data_mut();
            let started = *crossing.started.get_or_insert_with(Instant::now);
            // SAFETY: this is asked in the middle of a call, and `vm` is
            // whose call it is.
            let vm = unsafe { &mut *crossing.vm };
            Ok(match vm.host.may_go_on(started.elapsed()) {
                true => w::UpdateDeadline::Continue(1),
                false => w::UpdateDeadline::Interrupt,
            })
        });
        store
    });
    let done = f(vm, store.as_context_mut());
    vm.wasm.store = Some(store);
    done
}

impl Engine {
    /// A script's value as one of WebAssembly.
    fn to_raw(&mut self, v: Value, ty: Ty) -> Got<Raw> {
        Ok(match ty {
            Ty::I32 if v.is_num() => Raw::I32(to_i32(v.as_num())),
            Ty::I32 => Raw::I32(to_i32(self.to_number(v)?)),
            Ty::I64 => Raw::I64(self.big_low_bits(v)? as i64),
            Ty::F32 => Raw::F32(self.to_number(v)? as f32),
            Ty::F64 => Raw::F64(self.to_number(v)?),
            Ty::Extern => Raw::Extern(v),
            Ty::Func if v == Value::NULL => Raw::Func(None),
            Ty::Func => match self.wasm_number(v) {
                Some(n) => Raw::Func(Some(n)),
                None => {
                    let what = "WebAssembly objects are opaque: function-typed object expected";
                    return Err(self.error(ErrKind::Type, what));
                }
            },
            Ty::Other => {
                let what = "type incompatibility when transforming from/to JS";
                return Err(self.error(ErrKind::Type, what));
            }
        })
    }

    /// The number of a function that is one of WebAssembly.
    fn wasm_number(&self, v: Value) -> Option<u32> {
        match &self.heap.obj(v.as_obj()?).kind {
            Kind::Held(id, n) if *id == native_id("wasmCalled") => Some(n.as_num() as u32),
            _ => None,
        }
    }

    fn raw_to_val(&mut self, mut ctx: impl AsContextMut, raw: Raw) -> Got<w::Val> {
        Ok(match raw {
            Raw::I32(n) => w::Val::I32(n),
            Raw::I64(n) => w::Val::I64(n),
            Raw::F32(n) => w::Val::F32(n.to_bits()),
            Raw::F64(n) => w::Val::F64(n.to_bits()),
            Raw::Func(None) => w::Val::FuncRef(None),
            Raw::Func(Some(n)) => match &self.wasm.things[n as usize] {
                w::Extern::Func(f) => w::Val::FuncRef(Some(*f)),
                _ => unreachable!("not a function"),
            },
            Raw::Extern(Value::NULL) => w::Val::ExternRef(None),
            Raw::Extern(v) => {
                let free = self.wasm.free.lock().ok().and_then(|mut f| f.pop());
                let at = match free {
                    Some(at) => {
                        self.wasm.held[at as usize] = v;
                        at
                    }
                    None => {
                        // Before there are many more, those nobody holds go.
                        if self.wasm.held.len().is_power_of_two() && self.wasm.held.len() > 4096 {
                            let _ = ctx.as_context_mut().gc(None);
                        }
                        self.wasm.held.push(v);
                        self.wasm.held.len() as u32 - 1
                    }
                };
                match w::ExternRef::new(ctx, Hold(at, self.wasm.free.clone())) {
                    Ok(r) => r.into(),
                    Err(e) => return Err(self.wasm_error("RangeError", &e.to_string())),
                }
            }
        })
    }

    fn val_to_js(&mut self, mut ctx: impl AsContextMut, val: &w::Val) -> Got {
        Ok(match val {
            w::Val::I32(n) => Value::num(f64::from(*n)),
            w::Val::I64(n) => self.new_big((*n).into()),
            w::Val::F32(n) => Value::num(f64::from(f32::from_bits(*n))),
            w::Val::F64(n) => Value::num(f64::from_bits(*n)),
            w::Val::FuncRef(None) | w::Val::ExternRef(None) => Value::NULL,
            w::Val::FuncRef(Some(f)) => {
                let known = f.to_raw(ctx.as_context_mut()) as usize;
                let n = match self.wasm.funcs.get(&known) {
                    Some(&n) => n,
                    None => {
                        let sig = sig_of(&f.ty(ctx.as_context_mut()));
                        let n = self.wasm.things.len() as u32;
                        self.wasm.things.push((*f).into());
                        self.wasm.sigs.insert(n, (*f, Rc::new(sig)));
                        self.wasm.funcs.insert(known, n);
                        n
                    }
                };
                self.wasm_function(n)
            }
            w::Val::ExternRef(Some(r)) => {
                let r = r.to_rooted(ctx.as_context_mut()).ok();
                let data = r.and_then(|r| r.data(ctx.as_context()).ok().flatten());
                let hold = data.and_then(|d| d.downcast_ref::<Hold>());
                hold.map_or(Value::UNDEFINED, |h| self.wasm.held[h.0 as usize])
            }
            _ => {
                let what = "type incompatibility when transforming from/to JS";
                return Err(self.error(ErrKind::Type, what));
            }
        })
    }

    /// The function a script has for the one with this number.
    fn wasm_function(&mut self, n: u32) -> Value {
        if let Some(&f) = self.wasm.seen.get(&n) {
            return f;
        }
        let kind = Kind::Held(native_id("wasmCalled"), Value::num(n.into()));
        let f = self.heap.new_obj(self.intr.function, kind);
        self.wasm.seen.insert(n, f);
        f
    }

    /// An error of the kind the library has for this name.
    fn wasm_error(&mut self, name: &str, what: &str) -> Throw {
        let (name, what) = (self.str_value(name), self.str_value(what));
        match self.ask_hook("wasmfail", &[name, what]) {
            Err(e) => e,
            Ok(_) => Throw::Value(Value::UNDEFINED),
        }
    }

    /// What went wrong in WebAssembly, as Chrome says it.
    fn trapped(&mut self, e: &w::Error) -> Throw {
        if let Some(thrown) = self.wasm.thrown.take() {
            return thrown;
        }
        use w::Trap::*;
        let what = match e.downcast_ref::<w::Trap>() {
            Some(StackOverflow) => {
                return self.error(ErrKind::Range, "Maximum call stack size exceeded");
            }
            Some(UnreachableCodeReached) => "unreachable",
            Some(MemoryOutOfBounds) => "memory access out of bounds",
            Some(TableOutOfBounds) => "table index is out of bounds",
            Some(IndirectCallToNull) => "null function",
            Some(BadSignature) => "function signature mismatch",
            Some(IntegerOverflow) => "divide result unrepresentable",
            Some(IntegerDivisionByZero) => "divide by zero",
            Some(BadConversionToInteger) => "float unrepresentable in integer range",
            Some(NullReference) => "dereferencing a null pointer",
            Some(Interrupt) => "it ran too long",
            _ => return self.wasm_error("RuntimeError", &format!("{e:#}")),
        };
        self.wasm_error("RuntimeError", what)
    }

    fn drop_grown(&mut self, ctx: impl AsContext) {
        if self.wasm.shown.is_empty() {
            return;
        }
        for buffer in self.wasm.look_at_memories(ctx) {
            if let Some(i) = buffer.as_obj() {
                self.heap.obj_mut(i).kind = Kind::Bytes(Bytes::default());
            }
        }
    }

    fn call_wasm(&mut self, n: u32, args: &[Value]) -> Got {
        let (f, sig) = match &self.wasm.last {
            Some((last, f, sig)) if *last == n => (*f, sig.clone()),
            _ => {
                let (f, sig) = self.wasm.sigs[&n].clone();
                self.wasm.last = Some((n, f, sig.clone()));
                (f, sig)
            }
        };
        if let Some(most) = sig.plain {
            return self.call_plain(f, &sig, most, args);
        }
        let mut raws = Vec::with_capacity(sig.takes.len());
        for (i, &ty) in sig.takes.iter().enumerate() {
            raws.push(self.to_raw(arg(args, i), ty)?);
        }
        if sig.gives.contains(&Ty::Other) {
            self.to_raw(Value::UNDEFINED, Ty::Other)?;
        }
        with(self, |vm, mut ctx| {
            vm.enter(&mut ctx);
            let mut scope = w::RootScope::new(ctx);
            let mut vals = Vec::with_capacity(raws.len());
            for raw in raws {
                vals.push(vm.raw_to_val(&mut scope, raw)?);
            }
            let mut out = vec![w::Val::I32(0); sig.gives.len()];
            let went = f.call(&mut scope, &vals, &mut out);
            vm.drop_grown(&scope);
            if let Err(e) = went {
                return Err(vm.trapped(&e));
            }
            match &out[..] {
                [] => Ok(Value::UNDEFINED),
                [one] => vm.val_to_js(&mut scope, one),
                all => {
                    let mut list = Vec::with_capacity(all.len());
                    for v in all {
                        list.push(vm.val_to_js(&mut scope, v)?);
                    }
                    Ok(vm.new_array(list))
                }
            }
        })
    }

    /// Makes ready for a call.
    fn enter(&mut self, ctx: &mut Context) {
        ctx.data_mut().vm = self;
        if self.wasm.lent.is_none() {
            ctx.data_mut().started = None;
            ctx.set_epoch_deadline(1);
        }
    }

    /// [`Engine::call_wasm`] for functions of numbers, without all that
    /// others need.
    fn call_plain(&mut self, f: w::Func, sig: &Sig, most: usize, args: &[Value]) -> Got {
        let mut room = [w::ValRaw::i32(0); 16];
        for (i, &ty) in sig.takes.iter().enumerate() {
            room[i] = self.to_raw(arg(args, i), ty)?.plain();
        }
        with(self, |vm, mut ctx| {
            vm.enter(&mut ctx);
            // SAFETY: there is room for all it takes and gives, and what it
            // takes is there, as its own type says.
            let went = unsafe { f.call_unchecked(&mut ctx, &mut room[..most]) };
            vm.drop_grown(&ctx);
            match (went, sig.gives.first()) {
                (Err(e), _) => Err(vm.trapped(&e)),
                (_, None) => Ok(Value::UNDEFINED),
                (_, Some(&ty)) => Ok(vm.plain_to_js(room[0], ty)),
            }
        })
    }

    fn plain_to_js(&mut self, v: w::ValRaw, ty: Ty) -> Value {
        match ty {
            Ty::I32 => Value::num(f64::from(v.get_i32())),
            Ty::I64 => self.new_big(v.get_i64().into()),
            Ty::F32 => Value::num(f64::from(f32::from_bits(v.get_f32()))),
            _ => Value::num(f64::from_bits(v.get_f64())),
        }
    }

    /// Makes a function of WebAssembly from one of a script.
    fn give(&mut self, ctx: Context, f: Value, ty: w::FuncType) -> w::Func {
        let at = self.wasm.given.len();
        self.wasm.given.push(f);
        let sig = sig_of(&ty);
        if sig.plain.is_some() {
            let run = move |mut caller: w::Caller<Crossing>, room: &mut [_]| {
                // SAFETY: as below.
                let vm = unsafe { &mut *caller.data().vm };
                let mut ctx = caller.as_context_mut();
                let done = plain_from_wasm(vm, &mut ctx, at, &sig, room);
                ctx.data_mut().vm = vm;
                done.map_err(|e| {
                    vm.wasm.thrown = Some(e);
                    w::Error::msg("a script threw")
                })
            };
            // SAFETY: it reads and writes what its type says.
            return unsafe { w::Func::new_unchecked(ctx, ty, run) };
        }
        w::Func::new(ctx, ty, move |mut caller, args, out| {
            // SAFETY: `call_wasm` or `start` set it to the engine that waits
            // for this very call, and touches it only after.
            let vm = unsafe { &mut *caller.data().vm };
            let mut ctx = caller.as_context_mut();
            let done = from_wasm(vm, &mut ctx, at, &sig, args, out);
            // The script may have run others of these.
            ctx.data_mut().vm = vm;
            done.map_err(|e| {
                vm.wasm.thrown = Some(e);
                w::Error::msg("a script threw")
            })
        })
    }
}

/// A module calls the function of a script with this number.
fn from_wasm(
    vm: &mut Engine,
    ctx: &mut Context,
    at: usize,
    sig: &Sig,
    args: &[w::Val],
    out: &mut [w::Val],
) -> Got<()> {
    vm.drop_grown(&*ctx);
    let mut given = Vec::with_capacity(args.len());
    let held = vm.temp.len();
    for v in args {
        given.push(vm.val_to_js(&mut *ctx, v)?);
    }
    vm.temp.extend_from_slice(&given);
    let was = vm.wasm.lent.replace(NonNull::from(&mut *ctx).cast());
    let mut run = || {
        let f = vm.wasm.given[at];
        let gave = vm.call_value(f, Value::UNDEFINED, &given)?;
        vm.temp.push(gave);
        let list = match sig.gives.len() {
            0 | 1 => vec![gave],
            _ => vm.list_of(gave)?,
        };
        let mut raws = Vec::with_capacity(sig.gives.len());
        for (i, &ty) in sig.gives.iter().enumerate() {
            raws.push(vm.to_raw(arg(&list, i), ty)?);
        }
        Ok(raws)
    };
    let raws = run();
    vm.wasm.lent = was;
    vm.temp.truncate(held);
    for (raw, out) in raws?.into_iter().zip(out) {
        *out = vm.raw_to_val(&mut *ctx, raw)?;
    }
    Ok(())
}

/// The same for one that is only about numbers.
fn plain_from_wasm(
    vm: &mut Engine,
    ctx: &mut Context,
    at: usize,
    sig: &Sig,
    room: &mut [std::mem::MaybeUninit<w::ValRaw>],
) -> Got<()> {
    vm.drop_grown(&*ctx);
    let mut given = [Value::UNDEFINED; 16];
    for (i, &ty) in sig.takes.iter().enumerate() {
        // SAFETY: what it takes was put there.
        given[i] = vm.plain_to_js(unsafe { room[i].assume_init() }, ty);
    }
    let was = vm.wasm.lent.replace(NonNull::from(&mut *ctx).cast());
    let f = vm.wasm.given[at];
    let gave = vm.call_value(f, Value::UNDEFINED, &given[..sig.takes.len()]);
    let raw = match (gave, sig.gives.first()) {
        (Ok(v), Some(&ty)) => vm.to_raw(v, ty).map(Some),
        (gave, _) => gave.map(|_| None),
    };
    vm.wasm.lent = was;
    if let Some(raw) = raw? {
        room[0].write(raw.plain());
    }
    Ok(())
}

/// The function a script calls for one of WebAssembly.
pub(crate) fn called(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let n = vm.held.as_num() as u32;
    vm.call_wasm(n, a)
}

/// `N.wasm(what, ...)`: all the library asks.
pub(crate) fn wasm(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let what = vm.to_rust_string(arg(a, 0))?;
    let number = |vm: &mut Engine, i: usize| vm.to_number(arg(a, i));
    let bytes = |vm: &mut Engine| -> Got<Vec<u8>> {
        let view = vm.view_of(arg(a, 1))?;
        let end = view.offset + vm.view_len(&view);
        Ok(vm.bytes(view.buffer)[view.offset..end].to_vec())
    };
    let word = |vm: &mut Engine, made: Compiled| match made {
        Ok(module) => {
            let own = vm.wasm.engine.get_or_insert_with(|| module.engine().clone());
            if !w::Engine::same(own, module.engine()) {
                // Nothing was made with the other yet.
                if vm.wasm.store.is_some() || vm.wasm.lent.is_some() {
                    return vm.str_value("it does not go with the modules that are here");
                }
                vm.wasm.engine = Some(module.engine().clone());
            }
            vm.wasm.modules.push(module);
            Value::num(vm.wasm.modules.len() as f64 - 1.0)
        }
        Err(e) => vm.str_value(&e),
    };
    match &*what {
        "there" => Ok(Value::TRUE),
        "valid" => {
            let bytes = bytes(vm)?;
            Ok(Value::bool(w::Module::validate(&shared().good, &bytes).is_ok()))
        }
        "compile" => {
            let bytes: Arc<[u8]> = bytes(vm)?.into();
            let engine = vm.wasm.engine_for(&bytes);
            let made = shared().compile(bytes, &engine);
            Ok(word(vm, made))
        }
        // The same beside the page.
        "later" => {
            let bytes: Arc<[u8]> = bytes(vm)?.into();
            let engine = vm.wasm.engine_for(&bytes);
            let (tell, told) = channel();
            let run = move || {
                let _ = tell.send(shared().compile(bytes, &engine));
            };
            let _ = std::thread::Builder::new().name("wasm".into()).spawn(run);
            vm.wasm.last_job += 1;
            vm.wasm.jobs.insert(vm.wasm.last_job, told);
            Ok(Value::num(vm.wasm.last_job.into()))
        }
        "ready" => {
            let id = number(vm, 1)? as u32;
            let made = match vm.wasm.jobs.get(&id).map(Receiver::try_recv) {
                Some(Ok(made)) => made,
                Some(Err(TryRecvError::Empty)) => return Ok(Value::NULL),
                _ => Err("it could not be compiled".into()),
            };
            vm.wasm.jobs.remove(&id);
            Ok(word(vm, made))
        }
        "send" => {
            let n = number(vm, 1)? as usize;
            let module = vm.wasm.modules[n].clone();
            let mut sent = shared().sent.lock().unwrap_or_else(|e| e.into_inner());
            sent.push(module);
            Ok(Value::num(sent.len() as f64 - 1.0))
        }
        "take" => {
            let n = number(vm, 1)? as usize;
            let module = {
                let sent = shared().sent.lock().unwrap_or_else(|e| e.into_inner());
                sent.get(n).cloned()
            };
            Ok(word(vm, module.ok_or_else(|| "there is no such module".into())))
        }
        "module" => {
            let n = number(vm, 1)? as usize;
            let module = vm.wasm.modules[n].clone();
            let mut lines = Vec::new();
            for i in module.imports() {
                lines.push(["import", kind_of(&i.ty()), i.module(), i.name()].map(str::to_owned));
            }
            for e in module.exports() {
                lines.push(["export", kind_of(&e.ty()), "", e.name()].map(str::to_owned));
            }
            let mut list = Vec::new();
            for line in lines {
                let line = line.map(|s| vm.str_value(&s)).to_vec();
                list.push(vm.new_array(line));
            }
            Ok(vm.new_array(list))
        }
        "start" => {
            let n = number(vm, 1)? as usize;
            let module = vm.wasm.modules[n].clone();
            let Some(Kind::Array(given)) = arg(a, 2).as_obj().map(|i| &vm.heap.obj(i).kind) else {
                return Ok(Value::NULL);
            };
            let given = given.clone();
            start(vm, &module, &given)
        }
        "memory" => {
            let first = number(vm, 1)?;
            let most = arg(a, 2).is_num().then(|| arg(a, 2).as_num() as u32);
            let made = w::MemoryType::new(first as u32, most)
                .and_then(|ty| with(vm, |_, ctx| w::Memory::new(ctx, ty)));
            match made {
                Ok(m) => Ok(vm.wasm_thing(m)),
                Err(e) => Err(vm.error(ErrKind::Range, &format!("WebAssembly.Memory(): {e:#}"))),
            }
        }
        "table" => {
            let (first, most) = (number(vm, 2)? as u32, arg(a, 3));
            let most = most.is_num().then(|| most.as_num() as u32);
            let func = vm.to_rust_string(arg(a, 1))? == "anyfunc";
            let init = vm.to_raw(arg(a, 4), if func { Ty::Func } else { Ty::Extern })?;
            let of = if func { w::RefType::FUNCREF } else { w::RefType::EXTERNREF };
            let made = with(vm, |vm, ctx| {
                let mut scope = w::RootScope::new(ctx);
                let init = vm.raw_to_val(&mut scope, init)?.ref_().expect("a reference");
                let ty = w::TableType::new(of, first, most);
                Ok(ty.and_then(|ty| w::Table::new(&mut scope, ty, init)))
            })?;
            match made {
                Ok(t) => Ok(vm.wasm_thing(t)),
                Err(e) => Err(vm.error(ErrKind::Range, &format!("WebAssembly.Table(): {e:#}"))),
            }
        }
        "global" => {
            let (of, ty) = match &*vm.to_rust_string(arg(a, 1))? {
                "i32" => (w::ValType::I32, Ty::I32),
                "i64" => (w::ValType::I64, Ty::I64),
                "f32" => (w::ValType::F32, Ty::F32),
                "f64" => (w::ValType::F64, Ty::F64),
                "externref" => (w::ValType::EXTERNREF, Ty::Extern),
                "anyfunc" => (w::ValType::FUNCREF, Ty::Func),
                _ => {
                    let what = "WebAssembly.Global(): its type must be a WebAssembly type";
                    return Err(vm.error(ErrKind::Type, what));
                }
            };
            let change =
                if vm.truthy(arg(a, 2)) { w::Mutability::Var } else { w::Mutability::Const };
            let first = vm.to_raw(arg(a, 3), ty)?;
            let made = with(vm, |vm, ctx| {
                let mut scope = w::RootScope::new(ctx);
                let first = vm.raw_to_val(&mut scope, first)?;
                Ok(w::Global::new(&mut scope, w::GlobalType::new(of, change), first))
            })?;
            match made {
                Ok(g) => Ok(vm.wasm_thing(g)),
                Err(e) => Err(vm.error(ErrKind::Range, &e.to_string())),
            }
        }
        _ => {
            let n = number(vm, 1)? as u32;
            match vm.wasm.things.get(n as usize) {
                Some(&w::Extern::Memory(m)) => memory(vm, &what, n, m, a),
                Some(&w::Extern::Table(t)) => table(vm, &what, t, a),
                Some(&w::Extern::Global(g)) => global(vm, &what, g, a),
                _ => Ok(Value::NULL),
            }
        }
    }
}

impl Engine {
    fn wasm_thing(&mut self, thing: impl Into<w::Extern>) -> Value {
        self.wasm.things.push(thing.into());
        Value::num(self.wasm.things.len() as f64 - 1.0)
    }
}

fn memory(vm: &mut Engine, what: &str, n: u32, m: w::Memory, a: &[Value]) -> Got {
    if what == "grow" {
        let more = vm.to_number(arg(a, 2))?;
        let was = with(vm, |vm, mut ctx| {
            let was = m.grow(&mut ctx, more as u64);
            vm.drop_grown(&ctx);
            was
        });
        return match was {
            Ok(was) => {
                // Even one that grows by nothing gets another buffer.
                if let Some(Shown { buffer, .. }) = vm.wasm.shown.remove(&n) {
                    let i = buffer.as_obj().expect("a buffer");
                    vm.heap.obj_mut(i).kind = Kind::Bytes(Bytes::default());
                }
                Ok(Value::num(was as f64))
            }
            Err(_) => Err(
                vm.error(ErrKind::Range, "WebAssembly.Memory.grow(): Maximum memory size exceeded")
            ),
        };
    }
    // "buffer"
    with(vm, |vm, ctx| vm.drop_grown(&ctx));
    if let Some(shown) = vm.wasm.shown.get(&n) {
        return Ok(shown.buffer);
    }
    let (at, size) = with(vm, |_, ctx| (m.data_ptr(&ctx), m.data_size(&ctx)));
    // SAFETY: the memory lives as long as the store, which is dropped with
    // the engine and never before; and the buffer is emptied as soon as the
    // memory is another size, before a script runs again.
    let bytes = unsafe { Bytes::outside(at, size) };
    let buffer = vm.heap.new_obj(vm.intr.buffer, Kind::Bytes(bytes));
    vm.wasm.shown.insert(n, Shown { memory: m, buffer, size });
    Ok(buffer)
}

fn table(vm: &mut Engine, what: &str, t: w::Table, a: &[Value]) -> Got {
    let of = with(vm, |_, ctx| ty_of(&w::ValType::Ref(t.ty(&ctx).element().clone())));
    let bad = |vm: &mut Engine, what: &str| Err(vm.error(ErrKind::Range, what));
    match what {
        "size" => Ok(Value::num(with(vm, |_, ctx| t.size(&ctx)) as f64)),
        "get" => {
            let at = vm.to_number(arg(a, 2))? as u64;
            let got = with(vm, |vm, ctx| {
                let mut scope = w::RootScope::new(ctx);
                let got = t.get(&mut scope, at)?;
                Some(vm.val_to_js(&mut scope, &got.into()))
            });
            match got {
                Some(got) => got,
                None => bad(vm, "WebAssembly.Table.get(): invalid address in table"),
            }
        }
        "set" | "growtable" => {
            let n = vm.to_number(arg(a, 2))? as u64;
            let v = vm.to_raw(arg(a, 3), of)?;
            let done = with(vm, |vm, ctx| {
                let mut scope = w::RootScope::new(ctx);
                let v = vm.raw_to_val(&mut scope, v)?.ref_().expect("a reference");
                Ok(match what {
                    "set" => t.set(&mut scope, n, v).map(|()| 0),
                    _ => t.grow(&mut scope, n, v),
                })
            })?;
            match done {
                Ok(_) if what == "set" => Ok(Value::UNDEFINED),
                Ok(was) => Ok(Value::num(was as f64)),
                Err(_) => bad(vm, "WebAssembly.Table: invalid address, or too large"),
            }
        }
        _ => Ok(Value::NULL),
    }
}

fn global(vm: &mut Engine, what: &str, g: w::Global, a: &[Value]) -> Got {
    if what == "value" {
        return with(vm, |vm, ctx| {
            let mut scope = w::RootScope::new(ctx);
            let v = g.get(&mut scope);
            vm.val_to_js(&mut scope, &v)
        });
    }
    let ty = with(vm, |_, ctx| g.ty(&ctx));
    if ty.mutability() == w::Mutability::Const {
        let what = "set WebAssembly.Global.value: Can't set the value of an immutable global.";
        return Err(vm.error(ErrKind::Type, what));
    }
    let v = vm.to_raw(arg(a, 2), ty_of(ty.content()))?;
    with(vm, |vm, ctx| {
        let mut scope = w::RootScope::new(ctx);
        let v = vm.raw_to_val(&mut scope, v)?;
        let _ = g.set(&mut scope, v);
        Ok(Value::UNDEFINED)
    })
}

/// Makes an instance: `given` has something for each import, a function or
/// the number of another thing. Gives a list of `[name, kind, what]`.
fn start(vm: &mut Engine, module: &w::Module, given: &[Value]) -> Got {
    let mut wants = Vec::new();
    for (i, import) in module.imports().enumerate() {
        let (ty, given) = (import.ty(), arg(given, i));
        let at = format!(
            "WebAssembly.Instance(): Import #{i} \"{}\" \"{}\"",
            import.module(),
            import.name()
        );
        let raw = match &ty {
            w::ExternType::Func(_) => vm.wasm_number(given).map(|n| Raw::Func(Some(n))),
            // A plain number is a global too.
            w::ExternType::Global(g) if !arg(a_pair(vm, given), 0).is_num() => {
                Some(vm.to_raw(given, ty_of(g.content()))?)
            }
            _ => None,
        };
        wants.push((ty, given, raw, at));
    }
    let done = with(vm, |vm, mut ctx| {
        let mut list = Vec::new();
        for (ty, given, raw, at) in wants {
            let thing = match (ty, raw) {
                (w::ExternType::Func(_), Some(Raw::Func(Some(n)))) => {
                    vm.wasm.things[n as usize].clone()
                }
                (w::ExternType::Func(ty), _) => vm.give(ctx.as_context_mut(), given, ty).into(),
                (w::ExternType::Global(ty), Some(raw)) => {
                    let mut scope = w::RootScope::new(ctx.as_context_mut());
                    let v = vm.raw_to_val(&mut scope, raw)?;
                    let made = w::Global::new(&mut scope, ty, v);
                    match made {
                        Ok(g) => g.into(),
                        Err(_) => {
                            let what =
                                format!("{at}: global import must be a WebAssembly.Global object");
                            return Err(vm.wasm_error("LinkError", &what));
                        }
                    }
                }
                _ => {
                    let n = arg(a_pair(vm, given), 0).as_num() as usize;
                    vm.wasm.things[n].clone()
                }
            };
            list.push(thing);
        }
        vm.enter(&mut ctx);
        let made = w::Instance::new(&mut ctx, module, &list);
        vm.drop_grown(&ctx);
        let instance = match made {
            Ok(i) => i,
            Err(e) if vm.wasm.thrown.is_some() || e.is::<w::Trap>() => return Err(vm.trapped(&e)),
            Err(e) => {
                let what = format!("WebAssembly.Instance(): {e:#}");
                return Err(vm.wasm_error("LinkError", &what));
            }
        };
        let all: Vec<(String, w::Extern)> =
            instance.exports(&mut ctx).map(|e| (e.name().to_owned(), e.into_extern())).collect();
        Ok(all)
    })?;
    let mut list = Vec::new();
    for (name, thing) in done {
        let kind = match &thing {
            w::Extern::Func(_) => "function",
            w::Extern::Memory(_) => "memory",
            w::Extern::Table(_) => "table",
            w::Extern::Global(_) => "global",
            _ => "tag",
        };
        let what = match thing {
            w::Extern::Func(f) => with(vm, |vm, ctx| vm.val_to_js(ctx, &w::Val::FuncRef(Some(f))))?,
            thing => {
                let more = match &thing {
                    w::Extern::Global(g) => {
                        let ty = with(vm, |_, ctx| g.ty(&ctx));
                        name_of(ty.content())
                    }
                    _ => "",
                };
                let more = vm.str_value(more);
                let n = vm.wasm_thing(thing);
                vm.new_array(vec![n, more])
            }
        };
        let (name, kind) = (vm.str_value(&name), vm.str_value(kind));
        list.push(vm.new_array(vec![name, kind, what]));
    }
    Ok(vm.new_array(list))
}

/// The numbers in `[n]`, which is how the library gives a thing by number.
fn a_pair(vm: &Engine, v: Value) -> &[Value] {
    match v.as_obj().map(|i| &vm.heap.obj(i).kind) {
        Some(Kind::Array(l)) if l.len() == 1 => l,
        _ => &[],
    }
}
