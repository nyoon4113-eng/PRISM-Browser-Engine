// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Ray blocks: the second light level. Hot loops become machine code.
//!
//! When a function's Rainbow typing colors have settled (see
//! [`crate::compiler::WARM_UP`]), Ray walks its bytecode once, like V8's
//! Sparkplug, and writes x86-64 machine code for each instruction it
//! knows. Like V8's Maglev it bets on the colors it saw: math runs on
//! plain numbers with no checks of the instruction table in between.
//!
//! Ray code works on Glow's own registers. So moving between the two
//! levels costs nothing: Glow jumps into Ray at the top of a loop, and Ray
//! hands back the place to continue whenever it meets an instruction it
//! does not know, or a value that is not a number. It leaves *before*
//! that instruction changes anything, so Glow simply runs it. Every Ray
//! result is therefore exactly Glow's result.
//!
//! This first version knows moves, constants, `+ - * /`, `++`, `--`,
//! jumps and number comparisons. It is built for x86-64 Linux and
//! Windows; on other systems Glow runs everything. Ray code follows the
//! System V calling convention on both: Rust calls it, and it calls Rust,
//! through `extern "sysv64"` functions, so the same machine code serves
//! Windows too.

use crate::compiler::Func;
use crate::engine::{Engine, layout as L};
use crate::heap::{ARRAY_MARK, Heap, ONE_MARK, STRING_MARK};
use crate::ops::{Op, Operand, TABLE, WINDOW, read};
use crate::value::Value;
use std::cell::Cell;

/// What Ray code returns when a call inside it threw (see
/// `Engine::ray_call`).
pub const THROW: usize = u32::MAX as usize;
/// What Ray code returns when its function returned; the value is in
/// `Engine::ray_value`.
pub const RET: usize = u32::MAX as usize - 1;

/// What Ray code returns when a call that it made, or one that that made,
/// goes on in Glow: `Engine::frames` tells where.
pub const DEEP: usize = u32::MAX as usize - 2;

/// What a call site remembers about the last function it called, so the
/// next call to the same function can be made by Ray code alone (like
/// V8's call inline caches). Empty when `callee` is `EMPTY`.
#[repr(C)]
#[derive(Default)]
pub struct CallSite {
    /// The closure called (its value bits).
    callee: Cell<u64>,
    /// Where its Ray code starts for a direct call.
    entry: Cell<u64>,
    func: Cell<u64>,
    env: Cell<u64>,
    this: Cell<u64>,
    /// How many registers it needs.
    regs: Cell<u32>,
    /// It is an arrow function: `this` is the one kept here, whatever the
    /// call gives.
    arrow: Cell<u32>,
}

/// What a call instruction calls, by register.
pub(crate) struct Called {
    pub dst: usize,
    pub callee: usize,
    /// The register with `this`, if the call gives one.
    pub this: Option<usize>,
    pub argc: usize,
    pub args: usize,
    /// The instruction after it.
    pub next: usize,
    pub new: bool,
}

impl Called {
    /// Reads the call instruction at `pc`.
    #[inline(always)]
    fn at(func: &Func, pc: usize) -> Called {
        let op = OPS[func.code[pc] as usize];
        let method = op == Op::CallMethod;
        // Registers and counts, of a byte each, and a feedback slot of two.
        let n = |i: usize| func.code[pc + 1 + i] as usize;
        let i = usize::from(method);
        Called {
            dst: n(0),
            callee: n(1),
            this: method.then(|| n(2)),
            argc: n(2 + i),
            args: n(3 + i),
            next: pc + 7 + i,
            new: op == Op::New,
        }
    }
}

/// Whether Ray can start this function for another in Ray, which does not
/// make it a list of what it is given.
pub(crate) fn starts(func: &Func, new: bool) -> bool {
    func.args.is_none()
        && func.kind == crate::ast::FnKind::Plain
        && if new { !func.method } else { !func.class }
}

/// No value has these bits, so an empty call site never matches.
const EMPTY: u64 = u64::MAX;

/// Machine code for one function, and where Glow may enter it.
pub struct Ray {
    code: exec::Code,
    /// Bytecode offsets where Glow may go on in Ray, in order, and where in
    /// the machine code each is.
    entries: Vec<(u32, u32)>,
    /// One per call, in order (empty when calls are not made directly).
    sites: Box<[CallSite]>,
    /// Where a direct call into this function starts, by how many arguments
    /// it is given. None if it cannot.
    direct: Vec<usize>,
    /// Where one starts whose frame is made already.
    begin: usize,
}

impl std::fmt::Debug for Ray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ray(entries {:?})", self.entries)
    }
}

impl Ray {
    /// Forgets every call site's callee. The collector calls this: a freed
    /// closure's slot could be reused by another one.
    pub fn clear_sites(&self) {
        for s in &self.sites {
            s.callee.set(EMPTY);
        }
    }

    /// Remembers at call site `k`, which gives `argc` arguments, that the
    /// closure `callee` runs `func`, whose Ray code is `code`.
    #[allow(clippy::too_many_arguments)]
    pub fn remember(
        &self,
        k: usize,
        callee: Value,
        func: &Func,
        env: Value,
        this: Value,
        code: &Ray,
        argc: usize,
    ) {
        let Some(entry) = code.direct.get(argc.min(func.params as usize)) else { return };
        let Some(site) = self.sites.get(k).filter(|_| argc <= func.regs as usize) else { return };
        site.entry.set(code.code.ptr() as u64 + *entry as u64);
        site.func.set(func as *const Func as u64);
        site.env.set(env.0);
        site.this.set(this.0);
        site.regs.set(func.regs as u32);
        site.arrow.set(func.arrow.into());
        site.callee.set(callee.0);
    }

    /// Where the machine code starts for a call from Ray code whose frame is
    /// made.
    pub fn begins(&self) -> u64 {
        self.code.ptr() as u64 + self.begin as u64
    }

    /// Where in the machine code Glow can enter Ray for bytecode offset
    /// `pc`, if it can.
    #[inline]
    pub fn enters_at(&self, pc: usize) -> Option<u32> {
        let k = self.entries.binary_search_by_key(&(pc as u32), |e| e.0).ok()?;
        Some(self.entries[k].1)
    }

    /// Runs from the place `at`, which `enters_at` gave, until Ray meets
    /// something it does not handle, and returns where Glow continues.
    ///
    /// # Safety
    /// `regs` must point at the frame's first register, with at least
    /// `func.regs` registers after it that nothing else uses during the
    /// call: Ray reads and writes the registers the bytecode names, and
    /// `check` proved those are below `func.regs`. `fuel` and `vm` must
    /// be valid, and nothing else may use the engine during the call:
    /// property access calls back into it through `vm`.
    pub unsafe fn run(&self, regs: *mut Value, fuel: *mut u64, at: u32, vm: *mut Engine) -> usize {
        // SAFETY: the code was written by `compile` for exactly this
        // signature (System V: regs in rdi, fuel in rsi, the place in rdx,
        // vm in rcx, the result in eax), and the caller vouches for the rest.
        unsafe {
            let f: extern "sysv64" fn(*mut Value, *mut u64, *const u8, *mut Engine) -> u32 =
                std::mem::transmute(self.code.ptr());
            f(regs, fuel, self.code.ptr().add(at as usize), vm) as usize
        }
    }
}

/// Functions with more bytecode than this stay in Glow.
const LONGEST: usize = 1 << 16;

/// Builds Ray code for `func`, or `None` when the system is not supported.
/// Instructions Ray does not know are Glow's to run, one at a time
/// (`step`), and those that start or end a call it leaves to Glow, which
/// comes back after them. With `direct`, Ray code makes calls to Ray
/// functions itself (off while a Light Trail records calls).
pub fn compile(func: &Func, direct: bool, global: Value, heap: &mut Heap) -> Option<Ray> {
    let here =
        cfg!(all(feature = "jit", target_arch = "x86_64", any(target_os = "linux", windows)));
    if !here || func.code.len() > LONGEST || func.asleep.is_some() {
        return None;
    }
    let insts = decode(func);
    // Glow enters at the start, at the tops of loops (a loop is a jump back
    // to its top), and after what it did itself.
    let mut entries: Vec<usize> = insts
        .iter()
        .filter_map(|i| i.target.filter(|&t| t < i.pc))
        .chain(insts.windows(2).filter(|w| leaves(w[0].op)).map(|w| w[1].pc))
        .chain([0])
        .collect();
    entries.sort_unstable();
    entries.dedup();
    let calls = insts.iter().filter(|i| is_call(i.op)).count();
    let sites: Box<[CallSite]> = (0..if direct { calls } else { 0 })
        .map(|_| CallSite { callee: Cell::new(EMPTY), ..CallSite::default() })
        .collect();
    let params = func.params as i64;
    let consts = func.consts.iter().enumerate();
    let consts = consts.filter(|(_, c)| c.is_num()).map(|(j, c)| (params + j as i64, c.0));
    let consts = consts.collect();
    let texts = insts.iter().filter(|i| i.op == Op::LoadStr).map(|i| i.args[1]);
    let texts = texts.map(|k| (k, heap.atom_value(func.atoms[k as usize]))).collect();
    let mut a = Asm {
        direct,
        global: global.as_obj().expect("global"),
        makes: insts.iter().any(|i| !knows(i) || i.op == Op::Call),
        turns: heap.turns,
        sites: sites.as_ptr(),
        consts,
        texts,
        ..Asm::default()
    };
    // Where jumps land, what is known about registers starts over.
    let landings: Vec<usize> =
        insts.iter().filter_map(|i| i.target).chain(entries.iter().copied()).collect();
    // rbx keeps the engine for property access; it is saved here and put
    // back at every exit.
    a.bytes(&[0x53, 0x48, 0x89, 0xCB]); // push rbx; mov rbx, rcx
    // r8 holds the first non-number value: a value is a number when it
    // is below r8 (see `Value::is_num`).
    a.bytes(&[0x49, 0xB8]);
    a.u64(Value::UNDEFINED.0);
    a.bytes(&[0xFF, 0xE2]); // jmp rdx
    let begin = a.out.len();
    a.bytes(&[0x53]); // push rbx
    a.jmp(Target::Pc(0));
    // A direct call from other Ray code: rbx, r8 and rsi are already set
    // (rdi is the new frame's registers). rbx is saved to match the exits.
    // It writes its own constants and undefined variables (r8 is
    // undefined), and the arguments it was not given, so callers only copy
    // those they give.
    let mut direct = Vec::new();
    if starts(func, false) {
        for given in 0..=params {
            direct.push(a.out.len());
            a.bytes(&[0x53]); // push rbx
            for r in given..params {
                a.store(7, 8 * r, 8);
            }
            if given < params {
                a.fixups.push((a.out.len() + 1, Target::At(0)));
                a.bytes(&[0xE9, 0, 0, 0, 0]);
            }
        }
        let shared = a.out.len();
        a.fixups.iter_mut().skip(1).for_each(|f| f.1 = Target::At(shared));
        for (j, c) in func.consts.iter().enumerate() {
            a.imm64(0, c.0);
            a.store(7, 8 * (params + j as i64), 0);
        }
        for r in params + func.consts.len() as i64..func.vars_end as i64 {
            a.store(7, 8 * r, 8);
        }
        a.jmp(Target::Pc(0));
    }
    a.reuse = reused_objects(func, &insts, &landings);
    a.elem_objs = insts
        .windows(2)
        .filter(|w| w[0].op == Op::GetElem && !landings.contains(&w[1].pc))
        .filter(|w| prop_object(func, &w[1]) == Some(w[0].args[0]))
        .map(|w| w[0].pc)
        .collect();
    a.rereads = rereads(&insts, &landings);
    let mut regions = regions(func, &insts, &a.consts, &landings);
    regions.reverse();
    // Where only forward jumps land (not a loop top or an entry), the
    // registers known to hold numbers are those every way in knew.
    let mut known: Vec<(usize, Vec<i64>)> = Vec::new();
    let back: Vec<usize> = insts.iter().filter_map(|i| i.target.filter(|&t| t <= i.pc)).collect();
    let mut falls = false;
    for i in &insts {
        if let Some(region) = regions.pop_if(|r| r.start == i.pc) {
            a.enter_region(region);
        }
        if landings.contains(&i.pc) {
            let forward = !back.contains(&i.pc) && entries.binary_search(&i.pc).is_err();
            match known.iter().find(|k| k.0 == i.pc) {
                Some((_, nums)) if forward && a.region.is_none() => {
                    let before = if falls { std::mem::take(&mut a.nums) } else { nums.clone() };
                    a.nums = nums.iter().copied().filter(|r| before.contains(r)).collect();
                }
                _ => a.nums.clear(),
            }
            a.shapes.clear();
            a.slots = None;
            a.forget_regs();
        }
        if a.region.is_some() {
            a.inner.insert(i.pc, a.out.len());
        } else {
            a.label(i.pc);
        }
        a.inst(func, i);
        if a.region.as_ref().is_some_and(|r| r.end == i.pc) {
            a.leave_region();
        }
        a.written(i);
        if let Some(t) = i.target.filter(|&t| t > i.pc) {
            let nums = if a.region.is_some() { Vec::new() } else { a.nums.clone() };
            match known.iter_mut().find(|k| k.0 == t) {
                Some(k) => k.1.retain(|r| nums.contains(r)),
                None => known.push((t, nums)),
            }
        }
        falls = !matches!(i.op, Op::Jmp | Op::Ret | Op::Throw | Op::ThrowError);
        if a.rejoined || is_call(i.op) {
            a.shapes.clear();
            a.rejoined = false;
        }
    }
    let entries = entries.iter().map(|&e| (e as u32, a.labels[&e] as u32)).collect();
    exec::Code::new(&a.finish(func)).map(|code| Ray { code, entries, sites, direct, begin })
}

/// The object register of a property instruction Ray reads in machine
/// code (not `.length`).
fn prop_object(func: &Func, i: &Inst) -> Option<i64> {
    match i.op {
        Op::GetProp if func.atoms[i.args[2] as usize] != crate::heap::A_LENGTH => Some(i.args[1]),
        Op::SetProp => Some(i.args[0]),
        _ => None,
    }
}

/// The register an instruction overwrites, if any.
fn writes(i: &Inst) -> Option<i64> {
    use Op::*;
    match i.op {
        Jmp | JmpLt | JmpNotLt | JmpLe | JmpNotLe | JmpGt | JmpNotGt | JmpGe | JmpNotGe
        | SetProp | Ret => None,
        _ => i.args.first().copied(),
    }
}

/// The pcs of property instructions whose object register is used again
/// by a later property instruction before a landing, a call, a jump away
/// or a write to that register.
fn reused_objects(func: &Func, insts: &[Inst], landings: &[usize]) -> Vec<usize> {
    let mut out = Vec::new();
    for (k, i) in insts.iter().enumerate() {
        let Some(obj) = prop_object(func, i) else { continue };
        for j in &insts[k + 1..] {
            if landings.contains(&j.pc) || matches!(j.op, Op::Call | Op::Jmp | Op::Ret) {
                break;
            }
            if prop_object(func, j) == Some(obj) {
                out.push(i.pc);
                break;
            }
            if writes(j) == Some(obj) || !knows(j) {
                break;
            }
        }
    }
    out
}

/// Property writes whose value a later read of the same property of the
/// same object in the same straight stretch reads back, with no other
/// property write between.
fn rereads(insts: &[Inst], landings: &[usize]) -> Vec<usize> {
    let mut out = Vec::new();
    for (k, i) in insts.iter().enumerate().filter(|(_, i)| i.op == Op::SetProp) {
        for j in &insts[k + 1..] {
            if landings.contains(&j.pc) || j.op == Op::SetProp || !knows(j) {
                break;
            }
            if j.op == Op::GetProp && j.args[1] == i.args[0] && j.args[2] == i.args[1] {
                out.push(i.pc);
                break;
            }
            if writes(j) == Some(i.args[0]) || matches!(j.op, Op::Call | Op::Jmp | Op::Ret) {
                break;
            }
        }
    }
    out
}

/// One decoded instruction.
pub(crate) struct Inst {
    pub pc: usize,
    pub op: Op,
    /// Operands, in table order, with jumps already turned into targets.
    pub args: Vec<i64>,
    pub target: Option<usize>,
    /// Where the instruction after it starts.
    pub next: usize,
}

pub(crate) fn decode(func: &Func) -> Vec<Inst> {
    let end = func.code.len() - WINDOW;
    let mut out = Vec::new();
    let mut pc = 0;
    while pc < end {
        let (op, operands, next) = read(&func.code, pc);
        let target = operands
            .iter()
            .find(|(k, _)| *k == Operand::Jmp)
            .map(|(_, off)| (pc as i64 + off) as usize);
        let args = operands.iter().filter(|(k, _)| *k != Operand::Jmp).map(|&(_, n)| n).collect();
        out.push(Inst { pc, op: OPS[op], args, target, next });
        pc = next;
    }
    out
}

/// Every opcode, by number.
const OPS: [Op; TABLE.len()] = {
    let mut ops = [Op::Mov; TABLE.len()];
    let mut i = 0;
    while i < TABLE.len() {
        // SAFETY: `Op` is `repr(u8)` with one variant per table row, in
        // order, so every index below TABLE.len() is a valid `Op`.
        ops[i] = unsafe { std::mem::transmute::<u8, Op>(i as u8) };
        i += 1;
    }
    ops
};

/// The calls Ray code makes itself, when it can.
fn is_call(op: Op) -> bool {
    matches!(op, Op::Call | Op::CallMethod | Op::New)
}

/// Whether Ray leaves this instruction to Glow, as it starts or ends a frame
/// (calls only when Ray cannot make them).
fn leaves(op: Op) -> bool {
    use Op::*;
    is_call(op)
        || matches!(op, CallSpread | NewSpread | SuperCall | Begin | Pause | Yield | Await)
        || matches!(op, Delegate | DelegateBy)
}

/// True for the instructions that Ray writes machine code for and that call
/// nothing which could change an object (`Call` aside).
fn knows(i: &Inst) -> bool {
    use Op::*;
    matches!(
        i.op,
        Mov | LoadInt
            | LoadNum
            | LoadUndef
            | LoadNull
            | LoadTrue
            | LoadFalse
            | Add
            | Sub
            | Mul
            | Div
            | Mod
            | BitAnd
            | BitOr
            | BitXor
            | Shl
            | Shr
            | UShr
            | BitNot
            | Inc
            | Dec
            | Jmp
            | JmpLt
            | JmpNotLt
            | JmpLe
            | JmpNotLe
            | JmpGt
            | JmpNotGt
            | JmpGe
            | JmpNotGe
            | IncJmpLt
            | GetProp
            | SetProp
            | GetElem
            | GetGlobal
            | Call
            | Ret
    )
}

/// Whether an instruction saw only numbers so far (or nothing yet).
fn numbers(func: &Func, slot: i64) -> bool {
    use crate::value::color::{DECIMAL, SMALL_INT};
    let [a, b] = func.slots[slot as usize].colors.get();
    (a | b) & !(SMALL_INT | DECIMAL) == 0
}

/// Whether an instruction works on the bits of whole numbers, and so gives
/// one.
fn is_bits(op: Op) -> bool {
    use Op::*;
    matches!(op, BitAnd | BitOr | BitXor | Shl | Shr | UShr | BitNot)
}

/// Where a jump goes: a bytecode instruction, the exit that hands
/// bytecode offset `n` back to Glow, or a machine code offset.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Pc(usize),
    Exit(usize),
    At(usize),
    /// A bytecode instruction inside the loop being compiled with its
    /// values in CPU registers (see `Region`).
    In(usize),
}

/// A loop whose number registers live in xmm3..xmm15 while it runs, like
/// the register allocation of V8's optimizing compilers. Inside, `i`,
/// `sum` and other number registers need no memory traffic and no checks;
/// property reads and writes check their object's shape once per straight
/// stretch and keep its values pointer in r10. Every way in loads the
/// registers (checking those that are read before written); every way out
/// writes them back first, so Glow always finds memory as it left it.
struct Region {
    start: usize,
    end: usize,
    /// The bytecode registers kept in xmm3, xmm4 ..., with the bits of
    /// those that are number constants (loaded once, never written back).
    regs: Vec<(i64, Option<u64>)>,
    /// The one array the loop reads elements or the length of. The loop
    /// never writes its register and cannot change any array, so its
    /// elements (r12) and length (r13, and as a number in xmm `3 +
    /// regs.len()`) are loaded once on the way in.
    array: Option<i64>,
    /// Registers that only ever hold whole numbers (checked on the way
    /// in, and written in the loop only by LoadInt or by adding or taking
    /// away 1), so reading an element with one needs no fraction check.
    whole: Vec<i64>,
    /// For each place a jump can land: the xmm registers read there
    /// before they are written (only those must hold numbers on the way in).
    live: Vec<(usize, Vec<i64>)>,
    /// Jumps leaving the loop: fixup index and where they really go.
    stubs: Vec<(usize, Target)>,
}

/// Most xmm registers one loop uses (xmm3..xmm15).
const REGION_REGS: usize = 13;

/// How one instruction in a register loop uses registers, or `None` if
/// register loops cannot hold it.
#[derive(Default)]
struct Uses {
    /// Read as numbers.
    nums: Vec<i64>,
    /// Always written with a number.
    num_out: Option<i64>,
    /// Read as an object (or as the array, for elements and length).
    obj: Option<i64>,
    /// Read or written as any value.
    val_in: Option<i64>,
    val_out: Option<i64>,
}

fn uses(func: &Func, i: &Inst) -> Option<Uses> {
    use Op::*;
    let a = &i.args;
    let known = |slot: i64| func.slots[slot as usize].ic.get().0 != crate::feedback::NO_SHAPE;
    let length = |name: i64| func.atoms[name as usize] == crate::heap::A_LENGTH;
    let mut u = Uses::default();
    match i.op {
        Mov => (u.val_in, u.val_out) = (Some(a[1]), Some(a[0])),
        LoadInt | LoadNum => u.num_out = Some(a[0]),
        Add | Sub | Mul | Div | Mod | BitAnd | BitOr | BitXor | Shl | Shr | UShr => {
            (u.nums, u.num_out) = (vec![a[1], a[2]], Some(a[0]))
        }
        Inc | Dec | BitNot => (u.nums, u.num_out) = (vec![a[1]], Some(a[0])),
        Jmp => {}
        JmpLt | JmpNotLt | JmpLe | JmpNotLe | JmpGt | JmpNotGt | JmpGe | JmpNotGe => {
            u.nums = vec![a[0], a[1]]
        }
        IncJmpLt => (u.nums, u.num_out) = (vec![a[0], a[1]], Some(a[0])),
        GetProp if length(a[2]) => (u.obj, u.num_out) = (Some(a[1]), Some(a[0])),
        GetProp if known(a[3]) => (u.obj, u.val_out) = (Some(a[1]), Some(a[0])),
        SetProp if known(a[3]) && !length(a[1]) => (u.obj, u.val_in) = (Some(a[0]), Some(a[2])),
        GetElem => (u.obj, u.nums, u.val_out) = (Some(a[1]), vec![a[2]], Some(a[0])),
        _ => return None,
    }
    Some(u)
}

/// True when a property instruction reads the loop's array (its elements
/// or length) rather than an object's named property.
fn reads_array(func: &Func, i: &Inst) -> bool {
    i.op == Op::GetElem
        || i.op == Op::GetProp && func.atoms[i.args[2] as usize] == crate::heap::A_LENGTH
}

/// The outermost loops a register loop can hold, with at most
/// `REGION_REGS` xmm registers.
fn regions(func: &Func, insts: &[Inst], consts: &[(i64, u64)], landings: &[usize]) -> Vec<Region> {
    let mut out: Vec<Region> = Vec::new();
    let mut loops: Vec<(usize, usize)> =
        insts.iter().filter_map(|i| i.target.filter(|&t| t < i.pc).map(|t| (t, i.pc))).collect();
    loops.sort_by_key(|&(top, end)| (top, std::cmp::Reverse(end)));
    let nconsts = func.params as i64..func.params as i64 + func.consts.len() as i64;
    'next: for (start, end) in loops {
        if out.iter().any(|r| r.start <= start && end <= r.end) {
            continue;
        }
        let body: Vec<&Inst> = insts.iter().filter(|i| (start..=end).contains(&i.pc)).collect();
        let Some(all) = body.iter().map(|i| uses(func, i)).collect::<Option<Vec<Uses>>>() else {
            continue;
        };
        // Registers read as objects stay in memory; any other register used
        // as a number lives in an xmm register.
        let objs: Vec<i64> = all.iter().filter_map(|u| u.obj).collect();
        let mut regs: Vec<(i64, Option<u64>)> = Vec::new();
        for r in all.iter().flat_map(|u| u.nums.iter().copied().chain(u.num_out)) {
            if !objs.contains(&r) && !regs.iter().any(|x| x.0 == r) {
                let bits = consts.iter().find(|c| c.0 == r).map(|c| c.1);
                // A constant that is not a number cannot live in a number register.
                if bits.is_none() && nconsts.contains(&r) {
                    continue 'next;
                }
                regs.push((r, bits));
            }
        }
        // At most one array, never written in the loop, that Rainbow typing
        // has only ever seen as an array.
        let mut array = None;
        for (i, u) in body.iter().zip(&all).filter(|(i, _)| reads_array(func, i)) {
            let arr = u.obj.expect("an array");
            let seen = func.slots[i.args[3] as usize].colors.get()[0];
            let written = all.iter().any(|u| u.num_out == Some(arr) || u.val_out == Some(arr));
            if seen != crate::value::color::ARRAY || written || array.is_some_and(|a| a != arr) {
                continue 'next;
            }
            array = Some(arr);
        }
        // `i++ < n` keeps i in an xmm register.
        let counted =
            body.iter().all(|i| i.op != Op::IncJmpLt || regs.iter().any(|x| x.0 == i.args[0]));
        if !counted || regs.len() + array.is_some() as usize > REGION_REGS {
            continue;
        }
        let whole = (regs.iter().filter(|x| x.1.is_none()).map(|x| x.0))
            .filter(|&r| {
                body.iter().zip(&all).all(|(i, u)| {
                    u.val_out != Some(r)
                        && (u.num_out != Some(r)
                            || matches!(i.op, Op::LoadInt | Op::IncJmpLt)
                            || is_bits(i.op)
                            || matches!(i.op, Op::Inc | Op::Dec) && i.args[1] == r)
                })
            })
            .collect();
        let live = live_in(&body, &all, &regs, landings);
        out.push(Region { start, end, regs, array, whole, live, stubs: Vec::new() });
    }
    out
}

/// For each landing in the loop, the xmm registers that may be read
/// before they are written from there (a backward pass to a fixed point).
/// Leaving the loop reads nothing: whatever was never written goes back
/// to memory exactly as it came.
fn live_in(
    body: &[&Inst],
    all: &[Uses],
    regs: &[(i64, Option<u64>)],
    landings: &[usize],
) -> Vec<(usize, Vec<i64>)> {
    let xmm = |r: &i64| regs.iter().any(|x| x.0 == *r && x.1.is_none());
    let index = |pc: usize| body.iter().position(|i| i.pc == pc);
    let mut live: Vec<Vec<i64>> = vec![Vec::new(); body.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for k in (0..body.len()).rev() {
            let (i, u) = (body[k], &all[k]);
            let mut after: Vec<i64> = Vec::new();
            let next = (i.op != Op::Jmp).then_some(k + 1).filter(|&n| n < body.len());
            for s in next.into_iter().chain(i.target.and_then(index)) {
                after.extend(&live[s]);
            }
            after.retain(|r| u.num_out != Some(*r) && u.val_out != Some(*r));
            after.extend(u.nums.iter().chain(&u.val_in).filter(|r| xmm(r)));
            after.sort_unstable();
            after.dedup();
            if after != live[k] {
                live[k] = after;
                changed = true;
            }
        }
    }
    body.iter()
        .zip(live)
        .filter(|(i, _)| landings.contains(&i.pc))
        .map(|(i, l)| (i.pc, l))
        .collect()
}

/// A tiny x86-64 assembler: exactly the instructions Ray writes.
/// Registers: rdi = the frame's registers, rsi = &fuel, r8 = the
/// first non-number, rax/rcx = values, xmm0/xmm1 = numbers.
#[derive(Default)]
struct Asm {
    out: Vec<u8>,
    /// Make calls to Ray functions directly, through `sites`.
    direct: bool,
    /// The global object's index in the heap.
    global: u32,
    /// The function may make objects or strings.
    makes: bool,
    /// `Heap::turns` as it is now.
    turns: u32,
    /// The strings of `LoadStr`, by their place in the pool.
    texts: Vec<(i64, Value)>,
    /// Places that leave an instruction to `step`: the jumps to each, the
    /// instruction and the one after it, and where to come back.
    steps: Vec<(Vec<usize>, usize, usize, usize)>,
    sites: *const CallSite,
    calls: usize,
    /// Machine code offset of each bytecode instruction.
    labels: std::collections::HashMap<usize, usize>,
    /// rel32 fields to fill in, and where they jump.
    fixups: Vec<(usize, Target)>,
    /// Constant registers holding numbers, and their bits: these are
    /// written into the code instead of read and checked.
    consts: Vec<(i64, u64)>,
    /// Registers already checked to hold numbers since the last place a
    /// jump can land (like Maglev's known types). Only this function's own
    /// instructions write its registers, so a check holds until one does.
    nums: Vec<i64>,
    /// Registers whose object's shape was checked since the last landing,
    /// with no call or helper since (only those can change a shape).
    shapes: Vec<(i64, u32)>,
    /// A helper was called in the instruction just written, so known
    /// shapes are forgotten. Today no helper moves a property that is
    /// already found (even a dictionary keeps every value in its place),
    /// but getters, setters and proxies will run JavaScript there.
    rejoined: bool,
    /// Property instructions whose object a later one in the same straight
    /// stretch uses again: their misses go back to Glow, so the shape is
    /// certain after them.
    reuse: Vec<usize>,
    /// The register loop being compiled, if any.
    region: Option<Region>,
    /// Machine code offsets of instructions inside register loops.
    inner: std::collections::HashMap<usize, usize>,
    /// In a register loop: r10 holds the values of the object in this
    /// register, whose shape was checked since the last landing.
    slots: Option<(i64, u32)>,
    /// The instruction just written stored a number in memory.
    wrote_num: bool,
    /// In a register loop: this register holds the array's length, which
    /// is also in the length's xmm register, so comparisons use that.
    mirror: Option<i64>,
    /// In a register loop, right after an instruction stored this register:
    /// rax still holds its value.
    rax_is: Option<i64>,
    rax_next: Option<i64>,
    /// Element reads whose very next instruction uses the element as an
    /// object: that one's object check also catches a hole.
    elem_objs: Vec<usize>,
    /// Set right after such an element read: where Glow starts again if
    /// the element is no object (it reads the element again itself).
    redo: Option<usize>,
    redo_next: Option<usize>,
    /// Property writes that a later read reads back (see [`rereads`]).
    rereads: Vec<usize>,
    /// In a register loop: the last value written to this object's slot
    /// (register, slot offset), kept in this spare xmm register.
    kept: Option<(i64, u32, u8)>,
    /// In a register loop: registers that cannot hold a NaN in the
    /// processor's form since the last landing. They were read from memory
    /// (always one form), or made from such a number by adding or taking
    /// away a finite constant, which turns no number into a new NaN and
    /// passes a NaN through unchanged. Writing one needs no NaN fix.
    plain: Vec<i64>,
}

impl Asm {
    fn bytes(&mut self, b: &[u8]) {
        self.out.extend_from_slice(b);
    }
    fn u32(&mut self, n: u32) {
        self.bytes(&n.to_le_bytes());
    }
    fn u64(&mut self, n: u64) {
        self.bytes(&n.to_le_bytes());
    }
    fn label(&mut self, pc: usize) {
        self.labels.insert(pc, self.out.len());
    }
    /// A jump with a 32-bit distance, filled in by `finish`.
    fn rel32(&mut self, t: Target) {
        let t = match (&mut self.region, t) {
            (Some(g), Target::Pc(p)) if (g.start..=g.end).contains(&p) => Target::In(p),
            // Leaving the register loop: through a stub that writes the
            // registers back first (placed by `leave_region`).
            (Some(g), Target::Pc(_) | Target::Exit(_)) => {
                g.stubs.push((self.fixups.len(), t));
                Target::At(0)
            }
            _ => t,
        };
        self.fixups.push((self.out.len(), t));
        self.u32(0);
    }
    /// The xmm register holding bytecode register `r` in the current
    /// register loop.
    fn xmm(&self, r: i64) -> Option<u8> {
        let g = self.region.as_ref()?;
        g.regs.iter().position(|x| x.0 == r).map(|k| 3 + k as u8)
    }
    /// The xmm register with the number in register `r`: its own in a
    /// register loop, or xmm`tmp` loaded (and checked) from memory.
    fn num_in(&mut self, r: i64, tmp: u8, pc: usize) -> u8 {
        if self.mirror == Some(r) {
            return 3 + self.region.as_ref().map_or(0, |g| g.regs.len() as u8);
        }
        self.xmm(r).unwrap_or_else(|| {
            self.load_num(tmp, r, pc);
            tmp
        })
    }
    /// Register `r` = the number in xmm`x`.
    fn num_out(&mut self, r: i64, x: u8) {
        match self.xmm(r) {
            Some(d) if d != x => self.movapd(d, x),
            Some(_) => {}
            None => {
                self.movq_rax(x);
                self.canonical_nan(x, false);
                self.store(7, 8 * r, 0);
            }
        }
    }
    /// rax = the bits of xmm`x`.
    fn movq_rax(&mut self, x: u8) {
        self.bytes(&[0x66, 0x48 | (x >> 3) << 2, 0x0F, 0x7E, 0xC0 | (x & 7) << 3]);
    }
    /// After `movq_rax(x)`: a NaN in rax takes `Value::num`'s one form, so
    /// it never looks like a tagged value. With `raw`, tagged bits that came
    /// in unchanged (see `Region::live`) are kept as they are.
    fn canonical_nan(&mut self, x: u8, raw: bool) {
        self.ucomisd(x, x);
        self.bytes(&[0x7B, if raw { 15 } else { 10 }]); // jnp: not NaN
        if raw {
            self.bytes(&[0x4C, 0x39, 0xC0, 0x73, 10]); // cmp rax, r8; jae: tagged
        }
        self.imm64(0, Value::num(f64::NAN).0);
    }
    /// One instruction inside a register loop.
    fn region_inst(&mut self, func: &Func, i: &Inst) {
        use Op::*;
        let (a, pc) = (&i.args, i.pc);
        let plain = |r: i64| self.plain.contains(&r) || self.consts.iter().any(|c| c.0 == r);
        let finite =
            |r: i64| self.consts.iter().any(|c| c.0 == r && f64::from_bits(c.1).is_finite());
        let (out, mut made_plain) = match i.op {
            LoadInt | LoadNum | GetElem => (Some(a[0]), true),
            GetProp => (Some(a[0]), true),
            Mov => (Some(a[0]), plain(a[1])),
            Inc | Dec => (Some(a[0]), plain(a[1])),
            IncJmpLt => (Some(a[0]), plain(a[0])),
            Add | Sub => (Some(a[0]), finite(a[1]) && plain(a[2]) || finite(a[2]) && plain(a[1])),
            Mul | Div | Mod => (Some(a[0]), false),
            op if is_bits(op) => (Some(a[0]), true),
            _ => (None, false),
        };
        let arith = |op: Op| match op {
            Add | Inc => 0x58,
            Sub | Dec => 0x5C,
            Mul => 0x59,
            _ => 0x5E,
        };
        match i.op {
            Mov => match (self.xmm(a[0]), self.xmm(a[1])) {
                (None, None) => {
                    self.load(0, 7, 8 * a[1]);
                    self.store(7, 8 * a[0], 0);
                }
                _ => {
                    let s = self.num_in(a[1], 0, pc);
                    self.num_out(a[0], s);
                }
            },
            LoadInt | LoadNum => {
                let n = if i.op == LoadInt { a[1] as f64 } else { func.nums[a[1] as usize] };
                match self.xmm(a[0]) {
                    Some(d) => {
                        self.imm64(0, Value::num(n).0);
                        self.rax_to_xmm(d);
                    }
                    None => self.store_const(a[0], Value::num(n)),
                }
            }
            Add | Sub | Mul | Div | Inc | Dec => {
                let op = arith(i.op);
                let l = self.num_in(a[1], 0, pc);
                let r = if matches!(i.op, Inc | Dec) { 2 } else { self.num_in(a[2], 1, pc) };
                let d = self.xmm(a[0]).unwrap_or(0);
                if d == l {
                    self.sse(op, d, r);
                } else if d == r && matches!(i.op, Add | Mul) {
                    self.sse(op, d, l); // the order does not change + or *
                } else if d == r {
                    self.movapd(0, l);
                    self.sse(op, 0, r);
                    self.movapd(d, 0);
                } else {
                    self.movapd(d, l);
                    self.sse(op, d, r);
                }
                self.num_out(a[0], d);
            }
            Mod | BitAnd | BitOr | BitXor | Shl | Shr | UShr | BitNot => {
                let l = self.num_in(a[1], 0, pc);
                let r = match i.op {
                    BitNot => 0,
                    _ => self.num_in(a[2], 1, pc),
                };
                self.bits(i, l, r);
                self.num_out(a[0], 0);
            }
            Jmp => self.jump_from(pc, i.target.expect("target")),
            JmpLt | JmpNotLt | JmpLe | JmpNotLe | JmpGt | JmpNotGt | JmpGe | JmpNotGe => {
                // As in `inst`: a < b is b > a, and "above" fails on NaN.
                let (first, ok) = match i.op {
                    JmpLt | JmpNotLt => (a[1], 0x87),
                    JmpLe | JmpNotLe => (a[1], 0x83),
                    JmpGt | JmpNotGt => (a[0], 0x87),
                    _ => (a[0], 0x83),
                };
                let second = if first == a[0] { a[1] } else { a[0] };
                let (f, s) = (self.num_in(first, 0, pc), self.num_in(second, 1, pc));
                self.ucomisd(f, s);
                let want = matches!(i.op, JmpLt | JmpLe | JmpGt | JmpGe);
                self.branch(if want { ok } else { ok ^ 1 }, pc, i.target.expect("target"));
            }
            IncJmpLt => {
                let va = self.xmm(a[0]).expect("a number register");
                let vb = self.num_in(a[1], 1, pc);
                // The old a stays in xmm0: running out of fuel puts it back
                // and leaves to Glow, which redoes the whole instruction.
                self.movapd(0, va);
                self.sse(0x58, va, 2);
                self.ucomisd(vb, va);
                let done = self.forward(Some(0x86)); // jbe: done
                self.region_turn(pc, i.target.expect("target"), Some(va));
                self.here(done);
            }
            GetProp if func.atoms[a[2] as usize] == crate::heap::A_LENGTH => {
                let len = 3 + self.region.as_ref().map_or(0, |g| g.regs.len() as u8);
                if self.xmm(a[0]).is_some() {
                    self.num_out(a[0], len);
                } else {
                    // A length is a whole number, never NaN: stored as it is.
                    self.movq_rax(len);
                    self.store(7, 8 * a[0], 0);
                }
                self.wrote_num = true;
            }
            GetElem => {
                let k = self.num_in(a[2], 0, pc);
                self.bytes(&[0xF2, 0x48 | (k >> 3), 0x0F, 0x2C, 0xC0 | (k & 7)]); // cvttsd2si rax, xmmk
                if !self.region.as_ref().is_some_and(|g| g.whole.contains(&a[2])) {
                    self.bytes(&[0xF2, 0x48, 0x0F, 0x2A, 0xC8]); // cvtsi2sd xmm1, rax
                    self.ucomisd(1, k); // a whole number?
                    self.jcc(0x85, Target::Exit(pc));
                    self.jcc(0x8A, Target::Exit(pc)); // jp: NaN
                }
                self.bytes(&[0x4C, 0x39, 0xE8]); // cmp rax, r13: below the length (and not negative)?
                self.jcc(0x83, Target::Exit(pc));
                self.bytes(&[0x49, 0x8B, 0x04, 0xC4]); // mov rax, [r12 + rax*8]
                if self.elem_objs.contains(&pc) && self.xmm(a[0]).is_none() {
                    // A hole is no object, so the next instruction's check
                    // sends it back here, where Glow reads the prototype.
                    self.redo_next = Some(pc);
                } else {
                    self.imm64(2, Value::HOLE.0);
                    self.bytes(&[0x48, 0x39, 0xD0]); // cmp rax, rdx: a hole reads the prototype
                    self.jcc(0x84, Target::Exit(pc));
                }
                self.value_out(a[0], pc);
            }
            GetProp | SetProp => {
                let (obj, slot) = if i.op == GetProp { (a[1], a[3]) } else { (a[0], a[3]) };
                let (shape, off) = func.slots[slot as usize].ic.get();
                if self.slots != Some((obj, shape)) {
                    // The object's shape, checked once per straight stretch;
                    // its values pointer then stays in r10.
                    if self.rax_is != Some(obj) {
                        self.load(0, 7, 8 * obj); // rax = the value
                    }
                    self.obj_tag();
                    self.jcc(0x85, Target::Exit(self.redo.unwrap_or(pc)));
                    self.fast_index();
                    self.bytes(&[0x81]);
                    self.mem(7, 1, L::FAST_SHAPE as i64);
                    self.u32(shape); // cmp dword [rcx + shape], the shape
                    self.jcc(0x85, Target::Exit(pc));
                    self.load(10, 1, L::FAST_SLOTS as i64);
                    self.slots = Some((obj, shape));
                }
                let kept = if i.op == SetProp { self.kept.take() } else { self.kept };
                if i.op == GetProp {
                    match (kept, self.xmm(a[0])) {
                        // The value just written is still in a spare register.
                        (Some((o, k, x)), Some(d)) if o == obj && k == off => {
                            self.movapd(d, x);
                            made_plain = false;
                        }
                        // A number field goes straight into its register,
                        // checked in memory (no trip through rax).
                        (_, Some(d)) => {
                            self.cmp_mem(8, 10, 8 * off as i64); // cmp r8, the field
                            self.jcc(0x86, Target::Exit(pc)); // jbe: not a number
                            self.movsd_mem(false, d, 10, 8 * off as i64);
                        }
                        _ => {
                            self.load(0, 10, 8 * off as i64);
                            self.value_out(a[0], pc);
                        }
                    }
                } else if let Some(x) = self.xmm(a[2]) {
                    if self.plain.contains(&a[2]) {
                        self.movsd_mem(true, x, 10, 8 * off as i64);
                    } else {
                        self.movq_rax(x);
                        self.canonical_nan(x, false);
                        self.store(10, 8 * off as i64, 0);
                    }
                    let g = self.region.as_ref().expect("in a register loop");
                    let spare = 3 + g.regs.len() as u8 + g.array.is_some() as u8;
                    if self.rereads.contains(&pc) && spare <= 15 {
                        self.movapd(spare, x);
                        self.kept = Some((obj, off, spare));
                    }
                } else {
                    self.load(0, 7, 8 * a[2]);
                    self.store(10, 8 * off as i64, 0);
                }
            }
            _ => unreachable!("register loops hold only the instructions `uses` knows"),
        }
        if let Some(r) = out {
            self.plain.retain(|&p| p != r);
            if made_plain {
                self.plain.push(r);
            }
        }
    }
    /// Register `r` = the value in rax: kept as it is in memory, or in an
    /// xmm register once checked to be a number (else Glow redoes `pc`).
    fn value_out(&mut self, r: i64, pc: usize) {
        match self.xmm(r) {
            Some(d) => {
                self.bytes(&[0x4C, 0x39, 0xC0]); // cmp rax, r8
                self.jcc(0x83, Target::Exit(pc)); // jae: not a number
                self.rax_to_xmm(d);
            }
            None => {
                self.store(7, 8 * r, 0);
                self.rax_next = Some(r);
            }
        }
    }
    /// The whole part of xmm`x` in register `to` (rax 0 or rcx 1): all 64
    /// bits of it, so its low 32 are what JavaScript's bit operators take.
    /// Glow does the few numbers that have more, and NaN.
    fn whole(&mut self, to: u8, x: u8, pc: usize) {
        self.bytes(&[0xF2, 0x48 | (x >> 3), 0x0F, 0x2C, 0xC0 | to << 3 | (x & 7)]); // cvttsd2si
        self.bytes(&[0x48, 0x83, 0xF8 | to, 0x01]); // cmp to, 1
        self.jcc(0x80, Target::Exit(pc)); // jo: it was the one for "no such number"
    }
    /// xmm0 = xmm`l` and xmm`r` put together by a bit operator, or what is
    /// left of `l` after dividing by `r`.
    fn bits(&mut self, i: &Inst, l: u8, r: u8) {
        use Op::*;
        let (a, pc) = (&i.args, i.pc);
        if i.op == Mod {
            return self.rest(pc, l, r);
        }
        self.whole(0, l, pc);
        let known = |r: i64| self.consts.iter().find(|c| c.0 == r).map(|c| f64::from_bits(c.1));
        let n = a.get(2).filter(|_| i.op != BitNot).and_then(|&r| known(r));
        match n.map(crate::convert::to_i32) {
            _ if i.op == BitNot => self.bytes(&[0xF7, 0xD0]), // not eax
            // Often there only to make a whole number.
            Some(0) if matches!(i.op, BitOr | BitXor | Shl | Shr) => {}
            Some(n) => match i.op {
                BitAnd | BitOr | BitXor => {
                    let op = match i.op {
                        BitAnd => 0x25,
                        BitOr => 0x0D,
                        _ => 0x35,
                    };
                    self.bytes(&[op]);
                    self.u32(n as u32);
                }
                _ => {
                    let op = match i.op {
                        Shl => 0xE0,
                        Shr => 0xF8,
                        _ => 0xE8,
                    };
                    self.bytes(&[0xC1, op, n as u8 & 31]);
                }
            },
            None => {
                self.whole(1, r, pc);
                self.bytes(match i.op {
                    BitAnd => &[0x21, 0xC8],
                    BitOr => &[0x09, 0xC8],
                    BitXor => &[0x31, 0xC8],
                    Shl => &[0xD3, 0xE0],
                    Shr => &[0xD3, 0xF8],
                    _ => &[0xD3, 0xE8],
                });
            }
        }
        self.bytes(&[0x66, 0x0F, 0xEF, 0xC0]); // pxor xmm0, xmm0
        if i.op == UShr {
            self.bytes(&[0x89, 0xC0]); // mov eax, eax: no sign
            self.bytes(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
        } else {
            self.bytes(&[0xF2, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, eax
        }
    }
    /// xmm0 = xmm`l` % xmm`r`, where both are whole and neither is below 0;
    /// Glow does the others.
    fn rest(&mut self, pc: usize, l: u8, r: u8) {
        for (to, x) in [(0, l), (1, r)] {
            self.whole(to, x, pc);
            self.bytes(&[0xF2, 0x48, 0x0F, 0x2A, 0xD0 | to]); // cvtsi2sd xmm2, to
            self.ucomisd(2, x);
            self.jcc(0x85, Target::Exit(pc)); // jne: there is a fraction
        }
        self.bytes(&[0x48, 0x89, 0xC2, 0x48, 0x09, 0xCA]); // mov rdx, rax; or rdx, rcx
        self.bytes(&[0x48, 0xC1, 0xEA, 0x20]); // shr rdx, 32
        self.jcc(0x85, Target::Exit(pc)); // jnz: below 0, or too large
        self.bytes(&[0x85, 0xC9]); // test ecx, ecx
        self.jcc(0x84, Target::Exit(pc));
        self.bytes(&[0x31, 0xD2, 0xF7, 0xF1]); // xor edx, edx; div ecx
        self.bytes(&[0x09, 0xD0]); // or eax, edx: 0 only for 0 and -0,
        if l != 0 {
            self.movapd(0, l);
        }
        self.bytes(&[0x74, 9]); // jz: of which nothing is taken away
        self.bytes(&[0x66, 0x0F, 0xEF, 0xC0]); // pxor xmm0, xmm0
        self.bytes(&[0xF2, 0x48, 0x0F, 0x2A, 0xC2]); // cvtsi2sd xmm0, rdx
        self.one_into_xmm2();
    }
    /// An SSE2 instruction F2 0F `op` on xmm`d`, xmm`s` (addsd, mulsd ...).
    fn sse(&mut self, op: u8, d: u8, s: u8) {
        self.bytes(&[0xF2]);
        if d > 7 || s > 7 {
            self.bytes(&[0x40 | (d >> 3) << 2 | (s >> 3)]);
        }
        self.bytes(&[0x0F, op, 0xC0 | (d & 7) << 3 | (s & 7)]);
    }
    /// ucomisd xmm`a`, xmm`b`.
    fn ucomisd(&mut self, a: u8, b: u8) {
        self.bytes(&[0x66]);
        if a > 7 || b > 7 {
            self.bytes(&[0x40 | (a >> 3) << 2 | (b >> 3)]);
        }
        self.bytes(&[0x0F, 0x2E, 0xC0 | (a & 7) << 3 | (b & 7)]);
    }
    /// movsd xmm`x`, [base + disp], or with `store` the other way round.
    fn movsd_mem(&mut self, store: bool, x: u8, base: u8, disp: i64) {
        self.bytes(&[0xF2]);
        self.rex(false, x, base);
        self.bytes(&[0x0F, if store { 0x11 } else { 0x10 }]);
        self.mem(x, base, disp);
    }
    /// movapd xmm`d`, xmm`s`.
    fn movapd(&mut self, d: u8, s: u8) {
        self.bytes(&[0x66]);
        if d > 7 || s > 7 {
            self.bytes(&[0x40 | (d >> 3) << 2 | (s >> 3)]);
        }
        self.bytes(&[0x0F, 0x28, 0xC0 | (d & 7) << 3 | (s & 7)]);
    }
    /// movq xmm`x`, rax.
    fn rax_to_xmm(&mut self, x: u8) {
        self.bytes(&[0x66, 0x48 | (x >> 3) << 2, 0x0F, 0x6E, 0xC0 | (x & 7) << 3]);
    }
    /// Writes every register of the register loop, and the fuel, back to
    /// memory, and puts back r12 and r13 if the loop used them.
    /// A NaN made inside the loop keeps the processor's form. That form
    /// already reads as a number (it is below the tags), but values are
    /// stored in `Value::num`'s one form everywhere else, so it is put in
    /// that form here, on the way out, never inside the loop.
    fn flush(&mut self, g: &Region) {
        self.bytes(&[0x4C, 0x89, 0x0E]); // mov [rsi], r9: the fuel
        for (k, &(r, bits)) in g.regs.iter().enumerate() {
            if bits.is_none() {
                self.movq_rax(3 + k as u8);
                self.canonical_nan(3 + k as u8, true);
                self.store(7, 8 * r, 0);
            }
        }
        if g.array.is_some() {
            self.bytes(&[0x41, 0x5D, 0x41, 0x5C]); // pop r13; pop r12
        }
    }
    /// Starts a register loop. Each place a jump or an entry can land in
    /// it gets a way in that loads every register, checking those read
    /// before they are written (leaving to Glow there if one holds no
    /// number), loads the array, and then jumps inside.
    fn enter_region(&mut self, g: Region) {
        self.jmp(Target::Pc(g.start)); // falling in goes through the way in too
        for (pc, live) in &g.live {
            self.label(*pc);
            for (k, &(r, bits)) in g.regs.iter().enumerate() {
                match bits {
                    Some(bits) => self.imm64(0, bits),
                    None => self.load(0, 7, 8 * r),
                }
                if bits.is_none() && live.contains(&r) {
                    self.bytes(&[0x4C, 0x39, 0xC0]); // cmp rax, r8
                    self.jcc(0x83, Target::Exit(*pc)); // jae: not a number
                }
                if live.contains(&r) && g.whole.contains(&r) {
                    self.rax_to_xmm(1);
                    self.bytes(&[0xF2, 0x48, 0x0F, 0x2C, 0xC9]); // cvttsd2si rcx, xmm1
                    self.bytes(&[0xF2, 0x48, 0x0F, 0x2A, 0xC1]); // cvtsi2sd xmm0, rcx
                    self.ucomisd(0, 1);
                    self.jcc(0x85, Target::Exit(*pc)); // jne: not whole
                    self.jcc(0x8A, Target::Exit(*pc)); // jp: NaN
                }
                self.rax_to_xmm(3 + k as u8);
            }
            if let Some(arr) = g.array {
                let mut miss = Vec::new();
                self.fast_entry(arr, &mut miss);
                self.load(2, 1, L::FAST_ELEMS as i64);
                self.bytes(&[0x48, 0x85, 0xD2]); // test rdx, rdx: not an array
                miss.push(self.forward(Some(0x84)));
                let ok = self.forward(None);
                for m in miss {
                    self.here(m);
                }
                self.exit(*pc);
                self.here(ok);
                self.bytes(&[0x41, 0x54, 0x41, 0x55]); // push r12; push r13
                self.bytes(&[0x49, 0x89, 0xD4]); // mov r12, rdx: the elements
                self.load32(13, 1, L::FAST_LEN as i64); // r13 = the length
                let x = 3 + g.regs.len() as u8;
                self.bytes(&[0xF2, 0x49 | (x >> 3) << 2, 0x0F, 0x2A, 0xC5 | (x & 7) << 3]); // cvtsi2sd xmmx, r13
            }
            self.bytes(&[0x4C, 0x8B, 0x0E]); // mov r9, [rsi]: the fuel
            self.one_into_xmm2(); // xmm2 = 1.0 for the whole loop
            self.jmp(Target::In(*pc));
        }
        self.region = Some(g);
        self.forget_regs();
    }
    /// Forgets what the register loop knew about rax and the length, where
    /// other code runs or jumps land.
    fn forget_regs(&mut self) {
        (self.mirror, self.rax_is, self.rax_next) = (None, None, None);
        (self.redo, self.redo_next, self.kept) = (None, None, None);
        self.plain.clear();
    }
    /// Ends the register loop: falling out writes the registers back, and
    /// so does each stub that a jump out of the loop goes through.
    fn leave_region(&mut self) {
        let g = self.region.take().expect("in a register loop");
        self.forget_regs();
        self.flush(&g);
        let done = self.forward(None);
        for &(k, t) in &g.stubs {
            self.fixups[k].1 = Target::At(self.out.len());
            self.flush(&g);
            self.jmp(t);
        }
        self.here(done);
        self.nums.clear();
        self.shapes.clear();
        self.slots = None;
    }
    fn jmp(&mut self, t: Target) {
        self.bytes(&[0xE9]);
        self.rel32(t);
    }
    /// A conditional jump; `cc` is the second opcode byte (0x84 = je ...).
    fn jcc(&mut self, cc: u8, t: Target) {
        self.bytes(&[0x0F, cc]);
        self.rel32(t);
    }
    /// The operand part of `[rdi + 8 * r]` for register field `reg`.
    fn slot(&mut self, reg: u8, r: i64) {
        self.bytes(&[0x87 | reg << 3]);
        self.u32(8 * r as u32);
    }
    /// rax (`x` = 0) or rcx (`x` = 1) = register `r`, leaving to Glow at
    /// `pc` unless it holds a number.
    fn load_num(&mut self, x: u8, r: i64, pc: usize) {
        if let Some(&(_, bits)) = self.consts.iter().find(|c| c.0 == r) {
            self.imm64(x, bits); // mov rax/rcx, the constant
            self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xC0 | x << 3 | x]); // movq xmm0/xmm1, rax/rcx
            return;
        }
        if self.nums.contains(&r) {
            self.bytes(&[0xF2, 0x0F, 0x10]);
            self.slot(x, r); // movsd xmm0/xmm1, [rdi + 8r]
            return;
        }
        self.nums.push(r);
        self.bytes(&[0x48, 0x8B]);
        self.slot(x, r); // mov rax/rcx, [rdi + 8r]
        self.bytes(&[0x4C, 0x39, 0xC0 | x]); // cmp rax/rcx, r8
        self.jcc(0x83, Target::Exit(pc)); // jae: not a number
        self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xC0 | x << 3 | x]); // movq xmm0/xmm1, rax/rcx
    }
    /// After instruction `i`: forget what it overwrote, and remember a
    /// number it wrote.
    fn written(&mut self, i: &Inst) {
        use Op::*;
        let a = &i.args;
        self.rax_is = self.rax_next.take();
        self.redo = self.redo_next.take();
        let number = match i.op {
            Add | Sub | Mul | Div | Mod | Inc | Dec | IncJmpLt | LoadInt | LoadNum => true,
            op if is_bits(op) => true,
            Mov => self.nums.contains(&a[1]),
            LoadUndef | LoadNull | LoadTrue | LoadFalse | GetProp | GetElem | GetGlobal | Call => {
                false
            }
            Neg | Plus => !self.rejoined,
            LoadHole | LoadStr | LoadSelf | LoadThis | GetSlot | StrictEq | StrictNe | Eq | Ne
            | Lt | Le | Gt | Ge | Not | CallMethod | New => false,
            JmpTrue | JmpFalse | JmpDefined | JmpNullish | JmpNotNullish | JmpObj | CheckHole
            | SetSlot | SetElem => return,
            // These write no register.
            Jmp | JmpLt | JmpNotLt | JmpLe | JmpNotLe | JmpGt | JmpNotGt | JmpGe | JmpNotGe
            | SetProp | Ret => return,
            // Glow runs anything else.
            _ => {
                self.mirror = None;
                return self.nums.clear();
            }
        };
        let from_len = std::mem::take(&mut self.wrote_num);
        let number = number || from_len;
        self.mirror = if from_len { Some(a[0]) } else { self.mirror.filter(|&r| r != a[0]) };
        self.nums.retain(|&r| r != a[0]);
        self.shapes.retain(|s| s.0 != a[0]);
        self.slots = self.slots.filter(|s| s.0 != a[0]);
        self.kept = self.kept.filter(|k| k.0 != a[0]);
        if number {
            self.nums.push(a[0]);
        }
    }
    /// Register `r` = the number in xmm0, as `Value::num` stores it.
    fn store_num(&mut self, r: i64) {
        // A NaN is stored in one form (`Value::num`), so it never looks
        // like a tagged value.
        self.bytes(&[0x66, 0x0F, 0x2E, 0xC0]); // ucomisd xmm0, xmm0
        self.bytes(&[0x7B, 0x0F]); // jnp +15: not NaN
        self.bytes(&[0x48, 0xB8]);
        self.u64(Value::num(f64::NAN).0); // mov rax, NaN
        self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xC0]); // movq xmm0, rax
        self.bytes(&[0xF2, 0x0F, 0x11]);
        self.slot(0, r); // movsd [rdi + 8r], xmm0
    }
    /// Register `r` = the value `v`.
    fn store_const(&mut self, r: i64, v: Value) {
        self.bytes(&[0x48, 0xB8]);
        self.u64(v.0); // mov rax, v
        self.bytes(&[0x48, 0x89]);
        self.slot(0, r); // mov [rdi + 8r], rax
    }
    /// xmm1 = 1.0.
    fn one(&mut self) {
        self.bytes(&[0x48, 0xB9]);
        self.u64(1f64.to_bits()); // mov rcx, 1.0
        self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
    }
    /// A loop turn: spends one unit of fuel the way Glow's safepoint does,
    /// or leaves to Glow at `pc` when none is left (Glow then stops).
    fn fuel(&mut self, pc: usize) {
        self.bytes(&[0x48, 0x83, 0x3E, 0x00]); // cmp qword [rsi], 0
        self.jcc(0x84, Target::Exit(pc)); // je
        if self.makes {
            // The collector is due: Glow calls it.
            self.load(0, 3, L::HEAP_BYTES as i64);
            self.cmp_mem(0, 3, L::NEXT_GC as i64);
            self.jcc(0x83, Target::Exit(pc)); // jae
        }
        self.bytes(&[0x48, 0xFF, 0x0E]); // dec qword [rsi]
    }
    /// A jump to `t`; a backward one is a loop turn and spends fuel.
    fn jump_from(&mut self, pc: usize, t: usize) {
        if t < pc && self.region.is_some() {
            return self.region_turn(pc, t, None);
        }
        if t < pc {
            self.fuel(pc);
        }
        self.jmp(Target::Pc(t));
    }
    /// A loop turn in a register loop, where the fuel is in r9 (written
    /// back on the way out): spends one unit and jumps back to `t`. With
    /// none left it puts xmm register `undo` back from xmm0 and leaves to
    /// Glow at `pc`, which then stops.
    fn region_turn(&mut self, pc: usize, t: usize, undo: Option<u8>) {
        self.bytes(&[0x49, 0x83, 0xE9, 0x01]); // sub r9, 1
        self.jcc(0x83, Target::Pc(t)); // jae: there was some
        self.bytes(&[0x49, 0xFF, 0xC1]); // inc r9: back to 0
        if let Some(v) = undo {
            self.movapd(v, 0);
        }
        self.jmp(Target::Exit(pc));
    }

    /// Machine code for one instruction.
    fn inst(&mut self, func: &Func, i: &Inst) {
        use Op::*;
        let (a, pc) = (&i.args, i.pc);
        if self.region.is_some() {
            return self.region_inst(func, i);
        }
        match i.op {
            Mov => {
                self.bytes(&[0x48, 0x8B]);
                self.slot(0, a[1]);
                self.bytes(&[0x48, 0x89]);
                self.slot(0, a[0]);
            }
            LoadInt => self.store_const(a[0], Value::num(a[1] as f64)),
            LoadNum => self.store_const(a[0], Value::num(func.nums[a[1] as usize])),
            LoadUndef => self.store_const(a[0], Value::UNDEFINED),
            LoadNull => self.store_const(a[0], Value::NULL),
            LoadTrue => self.store_const(a[0], Value::TRUE),
            LoadFalse => self.store_const(a[0], Value::FALSE),
            Add | Sub | Mul | Div | Mod | BitAnd | BitOr | BitXor | Shl | Shr | UShr | Lt | Le
            | Gt | Ge
                if !numbers(func, a[3]) =>
            {
                self.step(i)
            }
            Inc | Dec | Neg | Plus | BitNot if !numbers(func, a[2]) => self.step(i),
            JmpLt | JmpNotLt | JmpLe | JmpNotLe | JmpGt | JmpNotGt | JmpGe | JmpNotGe
                if !numbers(func, a[2]) && i.target.is_some_and(|t| t > pc) =>
            {
                self.step(i)
            }
            LoadHole => self.store_const(a[0], Value::HOLE),
            LoadStr => {
                let text = self.texts.iter().find(|t| t.0 == a[1]).expect("a text").1;
                self.store_const(a[0], text);
            }
            Neg => {
                self.load_num(0, a[1], pc);
                self.imm64(1, 1 << 63);
                self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xC9]); // movq xmm1, rcx
                self.bytes(&[0x66, 0x0F, 0x57, 0xC1]); // xorpd xmm0, xmm1
                self.store_num(a[0]);
            }
            Plus => {
                self.load_num(0, a[1], pc);
                self.store_num(a[0]);
            }
            LoadSelf | LoadThis => {
                self.frame(0);
                self.load(0, 0, L::FRAME_THIS as i64);
                if i.op == LoadThis {
                    self.kind_of(); // rcx: 0 and 1 are undefined and null
                    self.bytes(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
                    let own = self.forward(Some(0x87)); // ja
                    self.imm64(0, Value::obj(self.global).0);
                    self.here(own);
                }
                self.store(7, 8 * a[0], 0);
            }
            GetSlot => {
                self.scope(a[1]);
                self.load(0, 1, 8 * a[2]);
                self.store(7, 8 * a[0], 0);
            }
            SetSlot => {
                self.scope(a[1]);
                self.load(0, 7, 8 * a[0]);
                self.store(1, 8 * a[2], 0);
            }
            CheckHole => {
                self.load(0, 7, 8 * a[0]);
                self.kind_of();
                self.bytes(&[0x48, 0x83, 0xF9, 0x04]); // cmp rcx, 4: a hole
                let hole = self.forward(Some(0x84));
                self.step_aside(vec![hole], i);
            }
            JmpTrue | JmpFalse => {
                self.load(0, 7, 8 * a[0]);
                let (yes, no) = self.truth();
                let (go, stay) = if i.op == JmpTrue { (yes, no) } else { (no, yes) };
                go.into_iter().for_each(|k| self.here(k));
                self.jump_from(pc, i.target.expect("target"));
                stay.into_iter().for_each(|k| self.here(k));
            }
            Not => {
                self.load(0, 7, 8 * a[1]);
                let (yes, no) = self.truth();
                no.into_iter().for_each(|k| self.here(k));
                self.store_const(a[0], Value::TRUE);
                let done = self.forward(None);
                yes.into_iter().for_each(|k| self.here(k));
                self.store_const(a[0], Value::FALSE);
                self.here(done);
            }
            JmpDefined => {
                self.load(0, 7, 8 * a[0]);
                self.bytes(&[0x4C, 0x39, 0xC0]); // cmp rax, r8
                self.branch(0x85, pc, i.target.expect("target"));
            }
            JmpNullish | JmpNotNullish => {
                self.load(0, 7, 8 * a[0]);
                self.kind_of();
                self.bytes(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
                let cc = if i.op == JmpNullish { 0x86 } else { 0x87 };
                self.branch(cc, pc, i.target.expect("target"));
            }
            JmpObj => {
                self.load(0, 7, 8 * a[0]);
                self.obj_tag();
                self.branch(0x84, pc, i.target.expect("target"));
            }
            StrictEq | StrictNe | Eq | Ne => self.same(i),
            Lt | Le | Gt | Ge => {
                // As for the jumps below.
                let (first, second) =
                    if matches!(i.op, Lt | Le) { (a[2], a[1]) } else { (a[1], a[2]) };
                self.load_num(0, first, pc);
                self.load_num(1, second, pc);
                self.bytes(&[0x66, 0x0F, 0x2E, 0xC1]); // ucomisd xmm0, xmm1
                let set = if matches!(i.op, Lt | Gt) { 0x97 } else { 0x93 };
                self.bytes(&[0x0F, set, 0xC0, 0x0F, 0xB6, 0xC0]); // seta/setae al; movzx eax, al
                self.store_bool(a[0]);
            }
            SetElem => self.set_elem(func, i),
            Add | Sub | Mul | Div => {
                self.load_num(0, a[1], pc);
                self.load_num(1, a[2], pc);
                let op = match i.op {
                    Add => 0x58,
                    Sub => 0x5C,
                    Mul => 0x59,
                    _ => 0x5E,
                };
                self.bytes(&[0xF2, 0x0F, op, 0xC1]); // addsd/subsd/mulsd/divsd xmm0, xmm1
                self.store_num(a[0]);
            }
            Mod | BitAnd | BitOr | BitXor | Shl | Shr | UShr | BitNot => {
                self.load_num(0, a[1], pc);
                if i.op != BitNot {
                    self.load_num(1, a[2], pc);
                }
                self.bits(i, 0, 1);
                self.store_num(a[0]);
            }
            Inc | Dec => {
                self.load_num(0, a[1], pc);
                self.one();
                self.bytes(&[0xF2, 0x0F, if i.op == Inc { 0x58 } else { 0x5C }, 0xC1]);
                self.store_num(a[0]);
            }
            Jmp => self.jump_from(pc, i.target.expect("target")),
            JmpLt | JmpNotLt | JmpLe | JmpNotLe | JmpGt | JmpNotGt | JmpGe | JmpNotGe => {
                // `ucomisd x, y` compares x with y. a < b is b > a, so
                // Lt and Le put b first; "above" fails on NaN, as < does.
                let (first, ok) = match i.op {
                    JmpLt | JmpNotLt => (a[1], 0x87), // b > a: ja
                    JmpLe | JmpNotLe => (a[1], 0x83), // b >= a: jae
                    JmpGt | JmpNotGt => (a[0], 0x87), // a > b: ja
                    _ => (a[0], 0x83),                // a >= b: jae
                };
                let second = if first == a[0] { a[1] } else { a[0] };
                self.load_num(0, first, pc);
                self.load_num(1, second, pc);
                self.bytes(&[0x66, 0x0F, 0x2E, 0xC1]); // ucomisd xmm0, xmm1
                let want = matches!(i.op, JmpLt | JmpLe | JmpGt | JmpGe);
                // jcc's opposite is cc ^ 1 (ja/jbe, jae/jb).
                self.branch(if want { ok } else { ok ^ 1 }, pc, i.target.expect("target"));
            }
            IncJmpLt => {
                self.load_num(0, a[0], pc);
                self.load_num(1, a[1], pc);
                self.one_into_xmm2();
                self.bytes(&[0xF2, 0x0F, 0x58, 0xC2]); // addsd xmm0, xmm2: the new a
                // Compare b (xmm1) with the new a: jump back while b > a.
                self.bytes(&[0x66, 0x0F, 0x2E, 0xC8]); // ucomisd xmm1, xmm0
                let target = i.target.expect("target");
                self.jcc(0x86, Target::At(0)); // jbe: done, set below
                let done = self.fixups.len() - 1;
                // Taken: spend fuel before writing a, so leaving to Glow
                // here lets Glow redo the whole instruction.
                self.fuel(pc);
                self.store_num(a[0]);
                self.jmp(Target::Pc(target));
                self.here(done);
                self.store_num(a[0]);
            }
            // Property access goes through the inline caches, in Rust.
            GetProp if func.atoms[a[2] as usize] == crate::heap::A_LENGTH => self.length(func, i),
            GetProp => self.prop(func, a[1], a[3], Some(a[0]), None, i),
            SetProp => self.prop(func, a[0], a[3], None, Some(a[2]), i),
            GetElem => self.elem(func, i),
            GetGlobal => self.global(func, a[0], a[1], i),
            // dst, callee | argc << 8, args | pc << 8
            Call | CallMethod | New => {
                let k = self.calls;
                self.calls += 1;
                self.call(func, pc, k);
            }
            // Return: the value goes to `Engine::ray_value`, and stays in
            // rcx for a caller in Ray code.
            Ret => {
                self.load(1, 7, 8 * a[0]); // mov rcx, [rdi + 8v]
                self.store(3, L::RAY_VALUE as i64, 1); // mov [rbx + RAY_VALUE], rcx
                self.bytes(&[0x5B, 0xB8]); // pop rbx; mov eax, RET
                self.u32(RET as u32);
                self.bytes(&[0xC3]); // ret
            }
            // Anything else is Glow's.
            op if leaves(op) => self.exit(pc),
            // Those that cannot fail, or only call for a value.
            Closure | NewObject | NewArray | PushScope | PopScope | CopyScope | InitProp | Push
            | Typeof | GetEnv | SetEnv => {
                self.rejoined = true;
                self.rust(simple as *const () as u64, func, [pc as i64, 0, 0]);
            }
            IterNext => {
                self.rejoined = true;
                self.rust(iter_next as *const () as u64, func, [a[0], a[1], i.next as i64]);
                self.bytes(&[0x83, 0xF8, 0x01]); // cmp eax, 1
                self.jcc(0x84, Target::Pc(i.target.expect("target"))); // je: its end
                self.jcc(0x87, Target::Exit(THROW)); // ja
            }
            _ => self.step(i),
        }
    }

    // ----- general instructions: `r` and `base` are register numbers
    // (rax 0, rcx 1, rdx 2, rbx 3, rsi 6, rdi 7, r8 8 ... r11 11), and memory
    // is always [base + disp32] -----

    /// The REX byte for a 64-bit (`w`) instruction with these registers.
    fn rex(&mut self, w: bool, r: u8, b: u8) {
        let x = 0x40 | (w as u8) << 3 | (r >> 3) << 2 | (b >> 3);
        if x != 0x40 {
            self.bytes(&[x]);
        }
    }
    /// The ModRM byte (and SIB when needed) for [base + disp32].
    fn mem(&mut self, r: u8, base: u8, disp: i64) {
        self.bytes(&[0x80 | (r & 7) << 3 | (base & 7)]);
        if base & 7 == 4 {
            self.bytes(&[0x24]);
        }
        self.u32(disp as i32 as u32);
    }
    /// r = [base + disp] (64 bits).
    fn load(&mut self, r: u8, base: u8, disp: i64) {
        self.rex(true, r, base);
        self.bytes(&[0x8B]);
        self.mem(r, base, disp);
    }
    /// r = [base + disp] (32 bits, zero-extended).
    fn load32(&mut self, r: u8, base: u8, disp: i64) {
        self.rex(false, r, base);
        self.bytes(&[0x8B]);
        self.mem(r, base, disp);
    }
    /// [base + disp] = r.
    fn store(&mut self, base: u8, disp: i64, r: u8) {
        self.rex(true, r, base);
        self.bytes(&[0x89]);
        self.mem(r, base, disp);
    }
    /// [base + disp] = n (a 32-bit number, sign-extended).
    fn store_imm(&mut self, base: u8, disp: i64, n: i64) {
        self.rex(true, 0, base);
        self.bytes(&[0xC7]);
        self.mem(0, base, disp);
        self.u32(n as i32 as u32);
    }
    /// cmp r, [base + disp].
    fn cmp_mem(&mut self, r: u8, base: u8, disp: i64) {
        self.rex(true, r, base);
        self.bytes(&[0x3B]);
        self.mem(r, base, disp);
    }
    /// r = base + disp.
    fn lea(&mut self, r: u8, base: u8, disp: i64) {
        self.rex(true, r, base);
        self.bytes(&[0x8D]);
        self.mem(r, base, disp);
    }
    /// r = n (64 bits).
    fn imm64(&mut self, r: u8, n: u64) {
        self.rex(true, 0, r);
        self.bytes(&[0xB8 + (r & 7)]);
        self.u64(n);
    }
    /// Adds `n` (1 or -1) to the 64-bit number at [base + disp].
    fn bump(&mut self, base: u8, disp: i64, n: i64) {
        self.rex(true, 0, base);
        self.bytes(&[0xFF]);
        self.mem(if n > 0 { 0 } else { 1 }, base, disp);
    }
    /// A jump to a place not written yet; returns it for `here`.
    fn forward(&mut self, cc: Option<u8>) -> usize {
        match cc {
            Some(cc) => self.jcc(cc, Target::At(0)),
            None => self.jmp(Target::At(0)),
        }
        self.fixups.len() - 1
    }

    /// A JavaScript call. When the call site remembers the callee, Ray code
    /// makes the whole call itself: the same checks, frame and registers as
    /// `Engine::enter_frame`, then a jump into the callee's Ray code.
    /// Anything else goes through the `call` helper (which also fills the
    /// call site), exactly as before.
    fn call(&mut self, func: &Func, pc: usize, k: usize) {
        let c = Called::at(func, pc);
        let (dst, callee) = (c.dst as i64, c.callee as i64);
        let (argc, args, next) = (c.argc as i64, c.args as i64, c.next);
        let packed = [pc as i64, k as i64, 0];
        // Only the address is taken: `k` is below the number of `Call`s,
        // which is how many call sites there are.
        let site = self.sites.wrapping_add(k) as u64;
        let field = |off: usize| off as i64;
        let mut slow = Vec::new();
        let mut refund = Vec::new();
        let mut ways = Vec::new();
        if self.direct {
            self.load(0, 7, 8 * callee); // rax = the callee
            self.imm64(10, site); // r10 = the call site
            self.cmp_mem(0, 10, field(std::mem::offset_of!(CallSite, callee)));
            slow.push(self.forward(Some(0x85))); // jne: another function
            // Spend the call's fuel now; the misses below give it back.
            self.bytes(&[0x48, 0x83, 0x2E, 0x01]); // sub qword [rsi], 1
            refund.push(self.forward(Some(0x82))); // jb: there was none
            self.load(0, 3, L::HEAP_BYTES as i64); // the collector is due
            self.cmp_mem(0, 3, L::NEXT_GC as i64);
            refund.push(self.forward(Some(0x83)));
            self.load(11, 3, L::FRAMES_LEN as i64); // too deep
            self.cmp_mem(11, 3, L::MAX_DEPTH as i64);
            refund.push(self.forward(Some(0x83)));
            if c.new {
                // The object it makes; r10 and r11 come back as they were.
                self.rust(new_this as *const () as u64, func, [callee, 0, 0]);
                self.imm64(10, site);
                self.load(11, 3, L::FRAMES_LEN as i64);
            }
            self.lea(2, 7, 8 * func.regs as i64); // rdx = the new registers
            self.load32(0, 10, field(std::mem::offset_of!(CallSite, regs)));
            self.bytes(&[0x48, 0x8D, 0x04, 0xC2]); // lea rax, [rdx + rax*8]
            self.cmp_mem(0, 3, L::REGS_END as i64); // no room for them
            refund.push(self.forward(Some(0x87)));
            // The call happens: save the caller's place, push the frame.
            self.bytes(&[0x49, 0x69, 0xCB]); // imul rcx, r11, FRAME_SIZE
            self.u32(L::FRAME_SIZE as u32);
            self.rex(true, 1, 3);
            self.bytes(&[0x03]);
            self.mem(1, 3, L::FRAMES_START as i64); // add rcx, [rbx + FRAMES_START]
            self.store_imm(1, L::FRAME_PC as i64 - L::FRAME_SIZE as i64, next as i64);
            self.load(0, 10, field(std::mem::offset_of!(CallSite, func)));
            self.store(1, L::FRAME_FUNC as i64, 0);
            self.store_imm(1, L::FRAME_PC as i64, 0);
            self.bytes(&[0x48, 0x89, 0xD0]); // mov rax, rdx
            self.rex(true, 0, 3);
            self.bytes(&[0x2B]);
            self.mem(0, 3, L::REGS_START as i64); // sub rax, [rbx + REGS_START]
            self.bytes(&[0x48, 0xC1, 0xE8, 0x03]); // shr rax, 3: the base
            self.store(1, L::FRAME_BASE as i64, 0);
            self.load(0, 10, field(std::mem::offset_of!(CallSite, env)));
            self.store(1, L::FRAME_ENV as i64, 0);
            match c.this {
                _ if c.new => {
                    self.load(0, 7, 8 * callee);
                    self.store(1, L::FRAME_CALLEE as i64, 0);
                    self.store(1, L::FRAME_NEW_TARGET as i64, 0);
                    self.load(0, 3, L::RAY_VALUE as i64);
                }
                None => self.load(0, 10, field(std::mem::offset_of!(CallSite, this))),
                // What the call gives, but an arrow function has its own.
                Some(this) => {
                    self.load(0, 7, 8 * this as i64);
                    self.bytes(&[0x41, 0x83]); // cmp dword [r10 + arrow], 0
                    self.mem(7, 10, field(std::mem::offset_of!(CallSite, arrow)));
                    self.bytes(&[0]);
                    let given = self.forward(Some(0x84));
                    self.load(0, 10, field(std::mem::offset_of!(CallSite, this)));
                    self.here(given);
                }
            }
            self.store(1, L::FRAME_THIS as i64, 0);
            self.store_imm(1, L::FRAME_RET as i64, dst);
            self.bytes(&[0xC6]);
            self.mem(0, 1, L::FRAME_CONSTRUCT as i64);
            self.bytes(&[u8::from(c.new)]); // mov byte [rcx + CONSTRUCT], new
            self.bump(3, L::FRAMES_LEN as i64, 1);
            // Registers: the arguments (the callee writes the rest).
            for j in 0..argc {
                self.load(0, 7, 8 * (args + j));
                self.store(2, 8 * j, 0);
            }
            // Into the callee's Ray code. Ray code never changes rsi or r8,
            // and leaves rdi as it found it, so nothing needs saving: the
            // caller's registers are rdi - 8 * regs again afterwards. The
            // return address and the callee's `push rbx` keep rsp 16-aligned.
            self.bytes(&[0x48, 0x89, 0xD7]); // mov rdi, rdx
            self.bytes(&[0x41, 0xFF, 0x92]); // call [r10 + entry]
            self.u32(std::mem::offset_of!(CallSite, entry) as u32);
            ways.push(self.forward(None));
            for s in refund {
                self.here(s);
            }
            self.bytes(&[0x48, 0x83, 0x06, 0x01]); // add qword [rsi], 1
            for s in slow {
                self.here(s);
            }
        }
        // Rust does it, or makes the frame and says where to go.
        self.rejoined = true;
        self.rust(call as *const () as u64, func, packed);
        self.bytes(&[0x48, 0x83, 0xF8, 0x01]); // cmp rax, 1
        let end = self.forward(Some(0x82)); // jb: done
        self.jcc(0x84, Target::Exit(pc)); // je: Glow does it
        self.bytes(&[0x48, 0x83, 0xF8, 0x02]); // cmp rax, 2
        self.jcc(0x84, Target::Exit(THROW)); // the throw leaves this Ray code too
        self.lea(7, 7, 8 * func.regs as i64);
        self.bytes(&[0xFF, 0xD0]); // call rax
        ways.into_iter().for_each(|w| self.here(w));
        self.lea(7, 7, -8 * func.regs as i64); // lea rdi, [rdi - 8 * regs]
        self.bytes(&[0x3D]);
        self.u32(RET as u32); // cmp eax, RET
        let other = self.forward(Some(0x85));
        self.bump(3, L::FRAMES_LEN as i64, -1);
        if c.new {
            // What it returned if that is an object, and else what it made.
            self.bytes(&[0x48, 0x89, 0xC8]); // mov rax, rcx
            self.obj_tag();
            let own = self.forward(Some(0x84));
            self.frame(0);
            self.load(0, 0, L::FRAME_SIZE as i64 + L::FRAME_THIS as i64);
            self.here(own);
            self.store(7, 8 * dst, 0);
        } else {
            self.store(7, 8 * dst, 1); // the value, in rcx
        }
        let end2 = self.forward(None);
        // It stopped early or threw.
        self.here(other);
        self.rust_with(after_call as *const () as u64, func, next as i64);
        self.bytes(&[0x5B, 0xC3]); // pop rbx; ret
        self.here(end);
        self.here(end2);
    }

    /// rcx = the fast table entry of the object in register `r`, or a jump
    /// to the misses in `miss` when it holds no object.
    fn fast_entry(&mut self, r: i64, miss: &mut Vec<usize>) {
        self.load(0, 7, 8 * r); // rax = the value
        self.obj_tag();
        miss.push(self.forward(Some(0x85)));
        self.fast_index();
    }
    /// Compares the tag of the value in rax with the object tag (jne after
    /// it: not an object).
    fn obj_tag(&mut self) {
        self.bytes(&[0x48, 0x89, 0xC1, 0x48, 0xC1, 0xE9, 0x30]); // rcx = its tag
        self.bytes(&[0x81, 0xF9]);
        self.u32((Value::obj(0).0 >> 48) as u32); // cmp ecx, the object tag
    }
    /// rcx = the fast entry of the object in rax.
    fn fast_index(&mut self) {
        self.bytes(&[0x89, 0xC1, 0x48, 0xC1, 0xE1]); // ecx = its index; rcx <<= log2(FAST_SIZE)
        self.bytes(&[L::FAST_SIZE.trailing_zeros() as u8]);
        self.rex(true, 1, 3);
        self.bytes(&[0x03]);
        self.mem(1, 3, L::FAST_PTR as i64); // rcx = its fast entry
    }

    /// `dst = arr[key]` for an array and a whole number below its length,
    /// read by Ray code itself; anything else goes to the helper.
    fn elem(&mut self, func: &Func, i: &Inst) {
        let [dst, arr, key] = [0, 1, 2].map(|k| i.args[k]);
        let mut miss = Vec::new();
        self.fast_entry(arr, &mut miss);
        self.whole_key(key, &mut miss);
        self.load(1, 1, L::FAST_ELEMS as i64);
        self.bytes(&[0x48, 0x8B, 0x04, 0xC1]); // mov rax, [rcx + rax*8]
        self.imm64(2, Value::HOLE.0);
        self.bytes(&[0x48, 0x39, 0xD0]); // cmp rax, rdx: a hole reads the prototype
        miss.push(self.forward(Some(0x84)));
        self.store(7, 8 * dst, 0);
        let done = self.forward(None);
        for m in miss {
            self.here(m);
        }
        self.helper(get_elem as *const () as u64, func, [dst, arr, key], i);
        self.here(done);
    }

    /// `dst = arr.length` for a real array, read by Ray code itself.
    fn length(&mut self, func: &Func, i: &Inst) {
        let (dst, arr) = (i.args[0], i.args[1]);
        let mut miss = Vec::new();
        self.fast_entry(arr, &mut miss);
        self.load(2, 1, L::FAST_ELEMS as i64);
        self.bytes(&[0x48, 0x85, 0xD2]); // test rdx, rdx: not an array
        miss.push(self.forward(Some(0x84)));
        self.load32(0, 1, L::FAST_LEN as i64);
        self.bytes(&[0xF2, 0x48, 0x0F, 0x2A, 0xC0]); // cvtsi2sd xmm0, rax
        self.bytes(&[0xF2, 0x0F, 0x11]);
        self.slot(0, dst); // movsd [rdi + 8dst], xmm0
        let done = self.forward(None);
        for m in miss {
            self.here(m);
        }
        self.helper(get_length as *const () as u64, func, [dst, arr, 0], i);
        self.here(done);
    }

    /// `dst = name`, a global whose place the function has already found:
    /// read from the global object's values by Ray code itself.
    fn global(&mut self, func: &Func, dst: i64, name: i64, i: &Inst) {
        // A global's place never changes once found (globals are never
        // deleted), so a place already known is written in as a number.
        let known = func.globals[name as usize].get();
        if known != u32::MAX {
            self.imm64(1, self.global as u64 * L::FAST_SIZE as u64);
            self.rex(true, 1, 3);
            self.bytes(&[0x03]);
            self.mem(1, 3, L::FAST_PTR as i64); // rcx = the global object's fast entry
            self.load(1, 1, L::FAST_SLOTS as i64);
            self.load(0, 1, 8 * known as i64);
            self.store(7, 8 * dst, 0);
            return;
        }
        let cached = func.globals[name as usize].as_ptr() as u64;
        self.imm64(11, cached);
        self.bytes(&[0x41, 0x8B, 0x03]); // mov eax, [r11]: where the global is
        self.bytes(&[0x83, 0xF8, 0xFF]); // cmp eax, -1: not found yet
        let miss = self.forward(Some(0x84));
        self.imm64(1, self.global as u64 * L::FAST_SIZE as u64);
        self.rex(true, 1, 3);
        self.bytes(&[0x03]);
        self.mem(1, 3, L::FAST_PTR as i64); // rcx = the global object's fast entry
        self.load(1, 1, L::FAST_SLOTS as i64);
        self.bytes(&[0x48, 0x8B, 0x04, 0xC1]); // mov rax, [rcx + rax*8]
        self.store(7, 8 * dst, 0);
        let done = self.forward(None);
        self.here(miss);
        self.helper(get_global as *const () as u64, func, [dst, name, 0], i);
        self.here(done);
    }

    /// `dst = obj.name` (`get`) or `obj.name = v` (`set`) with the inline
    /// cache checked by Ray code itself, through the heap's fast table:
    /// an object, the cached shape, then one load or store. On a miss the
    /// helper (and then Glow) does the full lookup.
    fn prop(
        &mut self,
        func: &Func,
        obj: i64,
        slot: i64,
        get: Option<i64>,
        set: Option<i64>,
        i: &Inst,
    ) {
        let pc = i.pc;
        let ic = func.slots[slot as usize].ic.as_ptr() as u64;
        // The colors have settled, so the shape the cache holds now is the
        // one this instruction meets: bet on it, written into the machine
        // code (like V8's optimizing tiers). Another shape takes the miss
        // path, which asks the cache as it is then.
        let (shape, off) = func.slots[slot as usize].ic.get();
        if shape != crate::feedback::NO_SHAPE && self.shapes.contains(&(obj, shape)) {
            // Already checked in this stretch, and nothing since could
            // change it: no checks and no miss path at all.
            self.bytes(&[0x8B]);
            self.slot(0, obj); // mov eax, [rdi + 8obj]: the object's index
            self.bytes(&[0x48, 0xC1, 0xE0, L::FAST_SIZE.trailing_zeros() as u8]); // shl rax, log2(FAST_SIZE)
            self.rex(true, 0, 3);
            self.bytes(&[0x03]);
            self.mem(0, 3, L::FAST_PTR as i64); // rax = its fast entry
            self.load(1, 0, L::FAST_SLOTS as i64); // rcx = the values
            match (get, set) {
                (Some(dst), _) => {
                    self.load(0, 1, 8 * off as i64);
                    self.store(7, 8 * dst, 0);
                }
                (_, Some(v)) => {
                    self.load(2, 7, 8 * v);
                    self.store(1, 8 * off as i64, 2);
                }
                _ => unreachable!("a get or a set"),
            }
            return;
        }
        let mut miss = Vec::new();
        let far =
            get.and_then(|_| self.far(func, slot)).filter(|_| shape == crate::feedback::NO_SHAPE);
        if far.is_some_and(|f| f.mark == STRING_MARK) {
            self.load(0, 7, 8 * obj);
            self.bytes(&[0x48, 0xC1, 0xE8, 0x30, 0x3D]); // shr rax, 48; cmp eax, the kind
            self.u32((Value::str(0).0 >> 48) as u32);
            miss.push(self.forward(Some(0x85)));
        } else {
            self.fast_entry(obj, &mut miss);
        }
        if shape != crate::feedback::NO_SHAPE && self.reuse.contains(&pc) {
            // A later instruction relies on this shape, so a miss goes back
            // to Glow (which redoes this instruction) instead of a helper
            // that could run JavaScript and come back.
            self.bytes(&[0x81]);
            self.mem(7, 1, L::FAST_SHAPE as i64);
            self.u32(shape); // cmp dword [rcx + shape], the shape
            miss.push(self.forward(Some(0x85)));
            self.load(1, 1, L::FAST_SLOTS as i64); // rcx = the values
            match (get, set) {
                (Some(dst), _) => {
                    self.load(0, 1, 8 * off as i64);
                    self.store(7, 8 * dst, 0);
                }
                (_, Some(v)) => {
                    self.load(2, 7, 8 * v);
                    self.store(1, 8 * off as i64, 2);
                }
                _ => unreachable!("a get or a set"),
            }
            let done = self.forward(None);
            for m in miss {
                self.here(m);
            }
            self.exit(pc);
            self.here(done);
            self.shapes.push((obj, shape));
            return;
        }
        if shape != crate::feedback::NO_SHAPE {
            self.bytes(&[0x81]);
            self.mem(7, 1, L::FAST_SHAPE as i64);
            self.u32(shape); // cmp dword [rcx + shape], the shape
            miss.push(self.forward(Some(0x85)));
            self.load(1, 1, L::FAST_SLOTS as i64); // rcx = the values
            match (get, set) {
                (Some(dst), _) => {
                    self.load(0, 1, 8 * off as i64);
                    self.store(7, 8 * dst, 0);
                }
                (_, Some(v)) => {
                    self.load(2, 7, 8 * v);
                    self.store(1, 8 * off as i64, 2);
                }
                _ => unreachable!("a get or a set"),
            }
        } else if let (Some(dst), Some(far)) = (get, far) {
            // It has the property from another object: the same shape, kind
            // and prototype (or the same object), and nothing changed above.
            if far.mark == STRING_MARK {
                self.bytes(&[0x39, 0xC0]); // cmp eax, eax: it is one
            } else if far.mark == ONE_MARK {
                self.bytes(&[0x3D]);
                self.u32(far.up); // cmp eax, the object
            } else {
                self.bytes(&[0x81]);
                self.mem(7, 1, L::FAST_SHAPE as i64);
                self.u32(far.shape);
                miss.push(self.forward(Some(0x85)));
                self.imm64(0, u64::from(far.mark) << 32 | u64::from(far.up));
                self.cmp_mem(0, 1, L::FAST_UP as i64);
            }
            miss.push(self.forward(Some(0x85)));
            self.bytes(&[0x81]);
            self.mem(7, 3, L::TURNS as i64);
            self.u32(far.turns);
            miss.push(self.forward(Some(0x85)));
            if far.holder == crate::feedback::NOBODY {
                self.imm64(0, Value::UNDEFINED.0);
            } else {
                self.load(1, 3, L::FAST_PTR as i64);
                let holder = i64::from(far.holder) * L::FAST_SIZE as i64;
                self.load(1, 1, holder + L::FAST_SLOTS as i64);
                self.load(0, 1, 8 * i64::from(far.off));
            }
            self.store(7, 8 * dst, 0);
        } else {
            self.ic_dynamic(ic, get, set, &mut miss);
        }
        let done = self.forward(None);
        for m in miss {
            self.here(m);
        }
        match (get, set) {
            (Some(dst), _) => {
                let args = [dst | obj << 8, slot, i.next as i64];
                let done = self.helper_done(get_prop as *const () as u64, func, args);
                self.jcc(0x87, Target::Exit(THROW)); // ja: what gives it threw
                self.step(i);
                self.here(done);
            }
            (_, Some(v)) => self.helper(set_prop as *const () as u64, func, [obj, v, slot], i),
            _ => unreachable!("a get or a set"),
        }
        self.here(done);
    }

    /// The inline cache read from memory (when it was still empty at
    /// compile time).
    fn ic_dynamic(&mut self, ic: u64, get: Option<i64>, set: Option<i64>, miss: &mut Vec<usize>) {
        self.imm64(11, ic); // r11 = the inline cache
        self.load32(0, 1, L::FAST_SHAPE as i64);
        self.rex(false, 0, 11);
        self.bytes(&[0x3B]);
        self.mem(0, 11, L::IC_SHAPE as i64); // cmp eax, the cached shape
        miss.push(self.forward(Some(0x85)));
        self.load32(0, 11, L::IC_OFF as i64); // eax = where the value is
        self.load(1, 1, L::FAST_SLOTS as i64); // rcx = the values
        match (get, set) {
            (Some(dst), _) => {
                self.bytes(&[0x48, 0x8B, 0x04, 0xC1]); // mov rax, [rcx + rax*8]
                self.store(7, 8 * dst, 0);
            }
            (_, Some(v)) => {
                self.load(2, 7, 8 * v);
                self.bytes(&[0x48, 0x89, 0x14, 0xC1]); // mov [rcx + rax*8], rdx
            }
            _ => unreachable!("a get or a set"),
        }
    }

    /// xmm2 = 1.0 (keeps xmm1 free).
    fn one_into_xmm2(&mut self) {
        self.bytes(&[0x48, 0xB9]);
        self.u64(1f64.to_bits());
        self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xD1]); // movq xmm2, rcx
    }

    /// Jumps to `t` when condition `cc` holds; a backward jump spends fuel.
    fn branch(&mut self, cc: u8, pc: usize, t: usize) {
        if t > pc {
            return self.jcc(cc, Target::Pc(t));
        }
        self.jcc(cc ^ 1, Target::At(0)); // not taken: skip, set below
        let skip = self.fixups.len() - 1;
        self.jump_from(pc, t);
        self.here(skip);
    }

    /// Points fixup `k` at the current position.
    fn here(&mut self, k: usize) {
        self.fixups[k].1 = Target::At(self.out.len());
    }

    /// Calls `f(vm, func, regs, x, y, _)` with what is in eax for `y`.
    fn rust_with(&mut self, f: u64, func: &Func, x: i64) {
        self.bytes(&[0x41, 0x89, 0xC3]); // mov r11d, eax
        self.bytes(&[0x48, 0x89, 0xFA, 0x57, 0x56, 0x41, 0x50, 0x48, 0x83, 0xEC, 0x08]);
        self.bytes(&[0x48, 0x89, 0xDF, 0x48, 0xBE]); // mov rdi, rbx; mov rsi, func
        self.u64(func as *const Func as u64);
        self.bytes(&[0xB9]);
        self.u32(x as u32); // mov ecx, x
        self.bytes(&[0x45, 0x89, 0xD8]); // mov r8d, r11d
        self.imm64(0, f);
        self.bytes(&[0xFF, 0xD0, 0x48, 0x83, 0xC4, 0x08, 0x41, 0x58, 0x5E, 0x5F]);
    }

    /// Calls `f(vm, func, regs, x, y, z)`. The answer is in eax.
    fn rust(&mut self, f: u64, func: &Func, [x, y, z]: [i64; 3]) {
        self.bytes(&[0x48, 0x89, 0xFA]); // mov rdx, rdi: the registers
        self.bytes(&[0x57, 0x56, 0x41, 0x50]); // push rdi; push rsi; push r8
        self.bytes(&[0x48, 0x83, 0xEC, 0x08]); // sub rsp, 8: keeps the stack 16-aligned
        self.bytes(&[0x48, 0x89, 0xDF]); // mov rdi, rbx: the engine
        self.bytes(&[0x48, 0xBE]);
        self.u64(func as *const Func as u64); // mov rsi, func
        self.bytes(&[0xB9]);
        self.u32(x as u32); // mov ecx, x
        self.bytes(&[0x41, 0xB8]);
        self.u32(y as u32); // mov r8d, y
        self.bytes(&[0x41, 0xB9]);
        self.u32(z as u32); // mov r9d, z
        self.bytes(&[0x48, 0xB8]);
        self.u64(f); // mov rax, f
        self.bytes(&[0xFF, 0xD0]); // call rax
        self.bytes(&[0x48, 0x83, 0xC4, 0x08]); // add rsp, 8
        self.bytes(&[0x41, 0x58, 0x5E, 0x5F]); // pop r8; pop rsi; pop rdi
    }

    /// The same for a helper that answers 0 when it is done: the jump away
    /// then. After it, "equal" means that it answered 1.
    fn helper_done(&mut self, f: u64, func: &Func, args: [i64; 3]) -> usize {
        self.rejoined = true;
        self.rust(f, func, args);
        self.bytes(&[0x85, 0xC0]); // test eax, eax
        let done = self.forward(Some(0x84));
        self.bytes(&[0x83, 0xF8, 0x01]); // cmp eax, 1
        done
    }

    /// Calls a helper for the usual case of instruction `i`, and has Glow do
    /// it if that is not the case.
    fn helper(&mut self, f: u64, func: &Func, args: [i64; 3], i: &Inst) {
        self.rejoined = true;
        self.rust(f, func, args);
        self.bytes(&[0x85, 0xC0]); // test eax, eax
        let other = self.forward(Some(0x85));
        self.step_aside(vec![other], i);
    }

    /// Has Glow run instruction `i`, and goes on after it.
    fn step(&mut self, i: &Inst) {
        let away = self.forward(None);
        self.step_aside(vec![away], i);
    }

    /// The jumps in `from` lead to a place aside where Glow runs
    /// instruction `i`, from where it goes on here.
    fn step_aside(&mut self, from: Vec<usize>, i: &Inst) {
        self.rejoined = true;
        self.steps.push((from, i.pc, i.next, self.out.len()));
    }

    /// Writes those places.
    fn write_steps(&mut self, func: &Func, targets: &[(usize, usize)]) {
        for (from, pc, next, back) in std::mem::take(&mut self.steps) {
            from.into_iter().for_each(|k| self.here(k));
            self.rust(step as *const () as u64, func, [pc as i64, 0, 0]);
            self.bytes(&[0x3D]);
            self.u32(next as u32); // cmp eax, next
            self.jcc(0x84, Target::At(back));
            if let Ok(k) = targets.binary_search_by_key(&pc, |t| t.0) {
                self.bytes(&[0x3D]);
                self.u32(targets[k].1 as u32); // cmp eax, target
                self.jcc(0x84, Target::Pc(targets[k].1));
            }
            self.bytes(&[0x5B, 0xC3]); // pop rbx; ret: a throw
        }
    }

    /// Register `to` = the innermost frame.
    fn frame(&mut self, to: u8) {
        self.load(to, 3, L::FRAMES_LEN as i64);
        self.rex(true, to, to);
        self.bytes(&[0x69, 0xC0 | (to & 7) << 3 | (to & 7)]); // imul to, to, FRAME_SIZE
        self.u32(L::FRAME_SIZE as u32);
        self.rex(true, to, 3);
        self.bytes(&[0x03]);
        self.mem(to, 3, L::FRAMES_START as i64); // add to, [rbx + FRAMES_START]
        self.lea(to, to, -(L::FRAME_SIZE as i64));
    }

    /// rcx = the values of the scope `depth` steps out.
    fn scope(&mut self, depth: i64) {
        self.frame(0);
        self.load32(1, 0, L::FRAME_ENV as i64); // the scope's number
        for k in 0..=depth {
            self.bytes(&[0x48, 0xC1, 0xE1, L::FAST_SIZE.trailing_zeros() as u8]); // shl rcx
            self.rex(true, 1, 3);
            self.bytes(&[0x03]);
            self.mem(1, 3, L::FAST_PTR as i64); // rcx = its fast entry
            if k < depth {
                self.load32(1, 1, L::FAST_UP as i64);
            }
        }
        self.load(1, 1, L::FAST_SLOTS as i64);
    }

    /// rcx = the value in rax less `undefined`: 0 undefined, 1 null, 2
    /// false, 3 true, 4 a hole, and more for all else.
    fn kind_of(&mut self) {
        self.bytes(&[0x48, 0x89, 0xC1, 0x4C, 0x29, 0xC1]); // mov rcx, rax; sub rcx, r8
    }

    /// Jumps for whether the value in rax counts as true: those taken if it
    /// does and those if not.
    fn truth(&mut self) -> (Vec<usize>, Vec<usize>) {
        let (mut yes, mut no) = (Vec::new(), Vec::new());
        self.kind_of();
        self.bytes(&[0x48, 0x83, 0xF9, 0x03]); // cmp rcx, 3
        yes.push(self.forward(Some(0x84)));
        no.push(self.forward(Some(0x82)));
        self.bytes(&[0x4C, 0x39, 0xC0]); // cmp rax, r8
        let number = self.forward(Some(0x82));
        self.obj_tag();
        yes.push(self.forward(Some(0x84)));
        // A string or the like.
        self.bytes(&[0x48, 0x89, 0xFA, 0x57, 0x56, 0x41, 0x50, 0x48, 0x83, 0xEC, 0x08]);
        self.bytes(&[0x48, 0x89, 0xDF, 0x48, 0x89, 0xC6]); // mov rdi, rbx; mov rsi, rax
        self.imm64(0, truthy as *const () as u64);
        self.bytes(&[0xFF, 0xD0, 0x48, 0x83, 0xC4, 0x08, 0x41, 0x58, 0x5E, 0x5F]);
        self.bytes(&[0x85, 0xC0]); // test eax, eax
        yes.push(self.forward(Some(0x85)));
        no.push(self.forward(None));
        self.here(number);
        self.rax_to_xmm(0);
        self.bytes(&[0x66, 0x0F, 0xEF, 0xC9]); // pxor xmm1, xmm1
        self.ucomisd(0, 1);
        no.push(self.forward(Some(0x8A))); // jp: NaN
        no.push(self.forward(Some(0x84))); // je: 0
        yes.push(self.forward(None));
        (yes, no)
    }

    /// Register `r` = true or false, for 1 or 0 in eax.
    fn store_bool(&mut self, r: i64) {
        self.bytes(&[0x49, 0x8D, 0x44, 0x00, 0x02]); // lea rax, [r8 + rax + 2]
        self.store(7, 8 * r, 0);
    }

    /// `===` and the like. What only Glow can tell (whether two strings are
    /// the same, or for `==` what one becomes) is left to it.
    fn same(&mut self, i: &Inst) {
        let (a, loose) = (&i.args, matches!(i.op, Op::Eq | Op::Ne));
        let (mut yes, mut no, mut ask) = (Vec::new(), Vec::new(), Vec::new());
        self.load(0, 7, 8 * a[1]);
        self.load(2, 7, 8 * a[2]);
        self.bytes(&[0x48, 0x39, 0xD0]); // cmp rax, rdx
        let differ = self.forward(Some(0x85));
        self.imm64(1, Value::num(f64::NAN).0);
        self.bytes(&[0x48, 0x39, 0xC8]); // cmp rax, rcx
        no.push(self.forward(Some(0x84)));
        yes.push(self.forward(None));
        self.here(differ);
        self.bytes(&[0x4C, 0x39, 0xC0]); // cmp rax, r8
        let not_number = self.forward(Some(0x83));
        self.bytes(&[0x4C, 0x39, 0xC2]); // cmp rdx, r8
        let mixed = self.forward(Some(0x83));
        self.rax_to_xmm(0);
        self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xCA]); // movq xmm1, rdx
        self.ucomisd(0, 1);
        no.push(self.forward(Some(0x8A)));
        no.push(self.forward(Some(0x85)));
        yes.push(self.forward(None)); // 0 and -0
        self.here(mixed);
        if loose {
            // Neither undefined nor null is like any number.
            self.bytes(&[0x48, 0x89, 0xD1, 0x4C, 0x29, 0xC1]); // mov rcx, rdx; sub rcx, r8
            self.bytes(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
            no.push(self.forward(Some(0x86)));
            ask.push(self.forward(None));
        } else {
            no.push(self.forward(None));
        }
        self.here(not_number);
        if loose {
            // Whether each is undefined or null: both, or neither known.
            self.kind_of();
            self.bytes(&[0x48, 0x83, 0xF9, 0x01]); // cmp rcx, 1
            let full = self.forward(Some(0x87));
            self.bytes(&[0x48, 0x89, 0xD1, 0x4C, 0x29, 0xC1, 0x48, 0x83, 0xF9, 0x01]);
            yes.push(self.forward(Some(0x86)));
            no.push(self.forward(None));
            self.here(full);
            self.bytes(&[0x48, 0x89, 0xD1, 0x4C, 0x29, 0xC1, 0x48, 0x83, 0xF9, 0x01]);
            no.push(self.forward(Some(0x86)));
            ask.push(self.forward(None));
        } else {
            // Of one kind? Then only strings and big numbers may be alike.
            self.bytes(&[0x48, 0x89, 0xC1, 0x48, 0x31, 0xD1]); // mov rcx, rax; xor rcx, rdx
            self.bytes(&[0x48, 0xC1, 0xE9, 0x30]); // shr rcx, 48
            no.push(self.forward(Some(0x85)));
            // Two names (see `Value::name`) that differ are not alike.
            self.bytes(&[0x48, 0x89, 0xC1, 0x48, 0x21, 0xD1]); // mov rcx, rax; and rcx, rdx
            self.bytes(&[0x48, 0xC1, 0xE9, 0x20, 0xF6, 0xC1, 0x01]); // shr rcx, 32; test cl, 1
            no.push(self.forward(Some(0x85)));
            self.bytes(&[0x48, 0xC1, 0xE8, 0x30]); // shr rax, 48: the kind
            for v in [Value::str(0), Value::big(0)] {
                self.bytes(&[0x3D]);
                self.u32((v.0 >> 48) as u32); // cmp eax, kind
                ask.push(self.forward(Some(0x84)));
            }
        }
        let want = matches!(i.op, Op::StrictEq | Op::Eq);
        no.into_iter().for_each(|k| self.here(k));
        self.store_const(a[0], Value::bool(!want));
        let done = self.forward(None);
        yes.into_iter().for_each(|k| self.here(k));
        self.store_const(a[0], Value::bool(want));
        self.here(done);
        self.step_aside(ask, i);
    }

    /// Where the property of slot `slot` was last found, if in another
    /// object than the one asked.
    fn far(&self, func: &Func, slot: i64) -> Option<crate::feedback::Far> {
        let far = func.slots[slot as usize].far.get();
        let known = far.shape != crate::feedback::NO_SHAPE && far.turns == self.turns;
        (known && !far.getter).then_some(far)
    }

    /// `arr[key] = v` for an array that has such an element, by Ray code
    /// itself; anything else goes to the helper.
    fn set_elem(&mut self, func: &Func, i: &Inst) {
        let [arr, key, v] = [0, 1, 2].map(|k| i.args[k]);
        let mut miss = Vec::new();
        self.fast_entry(arr, &mut miss);
        self.bytes(&[0x81]);
        self.mem(7, 1, L::FAST_MARK as i64);
        self.u32(ARRAY_MARK); // cmp dword [rcx + mark]
        miss.push(self.forward(Some(0x85)));
        self.whole_key(key, &mut miss);
        self.load(1, 1, L::FAST_ELEMS as i64);
        self.load(2, 7, 8 * v);
        self.bytes(&[0x48, 0x89, 0x14, 0xC1]); // mov [rcx + rax*8], rdx
        let done = self.forward(None);
        miss.into_iter().for_each(|m| self.here(m));
        self.helper(set_elem as *const () as u64, func, [arr, key, v], i);
        self.here(done);
    }

    /// rax = the whole number in register `key`, if the array whose fast
    /// entry is in rcx has an element there.
    fn whole_key(&mut self, key: i64, miss: &mut Vec<usize>) {
        self.load(2, 7, 8 * key); // rdx = the key
        self.bytes(&[0x4C, 0x39, 0xC2]); // cmp rdx, r8: a number?
        miss.push(self.forward(Some(0x83)));
        self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xC2]); // movq xmm0, rdx
        self.bytes(&[0xF2, 0x48, 0x0F, 0x2C, 0xC0]); // cvttsd2si rax, xmm0
        self.bytes(&[0xF2, 0x48, 0x0F, 0x2A, 0xC8]); // cvtsi2sd xmm1, rax
        self.bytes(&[0x66, 0x0F, 0x2E, 0xC1]); // ucomisd xmm0, xmm1: a whole number?
        miss.push(self.forward(Some(0x85)));
        miss.push(self.forward(Some(0x8A))); // jp: NaN
        self.load32(2, 1, L::FAST_LEN as i64);
        self.bytes(&[0x48, 0x39, 0xD0]); // cmp rax, rdx: below the length (and not negative)?
        miss.push(self.forward(Some(0x83)));
    }

    /// Hands bytecode offset `pc` back to Glow.
    fn exit(&mut self, pc: usize) {
        self.bytes(&[0x5B]); // pop rbx
        self.bytes(&[0xB8]);
        self.u32(pc as u32); // mov eax, pc
        self.bytes(&[0xC3]); // ret
    }

    /// Writes the exits and fills in every jump distance.
    fn finish(mut self, func: &Func) -> Vec<u8> {
        let targets: Vec<(usize, usize)> =
            decode(func).iter().filter_map(|i| Some((i.pc, i.target?))).collect();
        self.write_steps(func, &targets);
        let mut exits = std::collections::HashMap::new();
        for k in 0..self.fixups.len() {
            if let (_, Target::Exit(pc)) = self.fixups[k] {
                let at = *exits.entry(pc).or_insert_with(|| {
                    let at = self.out.len();
                    self.exit(pc);
                    at
                });
                self.fixups[k].1 = Target::At(at);
            }
        }
        for &(at, t) in &self.fixups {
            let dest = match t {
                Target::At(x) => x,
                Target::Pc(pc) => self.labels[&pc],
                Target::In(pc) => self.inner[&pc],
                Target::Exit(_) => unreachable!("exits were placed above"),
            };
            let rel = dest as i64 - (at as i64 + 4);
            self.out[at..at + 4].copy_from_slice(&(rel as i32).to_le_bytes());
        }
        self.out
    }
}

// The fast cases of property instructions, called from Ray code with
// (engine, function, registers, operands), System V style on every
// system. Each returns 0 when done, or 1
// when Glow must run the instruction; then nothing has changed.
//
// SAFETY (all four): Ray code calls these only from `Ray::run`, whose
// caller vouches that `vm` is valid and unused during the call; `func` is
// the function whose Ray code this is (alive, since it owns that code);
// `regs` are its `func.regs` registers, and every operand is a register
// below `func.regs` (proved by `check`) or a feedback slot it owns.

/// `regs[dst] = regs[obj].name`, when the inline cache answers. `x` packs the
/// registers. A function that gives the property may throw: then 2.
extern "sysv64" fn get_prop(
    vm: *mut Engine,
    f: *const Func,
    regs: *mut Value,
    x: u32,
    slot: u32,
    next: u32,
) -> u32 {
    let (vm, f) = unsafe { (&mut *vm, &*f) };
    let (dst, obj, slot) = ((x & 0xFF) as usize, (x >> 8) as usize, slot as usize);
    let o = unsafe { *regs.add(obj) };
    let found = match vm.prop_site(f, slot, o) {
        Some((i, off)) => (vm.heap.obj(i).slots[off], false),
        // The name is the third operand, of two bytes.
        None => {
            let at = next as usize - 4;
            let name = u16::from_le_bytes([f.code[at], f.code[at + 1]]) as usize;
            let stub = || vm.stub(o.as_obj()?, f.atoms[name]);
            match vm.far(f, slot, o).or_else(stub) {
                Some(found) => found,
                None => return 1,
            }
        }
    };
    let v = match found {
        (v, false) => v,
        (getter, true) => match vm.run_getter(getter, o) {
            Ok(v) => v,
            Err(e) => return vm.ray_throw(e, next as usize),
        },
    };
    unsafe { *regs.add(dst) = v };
    0
}

/// `regs[obj].name = regs[v]`, when the inline cache answers.
extern "sysv64" fn set_prop(
    vm: *mut Engine,
    f: *const Func,
    regs: *mut Value,
    obj: u32,
    v: u32,
    slot: u32,
) -> u32 {
    let (vm, f) = unsafe { (&mut *vm, &*f) };
    let (o, v) = unsafe { (*regs.add(obj as usize), *regs.add(v as usize)) };
    match vm.prop_site(f, slot as usize, o) {
        Some((i, off)) => vm.heap.obj_mut(i).slots[off] = v,
        None => return u32::from(!vm.add_known(f, slot as usize, o, v)),
    }
    0
}

/// `regs[dst] = regs[arr][regs[key]]` for an array and a whole number.
extern "sysv64" fn get_elem(
    vm: *mut Engine,
    _: *const Func,
    regs: *mut Value,
    dst: u32,
    arr: u32,
    key: u32,
) -> u32 {
    let vm = unsafe { &*vm };
    let (a, k) = unsafe { (*regs.add(arr as usize), *regs.add(key as usize)) };
    let Some(x) = vm.array_get(a, k).or_else(|| vm.view_at(a, k)) else { return 1 };
    unsafe { *regs.add(dst as usize) = x };
    0
}

/// `regs[dst] = name`, a global the function has already found.
extern "sysv64" fn get_global(
    vm: *mut Engine,
    f: *const Func,
    regs: *mut Value,
    dst: u32,
    name: u32,
    _: u32,
) -> u32 {
    let (vm, f) = unsafe { (&mut *vm, &*f) };
    let Some(off) = vm.global_slot(f, name as usize) else { return 1 };
    let g = vm.global.as_obj().expect("global");
    unsafe { *regs.add(dst as usize) = vm.heap.obj(g).slots[off] };
    0
}

/// The call instruction at `pc`, whose call site is `k`: see
/// `Engine::ray_call`.
extern "sysv64" fn call(
    vm: *mut Engine,
    f: *const Func,
    regs: *mut Value,
    pc: u32,
    k: u32,
    _: u32,
) -> u64 {
    let f = unsafe { &*f };
    let called = Called::at(f, pc as usize);
    // The caller's own Ray code holds the call site.
    let sites = f.ray.get().and_then(|r| r.as_ref());
    // SAFETY: `regs` are the calling function's registers (see above).
    unsafe { (*vm).ray_call(regs, &called, pc as usize, sites.map(|r| (r, k as usize))) }
}

/// What `new regs[callee]()` makes, into `Engine::ray_value`.
extern "sysv64" fn new_this(
    vm: *mut Engine,
    _: *const Func,
    regs: *mut Value,
    callee: u32,
    _: u32,
    _: u32,
) -> u32 {
    unsafe { (*vm).ray_new(*regs.add(callee as usize)) };
    0
}

/// `regs[dst]` = the next value of the walk `regs[it]`: 0, or 1 at its end,
/// or 2 if it threw.
extern "sysv64" fn iter_next(
    vm: *mut Engine,
    _: *const Func,
    regs: *mut Value,
    dst: u32,
    it: u32,
    next: u32,
) -> u32 {
    let vm = unsafe { &mut *vm };
    match vm.iter_next(unsafe { *regs.add(it as usize) }) {
        Ok(Some(v)) => {
            unsafe { *regs.add(dst as usize) = v };
            0
        }
        Ok(None) => 1,
        Err(e) => vm.ray_throw(e, next as usize),
    }
}

/// Runs the instruction at `pc`, one of those that cannot throw. They are
/// as in the table of `ops.rs`.
extern "sysv64" fn simple(
    vm: *mut Engine,
    f: *const Func,
    regs: *mut Value,
    pc: u32,
    _: u32,
    _: u32,
) -> u32 {
    let (vm, f) = unsafe { (&mut *vm, &*f) };
    let code = &f.code[pc as usize..];
    // Registers are bytes; what is not one is two.
    let reg = |i: usize| code[i] as usize;
    let wide = |i: usize| u16::from_le_bytes([code[i], code[i + 1]]) as usize;
    let get = |i: usize| unsafe { *regs.add(reg(i)) };
    let made = match OPS[code[0] as usize] {
        Op::Closure => vm.closure(f.funcs[wide(2)].awake().clone()),
        Op::NewObject => vm.new_object(),
        Op::NewArray => vm.new_array(Vec::new()),
        Op::Typeof => vm.type_of(get(2)),
        Op::GetEnv => vm.frames.last().expect("frame").env,
        op => {
            match op {
                Op::PushScope => vm.push_scope(wide(1)),
                Op::PopScope => vm.pop_scope(),
                Op::CopyScope => vm.copy_scope(),
                Op::InitProp => vm.init_prop(get(1), f.atoms[wide(2)], get(4)),
                Op::Push => vm.literal_push(get(1), get(2)),
                Op::SetEnv => vm.frames.last_mut().expect("frame").env = get(1),
                _ => unreachable!("not a simple one"),
            }
            return 0;
        }
    };
    unsafe { *regs.add(reg(1)) = made };
    0
}

/// Runs the instruction at `pc` as Glow does. Returns where to go on, or
/// `THROW`.
extern "sysv64" fn step(
    vm: *mut Engine,
    _: *const Func,
    _: *mut Value,
    pc: u32,
    _: u32,
    _: u32,
) -> u32 {
    unsafe { (*vm).ray_step(pc as usize) as u32 }
}

/// Whether a value that is no number, object, `undefined` or the like counts
/// as true.
extern "sysv64" fn truthy(vm: *mut Engine, v: Value) -> u32 {
    unsafe { (*vm).truthy(v) }.into()
}

/// `regs[arr][regs[key]] = regs[v]` for what needs no more than that.
extern "sysv64" fn set_elem(
    vm: *mut Engine,
    _: *const Func,
    regs: *mut Value,
    arr: u32,
    key: u32,
    v: u32,
) -> u32 {
    let vm = unsafe { &mut *vm };
    let [arr, key, v] = [arr, key, v].map(|r| unsafe { *regs.add(r as usize) });
    u32::from(!vm.view_put(arr, key, v))
}

/// A call came back with `code` instead of a value: see `Engine::ray_back`.
extern "sysv64" fn after_call(
    vm: *mut Engine,
    _: *const Func,
    _: *mut Value,
    next: u32,
    code: u32,
    _: u32,
) -> u32 {
    unsafe { (*vm).ray_back(code as usize, next as usize) as u32 }
}

/// `regs[dst] = regs[arr].length` for a real array.
extern "sysv64" fn get_length(
    vm: *mut Engine,
    _: *const Func,
    regs: *mut Value,
    dst: u32,
    arr: u32,
    _: u32,
) -> u32 {
    let vm = unsafe { &*vm };
    let v = unsafe { *regs.add(arr as usize) };
    let text = || v.as_str().map(|s| Value::num(vm.heap.str_len(s) as f64));
    let Some(n) = vm.array_length(v).or_else(text) else { return 1 };
    unsafe { *regs.add(dst as usize) = n };
    0
}

/// Memory that can hold and run machine code.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
pub(crate) mod exec {
    unsafe extern "C" {
        fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
        fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
        fn munmap(addr: *mut u8, len: usize) -> i32;
    }

    /// Code copied into its own pages, then made read-and-run only.
    pub struct Code {
        ptr: *mut u8,
        len: usize,
    }

    impl Code {
        pub fn new(bytes: &[u8]) -> Option<Code> {
            const READ: i32 = 1;
            const WRITE: i32 = 2;
            const RUN: i32 = 4;
            const PRIVATE_ANON: i32 = 0x02 | 0x20;
            let len = bytes.len().max(1);
            // SAFETY: a fresh private mapping; it is written while it is
            // writable, then switched to read-and-run before any call. It is
            // unmapped only in `drop`, once nothing can call it.
            unsafe {
                let ptr = mmap(std::ptr::null_mut(), len, READ | WRITE, PRIVATE_ANON, -1, 0);
                if ptr as isize == -1 {
                    return None;
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                if mprotect(ptr, len, READ | RUN) != 0 {
                    munmap(ptr, len);
                    return None;
                }
                Some(Code { ptr, len })
            }
        }

        pub fn ptr(&self) -> *const u8 {
            self.ptr
        }
    }

    impl Drop for Code {
        fn drop(&mut self) {
            // SAFETY: `ptr` and `len` came from `mmap` in `new`.
            unsafe {
                munmap(self.ptr, self.len);
            }
        }
    }
}

/// Memory that can hold and run machine code, from Windows' own
/// allocator in kernel32, which every Windows program links.
#[cfg(all(target_arch = "x86_64", windows))]
pub(crate) mod exec {
    unsafe extern "system" {
        fn VirtualAlloc(addr: *mut u8, len: usize, kind: u32, protect: u32) -> *mut u8;
        fn VirtualProtect(addr: *mut u8, len: usize, protect: u32, old: *mut u32) -> i32;
        fn VirtualFree(addr: *mut u8, len: usize, kind: u32) -> i32;
    }

    /// Releases a whole allocation (with a length of 0).
    const RELEASE: u32 = 0x8000;

    /// Code copied into its own pages, then made read-and-run only.
    pub struct Code {
        ptr: *mut u8,
    }

    impl Code {
        pub fn new(bytes: &[u8]) -> Option<Code> {
            const COMMIT_AND_RESERVE: u32 = 0x1000 | 0x2000;
            const READ_WRITE: u32 = 0x04;
            const READ_RUN: u32 = 0x20;
            let len = bytes.len().max(1);
            // SAFETY: fresh private pages; they are written while they are
            // writable, then switched to read-and-run before any call. They
            // are freed only in `drop`, once nothing can call them.
            unsafe {
                let ptr = VirtualAlloc(std::ptr::null_mut(), len, COMMIT_AND_RESERVE, READ_WRITE);
                if ptr.is_null() {
                    return None;
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                let mut old = 0;
                if VirtualProtect(ptr, len, READ_RUN, &mut old) == 0 {
                    VirtualFree(ptr, 0, RELEASE);
                    return None;
                }
                Some(Code { ptr })
            }
        }

        pub fn ptr(&self) -> *const u8 {
            self.ptr
        }
    }

    impl Drop for Code {
        fn drop(&mut self) {
            // SAFETY: `ptr` came from `VirtualAlloc` in `new`.
            unsafe {
                VirtualFree(self.ptr, 0, RELEASE);
            }
        }
    }
}

/// Other systems: no Ray code yet, so Glow runs everything.
#[cfg(not(all(target_arch = "x86_64", any(target_os = "linux", windows))))]
pub(crate) mod exec {
    pub struct Code;

    impl Code {
        pub fn new(_: &[u8]) -> Option<Code> {
            None
        }

        pub fn ptr(&self) -> *const u8 {
            std::ptr::null()
        }
    }
}
