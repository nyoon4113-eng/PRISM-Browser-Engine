// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Focus: the third light level. A small function that only does math on
//! numbers, and calls functions like itself, becomes a plain machine
//! function, like the code a C compiler writes.
//!
//! Glow and Ray keep every value boxed in the engine's registers and push
//! a frame record for every call, so Glow can take over at any moment.
//! Focus can skip all of that because of one fact it checks first: such a
//! function changes nothing but its result and the fuel it spends. So its
//! numbers stay plain doubles on the machine stack, a call is one `call`
//! instruction with the arguments in xmm0..xmm3, and the result comes back
//! in xmm0.
//!
//! When anything unusual happens (the fuel runs out, or the next call
//! would go deeper than Glow allows), Focus *gives up*: it throws its
//! whole run away, puts the fuel back, and lets Glow and Ray make the same
//! call the usual way. Nothing else had changed, so they do exactly the
//! same work and stop at exactly the same place, with the same error.
//! Focus never has to reproduce an error itself.

use crate::compiler::Func;
use crate::engine::Engine;
use crate::heap::Kind;
use crate::ops::Op;
use crate::ray::{Inst, decode, exec::Code};
use crate::value::Value;
use std::collections::HashMap;

/// Arguments come in xmm0..xmm3, so a Focus function has at most four.
pub const MAX_PARAMS: usize = 4;
/// The most machine stack a Focus run may use; deeper runs give up.
const STACK: usize = 256 << 10;

/// Machine code for one function, and what it relies on.
pub struct Focus {
    code: Code,
    /// Where the function itself starts, for calls from other Focus code.
    body: usize,
    params: usize,
    /// Global places that must still hold these functions: the code calls
    /// them directly (its own callees' needs included).
    pub needs: Vec<(u32, *const Func)>,
    /// The most registers, and machine stack bytes, a call of any function
    /// in this code uses (for the depth Focus may go to).
    pub regs: usize,
    frame: usize,
}

impl std::fmt::Debug for Focus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Focus({} needs)", self.needs.len())
    }
}

impl Focus {
    /// Runs the function on `args`, spending `fuel` the way Glow would,
    /// with at most `depth` calls in progress at once. `None` means Focus
    /// gave up: then `fuel` is as it was.
    pub fn run(&self, args: &[f64], fuel: &mut u64, depth: usize) -> Option<f64> {
        assert_eq!(args.len(), self.params, "a Focus call takes exactly its parameters");
        let depth = depth.min(STACK / self.frame) as u64;
        let mut out = 0.0;
        // SAFETY: `build` wrote this code for exactly this signature (System
        // V: args in rdi, fuel in rsi, depth in rdx, out in rcx, the result
        // in eax). It reads `params` numbers from `args` (checked above),
        // reads and writes `*fuel`, writes `*out`, and touches nothing else
        // but its own machine stack, which `depth` keeps below `STACK`
        // bytes: every call takes at most `frame` bytes.
        let r = unsafe {
            let f: extern "C" fn(*const f64, *mut u64, u64, *mut f64) -> u32 =
                std::mem::transmute(self.code.ptr());
            f(args.as_ptr(), fuel, depth, &mut out)
        };
        (r == 0).then_some(out)
    }
}

/// What a register holds at some point of a function.
#[derive(Clone, Copy, PartialEq)]
enum Ty {
    Num,
    /// The closure of this function, read from this global place.
    Fn(u32, *const Func),
    /// Anything else: Focus never reads it.
    Other,
}

/// The function a global place holds now, if it holds a closure.
pub(crate) fn global_func(vm: &Engine, place: u32) -> Option<*const Func> {
    let g = vm.heap.obj(vm.global.as_obj()?);
    match &vm.heap.obj(g.slots.get(place as usize)?.as_obj()?).kind {
        Kind::Closure { func, .. } => Some(std::rc::Rc::as_ptr(func)),
        _ => None,
    }
}

/// The Focus code of `f`, built the first time it is asked for. `None`
/// when `f` is not a Focus function.
pub(crate) fn get<'f>(vm: &Engine, f: &'f Func) -> Option<&'f Focus> {
    get_in(vm, f, &mut Vec::new())
}

/// `busy` are the functions being built: a call back to one of them (two
/// functions calling each other) is not supported.
fn get_in<'f>(vm: &Engine, f: &'f Func, busy: &mut Vec<*const Func>) -> Option<&'f Focus> {
    // Nobody called it yet, so there is nothing to build from.
    if f.asleep.is_some() {
        return None;
    }
    if let Some(x) = f.focus.get() {
        return x.as_ref();
    }
    if busy.contains(&(f as *const Func)) {
        return None;
    }
    busy.push(f);
    let built = build(vm, f, busy);
    busy.pop();
    f.focus.get_or_init(|| built).as_ref()
}

/// Bytes of machine stack one call of `f` takes: its registers, rounded so
/// the stack stays 16-byte aligned, and the return address.
fn frame_bytes(f: &Func) -> usize {
    (f.regs as usize | 1) * 8 + 8
}

/// The register an instruction writes, if any.
fn dst(i: &Inst) -> Option<i64> {
    use Op::*;
    match i.op {
        Mov | LoadInt | LoadNum | Add | Sub | Mul | Div | Inc | Dec | GetGlobal | Call => {
            Some(i.args[0])
        }
        IncJmpLt => Some(i.args[0]),
        _ => None,
    }
}

/// Checks that `f` is a Focus function (every instruction that can run is
/// math on registers known to hold numbers, a jump, a call of a Focus
/// function read from a global, or a return of a number), then writes its
/// machine code.
fn build(vm: &Engine, f: &Func, busy: &mut Vec<*const Func>) -> Option<Focus> {
    use Op::*;
    let (params, consts) = (f.params as usize, f.consts.len());
    if !cfg!(all(feature = "jit", target_arch = "x86_64", target_os = "linux"))
        || params > MAX_PARAMS
        || !f.handlers.is_empty()
    {
        return None;
    }
    let insts = decode(f);
    let index: HashMap<usize, usize> = insts.iter().enumerate().map(|(k, i)| (i.pc, k)).collect();
    // Constants are read straight from the code, so nothing may write them.
    let is_const = |r: i64| (params..params + consts).contains(&(r as usize));
    let mut start = vec![Ty::Other; f.regs as usize];
    start[..params].fill(Ty::Num);
    for (j, c) in f.consts.iter().enumerate() {
        start[params + j] = if c.is_num() { Ty::Num } else { Ty::Other };
    }
    // What each register holds where each instruction starts (None: the
    // instruction never runs), worked out until nothing changes.
    let mut seen: Vec<Option<Vec<Ty>>> = vec![None; insts.len()];
    let mut work = vec![(0, start)];
    let mut callees: HashMap<usize, Option<&Focus>> = HashMap::new();
    let (mut needs, mut regs, mut frame) = (Vec::new(), f.regs as usize, frame_bytes(f));
    while let Some((k, t)) = work.pop() {
        let t = match &seen[k] {
            Some(old) => {
                let merged: Vec<Ty> =
                    old.iter().zip(&t).map(|(a, b)| if a == b { *a } else { Ty::Other }).collect();
                if &merged == old {
                    continue;
                }
                merged
            }
            None => t,
        };
        seen[k] = Some(t.clone());
        let (i, mut t) = (&insts[k], t);
        let a = &i.args;
        let num = |t: &[Ty], r: i64| t[r as usize] == Ty::Num;
        if dst(i).is_some_and(is_const) {
            return None;
        }
        match i.op {
            Mov => t[a[0] as usize] = t[a[1] as usize],
            LoadInt | LoadNum => t[a[0] as usize] = Ty::Num,
            Add | Sub | Mul | Div if num(&t, a[1]) && num(&t, a[2]) => t[a[0] as usize] = Ty::Num,
            Inc | Dec if num(&t, a[1]) => t[a[0] as usize] = Ty::Num,
            JmpLt | JmpNotLt | JmpLe | JmpNotLe | JmpGt | JmpNotGt | JmpGe | JmpNotGe
            | IncJmpLt
                if num(&t, a[0]) && num(&t, a[1]) => {}
            Jmp => {}
            GetGlobal => {
                let place = vm.global_slot(f, a[1] as usize)? as u32;
                t[a[0] as usize] = global_func(vm, place).map_or(Ty::Other, |g| Ty::Fn(place, g));
            }
            Call => {
                let Ty::Fn(place, g) = t[a[1] as usize] else { return None };
                // SAFETY: `g` came from a closure in the heap just now, and
                // compiled functions live as long as the engine.
                let gf = unsafe { &*g };
                if a[2] != gf.params as i64 || !(0..a[2]).all(|j| num(&t, a[3] + j)) {
                    return None;
                }
                let callee = if std::ptr::eq(g, f) {
                    None
                } else {
                    let c = get_in(vm, gf, busy)?;
                    needs.extend_from_slice(&c.needs);
                    (regs, frame) = (regs.max(c.regs), frame.max(c.frame));
                    Some(c)
                };
                needs.push((place, g));
                callees.insert(i.pc, callee);
                t[a[0] as usize] = Ty::Num;
            }
            Ret if num(&t, a[0]) => continue,
            _ => return None,
        }
        if let Some(target) = i.target {
            work.push((index[&target], t.clone()));
        }
        if i.op != Jmp {
            if k + 1 == insts.len() {
                return None;
            }
            work.push((k + 1, t));
        }
    }
    needs.sort_unstable_by_key(|n| n.0);
    needs.dedup();
    let mut a = Out::default();
    a.prologue_and_body(f, &insts, &seen, &callees);
    let body = a.body;
    Some(Focus { code: Code::new(&a.finish())?, body, params, needs, regs, frame })
}

/// Where a number operand is: a register on the stack, or a constant
/// written into the code.
#[derive(Clone, Copy)]
enum Src {
    Slot(i64),
    Lit(u64),
}

/// A place a rel32 field points to.
enum To {
    Pc(usize),
    Body,
    GiveUp,
    Lit(u64),
}

/// A tiny assembler for Focus code. Registers: rsp = the frame (register
/// `r` at [rsp + 8r]), rsi = fuel left, rdx = calls Focus may still make,
/// rbx = the stack pointer to give up to, xmm0..xmm3 = arguments, xmm0 =
/// the result.
#[derive(Default)]
struct Out {
    b: Vec<u8>,
    labels: HashMap<usize, usize>,
    fixups: Vec<(usize, To)>,
    body: usize,
    /// The frame's size, below the return address.
    size: u32,
    consts: Vec<(i64, u64)>,
}

impl Out {
    fn bytes(&mut self, b: &[u8]) {
        self.b.extend_from_slice(b);
    }
    fn rel32(&mut self, t: To) {
        self.fixups.push((self.b.len(), t));
        self.bytes(&[0; 4]);
    }
    fn src(&self, r: i64) -> Src {
        match self.consts.iter().find(|c| c.0 == r) {
            Some(&(_, bits)) => Src::Lit(bits),
            None => Src::Slot(r),
        }
    }
    /// An SSE instruction `pre 0F op` with xmm register `x` and memory `s`.
    fn sse(&mut self, pre: u8, op: u8, x: u8, s: Src) {
        self.bytes(&[pre, 0x0F, op]);
        match s {
            Src::Slot(r) => {
                self.bytes(&[0x84 | x << 3, 0x24]); // [rsp + disp32]
                self.bytes(&(8 * r as u32).to_le_bytes());
            }
            Src::Lit(bits) => {
                self.bytes(&[0x05 | x << 3]); // [rip + disp32]
                self.rel32(To::Lit(bits));
            }
        }
    }
    fn load(&mut self, x: u8, r: i64) {
        let s = self.src(r);
        self.sse(0xF2, 0x10, x, s); // movsd xmm, src
    }
    fn store(&mut self, r: i64) {
        self.sse(0xF2, 0x11, 0, Src::Slot(r)); // movsd [rsp + 8r], xmm0
    }
    /// Spends one unit of fuel, or gives up when none is left.
    fn fuel(&mut self) {
        self.bytes(&[0x48, 0x83, 0xEE, 0x01, 0x0F, 0x82]); // sub rsi, 1; jb
        self.rel32(To::GiveUp);
    }
    /// A jump to `t` when `cc` holds; a backward one is a loop turn.
    fn branch(&mut self, cc: u8, pc: usize, t: usize) {
        if t > pc {
            self.bytes(&[0x0F, cc]);
            return self.rel32(To::Pc(t));
        }
        self.bytes(&[0x0F, cc ^ 1, 0, 0, 0, 0]); // not taken: skip
        let skip = self.b.len();
        self.fuel();
        self.bytes(&[0xE9]);
        self.rel32(To::Pc(t));
        let n = (self.b.len() - skip) as u32;
        self.b[skip - 4..skip].copy_from_slice(&n.to_le_bytes());
    }

    /// The way in from Rust, then the function itself.
    fn prologue_and_body(
        &mut self,
        f: &Func,
        insts: &[Inst],
        seen: &[Option<Vec<Ty>>],
        callees: &HashMap<usize, Option<&Focus>>,
    ) {
        use Op::*;
        let params = f.params as usize;
        self.consts =
            (f.consts.iter().enumerate()).map(|(j, c)| ((params + j) as i64, c.0)).collect();
        self.size = frame_bytes(f) as u32 - 8;
        // push rbx; push rbp; push r12; rbx = rsp; rbp = &fuel; r12 = out;
        // rsi = fuel. Three pushes keep calls 16-byte aligned.
        self.bytes(&[0x53, 0x55, 0x41, 0x54, 0x48, 0x89, 0xE3, 0x48, 0x89, 0xF5]);
        self.bytes(&[0x49, 0x89, 0xCC, 0x48, 0x8B, 0x36]);
        for j in 0..params as u8 {
            self.bytes(&[0xF2, 0x0F, 0x10, 0x47 | j << 3, 8 * j]); // movsd xmmj, [rdi + 8j]
        }
        self.bytes(&[0xE8]);
        self.rel32(To::Body);
        // fuel = rsi; *out = xmm0; return 0.
        self.bytes(&[0x48, 0x89, 0x75, 0x00, 0xF2, 0x41, 0x0F, 0x11, 0x04, 0x24]);
        self.bytes(&[0x31, 0xC0, 0x41, 0x5C, 0x5D, 0x5B, 0xC3]);
        // The function: a call's fuel, one more call in progress, the frame,
        // and the arguments into their registers.
        self.body = self.b.len();
        self.fuel();
        self.bytes(&[0x48, 0x83, 0xEA, 0x01, 0x0F, 0x82]); // sub rdx, 1; jb
        self.rel32(To::GiveUp);
        self.bytes(&[0x48, 0x81, 0xEC]); // sub rsp, size
        self.bytes(&self.size.to_le_bytes());
        for j in 0..params as i64 {
            self.sse(0xF2, 0x11, j as u8, Src::Slot(j));
        }
        let one = Src::Lit(1f64.to_bits());
        for (i, t) in insts.iter().zip(seen) {
            let Some(t) = t else { continue };
            let (a, pc) = (&i.args, i.pc);
            self.labels.insert(pc, self.b.len());
            match i.op {
                LoadInt | LoadNum => {
                    let n = if i.op == LoadInt { a[1] as f64 } else { f.nums[a[1] as usize] };
                    self.sse(0xF2, 0x10, 0, Src::Lit(n.to_bits()));
                    self.store(a[0]);
                }
                Mov if t[a[1] as usize] == Ty::Num => {
                    self.load(0, a[1]);
                    self.store(a[0]);
                }
                // Moving a function: nothing to do, calls know their callee.
                Mov | GetGlobal => {}
                Add | Sub | Mul | Div => {
                    let op = match i.op {
                        Add => 0x58,
                        Sub => 0x5C,
                        Mul => 0x59,
                        _ => 0x5E,
                    };
                    self.load(0, a[1]);
                    let s = self.src(a[2]);
                    self.sse(0xF2, op, 0, s);
                    self.store(a[0]);
                }
                Inc | Dec => {
                    self.load(0, a[1]);
                    self.sse(0xF2, if i.op == Inc { 0x58 } else { 0x5C }, 0, one);
                    self.store(a[0]);
                }
                Jmp => {
                    let t = i.target.expect("target");
                    if t < pc {
                        self.fuel();
                    }
                    self.bytes(&[0xE9]);
                    self.rel32(To::Pc(t));
                }
                IncJmpLt => {
                    // a += 1; jump back while b > a.
                    self.load(0, a[0]);
                    self.sse(0xF2, 0x58, 0, one);
                    self.store(a[0]);
                    self.load(1, a[1]);
                    self.bytes(&[0x66, 0x0F, 0x2E, 0xC8]); // ucomisd xmm1, xmm0
                    self.branch(0x87, pc, i.target.expect("target"));
                }
                Call => {
                    for j in 0..a[2] {
                        self.load(j as u8, a[3] + j);
                    }
                    match callees[&pc] {
                        None => {
                            self.bytes(&[0xE8]);
                            self.rel32(To::Body);
                        }
                        Some(c) => {
                            self.bytes(&[0x48, 0xB8]); // mov rax, address; call rax
                            self.bytes(&(c.code.ptr() as u64 + c.body as u64).to_le_bytes());
                            self.bytes(&[0xFF, 0xD0]);
                        }
                    }
                    self.store(a[0]);
                }
                Ret => {
                    self.load(0, a[0]);
                    self.bytes(&[0x48, 0x81, 0xC4]); // add rsp, size
                    self.bytes(&self.size.to_le_bytes());
                    self.bytes(&[0x48, 0xFF, 0xC2, 0xC3]); // inc rdx; ret
                }
                // The comparison jumps. `ucomisd x, y` compares x with y, and
                // a < b is b > a, so Lt and Le put b first; "above" fails on
                // NaN, as < does. A jump's opposite condition is cc ^ 1.
                op => {
                    let (first, ok) = match op {
                        JmpLt | JmpNotLt => (a[1], 0x87),
                        JmpLe | JmpNotLe => (a[1], 0x83),
                        JmpGt | JmpNotGt => (a[0], 0x87),
                        _ => (a[0], 0x83),
                    };
                    let second = if first == a[0] { a[1] } else { a[0] };
                    self.load(0, first);
                    let s = self.src(second);
                    self.sse(0x66, 0x2E, 0, s); // ucomisd xmm0, second
                    let want = matches!(op, JmpLt | JmpLe | JmpGt | JmpGe);
                    self.branch(if want { ok } else { ok ^ 1 }, pc, i.target.expect("target"));
                }
            }
        }
    }

    /// Writes the way out for giving up and the constants, and fills in
    /// every rel32 field.
    fn finish(mut self) -> Vec<u8> {
        // Giving up: back to the stack pointer of the way in, and return 1.
        let give_up = self.b.len();
        self.bytes(&[0x48, 0x89, 0xDC, 0xB8, 1, 0, 0, 0, 0x41, 0x5C, 0x5D, 0x5B, 0xC3]);
        while !self.b.len().is_multiple_of(8) {
            self.b.push(0xCC);
        }
        let mut lits: HashMap<u64, usize> = HashMap::new();
        for (_, t) in &self.fixups {
            if let To::Lit(bits) = *t {
                lits.entry(bits).or_insert_with(|| {
                    self.b.extend_from_slice(&bits.to_le_bytes());
                    self.b.len() - 8
                });
            }
        }
        for (at, t) in &self.fixups {
            let dest = match t {
                To::Pc(pc) => self.labels[pc],
                To::Body => self.body,
                To::GiveUp => give_up,
                To::Lit(bits) => lits[bits],
            };
            let rel = dest as i64 - (*at as i64 + 4);
            self.b[*at..at + 4].copy_from_slice(&(rel as i32).to_le_bytes());
        }
        self.b
    }
}

/// A Focus call, made by `Engine::call_op`: `Some(result)` when Focus ran
/// the call to its end, `None` when Glow and Ray should make it as usual
/// (nothing has changed then).
pub(crate) fn call(
    vm: &mut Engine,
    f: &Func,
    from: usize,
    argc: usize,
    top: usize,
) -> Option<Value> {
    if f.warm.get() != 0
        || argc != f.params as usize
        || !vm.ray_on
        || vm.trail.on()
        || vm.heap.bytes >= vm.heap.next_gc
    {
        return None;
    }
    let code = get(vm, f)?;
    if !code.needs.iter().all(|&(place, g)| global_func(vm, place) == Some(g)) {
        return None;
    }
    let mut x = [0.0; MAX_PARAMS];
    for (x, v) in x.iter_mut().zip(&vm.regs[from..from + argc]) {
        *x = if v.is_num() { v.as_num() } else { return None };
    }
    // Glow allows `max_depth` frames, and needs room for each call's
    // registers: Focus gives up before either would run out.
    let frames = vm.opts.max_depth.saturating_sub(vm.frames.len());
    let room = vm.regs.len().saturating_sub(top) / code.regs.max(1);
    let v = code.run(&x[..argc], &mut vm.fuel, frames.min(room))?;
    vm.focus_runs += 1;
    Some(Value::num(v))
}
