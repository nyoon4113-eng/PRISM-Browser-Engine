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
use crate::ops::{Op, Operand, TABLE, WINDOW, read};
use crate::value::Value;
use std::cell::Cell;

/// What Ray code returns when a call inside it threw (see
/// `Engine::ray_call`).
pub const THROW: usize = u32::MAX as usize;
/// What Ray code returns when its function returned; the value is in
/// `Engine::ray_value`.
pub const RET: usize = u32::MAX as usize - 1;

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
}

/// No value has these bits, so an empty call site never matches.
const EMPTY: u64 = u64::MAX;

/// Machine code for one function, and where Glow may enter it.
pub struct Ray {
    code: exec::Code,
    /// Loop tops (bytecode offsets) whose whole loop Ray knows.
    entries: Vec<u32>,
    /// One per `Call`, in order (empty when calls are not made directly).
    sites: Box<[CallSite]>,
    /// Where a direct call into this function starts, if it can.
    direct: Option<usize>,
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

    /// Remembers at call site `k` that the closure `callee` runs `func`,
    /// whose Ray code is `code`. Only for a call with exactly as many
    /// arguments as `func` has parameters.
    pub fn remember(
        &self,
        k: usize,
        callee: Value,
        func: &Func,
        env: Value,
        this: Value,
        code: &Ray,
    ) {
        let (Some(site), Some(entry)) = (self.sites.get(k), code.direct) else { return };
        site.entry.set(code.code.ptr() as u64 + entry as u64);
        site.func.set(func as *const Func as u64);
        site.env.set(env.0);
        site.this.set(this.0);
        site.regs.set(func.regs as u32);
        site.callee.set(callee.0);
    }

    /// True when Glow can enter Ray at bytecode offset `pc`.
    #[inline]
    pub fn enters_at(&self, pc: usize) -> bool {
        self.entries.contains(&(pc as u32))
    }

    /// Runs from `pc` until Ray meets something it does not handle, and
    /// returns where Glow continues.
    ///
    /// # Safety
    /// `regs` must point at the frame's first register, with at least
    /// `func.regs` registers after it that nothing else uses during the
    /// call: Ray reads and writes the registers the bytecode names, and
    /// `check` proved those are below `func.regs`. `fuel` and `vm` must
    /// be valid, and nothing else may use the engine during the call:
    /// property access calls back into it through `vm`.
    pub unsafe fn run(
        &self,
        regs: *mut Value,
        fuel: *mut u64,
        pc: usize,
        vm: *mut Engine,
    ) -> usize {
        // SAFETY: the code was written by `compile` for exactly this
        // signature (System V: regs in rdi, fuel in rsi, pc in edx, vm in
        // rcx, the result in eax), and the caller vouches for the rest.
        unsafe {
            let f: extern "sysv64" fn(*mut Value, *mut u64, u32, *mut Engine) -> u32 =
                std::mem::transmute(self.code.ptr());
            f(regs, fuel, pc as u32, vm) as usize
        }
    }
}

/// Builds Ray code for `func`, or `None` when it has no loop Ray knows
/// completely (then entering Ray would only cost time) or the system is
/// not supported. With `direct`, Ray code makes calls to Ray functions
/// itself (off while a Light Trail records calls).
pub fn compile(func: &Func, direct: bool, global: u32) -> Option<Ray> {
    if !cfg!(all(target_arch = "x86_64", any(target_os = "linux", windows))) {
        return None;
    }
    let insts = decode(func);
    // A loop is a jump back from `at` to `top`. Ray enters only at the
    // tops of loops whose every instruction it knows.
    let entries: Vec<u32> = insts
        .iter()
        .filter_map(|i| i.target.filter(|&t| t < i.pc).map(|top| (top, i.pc)))
        .filter(|&(top, end)| insts.iter().filter(|i| (top..=end).contains(&i.pc)).all(knows))
        .map(|(top, _)| top as u32)
        .collect();
    let mut entries = entries;
    // A function Ray knows completely, with no `try`, can also start in Ray
    // (calls from Ray code jump straight into it).
    if func.handlers.is_empty() && insts.iter().all(knows) && !entries.contains(&0) {
        entries.push(0);
    }
    if entries.is_empty() {
        return None;
    }
    let calls = insts.iter().filter(|i| i.op == Op::Call).count();
    let sites: Box<[CallSite]> = (0..if direct { calls } else { 0 })
        .map(|_| CallSite { callee: Cell::new(EMPTY), ..CallSite::default() })
        .collect();
    let params = func.params as i64;
    let consts = func.consts.iter().enumerate();
    let consts = consts.filter(|(_, c)| c.is_num()).map(|(j, c)| (params + j as i64, c.0));
    let consts = consts.collect();
    let mut a = Asm { direct, global, sites: sites.as_ptr(), consts, ..Asm::default() };
    // Where jumps land, what is known about registers starts over.
    let landings: Vec<usize> =
        insts.iter().filter_map(|i| i.target).chain(entries.iter().map(|&e| e as usize)).collect();
    // rbx keeps the engine for property access; it is saved here and put
    // back at every exit.
    a.bytes(&[0x53, 0x48, 0x89, 0xCB]); // push rbx; mov rbx, rcx
    // r8 holds the first non-number value: a value is a number when it
    // is below r8 (see `Value::is_num`).
    a.bytes(&[0x49, 0xB8]);
    a.u64(Value::UNDEFINED.0);
    for &e in &entries {
        a.bytes(&[0x81, 0xFA]); // cmp edx, e
        a.u32(e);
        a.jcc(0x84, Target::Pc(e as usize)); // je
    }
    a.bytes(&[0x5B, 0x89, 0xD0, 0xC3]); // pop rbx; mov eax, edx; ret
    // A direct call from other Ray code: rbx, r8 and rsi are already set
    // (rdi is the new frame's registers). rbx is saved to match the exits.
    // It writes its own constants and undefined variables (r8 is
    // undefined), so callers only copy arguments.
    let direct = entries.contains(&0).then(|| {
        let at = a.out.len();
        a.bytes(&[0x53]); // push rbx
        for (j, c) in func.consts.iter().enumerate() {
            a.imm64(0, c.0);
            a.store(7, 8 * (params + j as i64), 0);
        }
        for r in params + func.consts.len() as i64..func.vars_end as i64 {
            a.store(7, 8 * r, 8);
        }
        a.jmp(Target::Pc(0));
        at
    });
    a.reuse = reused_objects(func, &insts, &landings);
    let range = (params + func.consts.len() as i64, params + func.consts.len() as i64);
    let mut regions = regions(&insts, &a.consts, (params, range.1));
    regions.reverse();
    for i in &insts {
        if let Some(region) = regions.pop_if(|r| r.start == i.pc) {
            a.enter_region(region, &insts, &landings);
        }
        if landings.contains(&i.pc) {
            a.nums.clear();
            a.shapes.clear();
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
        if a.rejoined || i.op == Op::Call {
            a.shapes.clear();
            a.rejoined = false;
        }
    }
    exec::Code::new(&a.finish()).map(|code| Ray { code, entries, sites, direct })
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

/// One decoded instruction.
struct Inst {
    pc: usize,
    op: Op,
    /// Operands, in table order, with jumps already turned into targets.
    args: Vec<i64>,
    target: Option<usize>,
}

fn decode(func: &Func) -> Vec<Inst> {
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
        out.push(Inst { pc, op: OPS[op], args, target });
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

/// True when Ray writes machine code for this instruction.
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

/// A loop of plain number math whose registers live in xmm3..xmm15 while
/// it runs, like the register allocation of V8's optimizing compilers:
/// no memory traffic and no checks inside. Every way in loads and checks
/// them; every way out writes them back first.
struct Region {
    start: usize,
    end: usize,
    /// The bytecode registers kept in xmm3, xmm4 ..., with the bits of
    /// those that are number constants (loaded once, never written back).
    regs: Vec<(i64, Option<u64>)>,
    /// Jumps leaving the loop: fixup index and where they really go.
    stubs: Vec<(usize, Target)>,
}

/// Most registers one loop keeps in xmm registers (xmm3..xmm15).
const REGION_REGS: usize = 13;

/// Instructions that only do number math on registers (or jump).
fn pure(i: &Inst) -> bool {
    use Op::*;
    matches!(
        i.op,
        Mov | LoadInt
            | LoadNum
            | Add
            | Sub
            | Mul
            | Div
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
    )
}

/// The outermost loops made only of pure instructions, with at most
/// `REGION_REGS` registers (number constants are written into the code
/// and need none).
fn regions(insts: &[Inst], consts: &[(i64, u64)], nconsts: (i64, i64)) -> Vec<Region> {
    let mut out: Vec<Region> = Vec::new();
    let mut loops: Vec<(usize, usize)> =
        insts.iter().filter_map(|i| i.target.filter(|&t| t < i.pc).map(|t| (t, i.pc))).collect();
    loops.sort_by_key(|&(top, end)| (top, std::cmp::Reverse(end)));
    for (start, end) in loops {
        if out.iter().any(|r| r.start <= start && end <= r.end) {
            continue;
        }
        let body: Vec<&Inst> = insts.iter().filter(|i| (start..=end).contains(&i.pc)).collect();
        if !body.iter().all(|i| pure(i)) {
            continue;
        }
        let mut regs: Vec<(i64, Option<u64>)> = Vec::new();
        let mut ok = true;
        for i in &body {
            let n = match i.op {
                Op::LoadInt | Op::LoadNum => 1,
                Op::Jmp => 0,
                _ => i.args.len(),
            };
            for &r in &i.args[..n] {
                let bits = consts.iter().find(|c| c.0 == r).map(|c| c.1);
                // A constant that is not a number cannot live in a number register.
                ok &= bits.is_some() || !(nconsts.0..nconsts.1).contains(&r);
                if !regs.iter().any(|x| x.0 == r) {
                    regs.push((r, bits));
                }
            }
        }
        if ok && regs.len() <= REGION_REGS {
            out.push(Region { start, end, regs, stubs: Vec::new() });
        }
    }
    out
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
    /// One instruction inside a register loop: every value is a number in
    /// an xmm register, so math is a single SSE instruction.
    fn region_inst(&mut self, func: &Func, i: &Inst) {
        use Op::*;
        let (a, pc) = (&i.args, i.pc);
        let x = |s: &Self, r: i64| s.xmm(r).expect("a loop register");
        match i.op {
            Mov => {
                let (d, s) = (x(self, a[0]), x(self, a[1]));
                if d != s {
                    self.movapd(d, s);
                }
            }
            LoadInt | LoadNum => {
                let n = if i.op == LoadInt { a[1] as f64 } else { func.nums[a[1] as usize] };
                self.imm64(0, Value::num(n).0);
                self.rax_to_xmm(x(self, a[0]));
            }
            Add | Sub | Mul | Div => {
                let op = match i.op {
                    Add => 0x58,
                    Sub => 0x5C,
                    Mul => 0x59,
                    _ => 0x5E,
                };
                let (d, l, r) = (x(self, a[0]), x(self, a[1]), x(self, a[2]));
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
            }
            Inc | Dec => {
                let (d, s) = (x(self, a[0]), x(self, a[1]));
                if d != s {
                    self.movapd(d, s);
                }
                self.sse(if i.op == Inc { 0x58 } else { 0x5C }, d, 2); // xmm2 is 1.0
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
                let (f, s) = (x(self, first), x(self, second));
                self.ucomisd(f, s);
                let want = matches!(i.op, JmpLt | JmpLe | JmpGt | JmpGe);
                self.branch(if want { ok } else { ok ^ 1 }, pc, i.target.expect("target"));
            }
            IncJmpLt => {
                let (va, vb) = (x(self, a[0]), x(self, a[1]));
                // The new a goes to xmm0 first: running out of fuel leaves
                // to Glow with a unchanged, and Glow redoes the instruction.
                self.movapd(0, va);
                self.sse(0x58, 0, 2);
                self.ucomisd(vb, 0);
                self.jcc(0x86, Target::At(0)); // jbe: done, set below
                let done = self.fixups.len() - 1;
                self.fuel(pc);
                self.movapd(va, 0);
                self.jmp(Target::Pc(i.target.expect("target")));
                self.here(done);
                self.movapd(va, 0);
            }
            _ => unreachable!("register loops hold only pure instructions"),
        }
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
    /// memory.
    /// A NaN made inside the loop keeps the processor's form. That form
    /// already reads as a number (it is below the tags), but values are
    /// stored in `Value::num`'s one form everywhere else, so it is put in
    /// that form here, on the way out, never inside the loop.
    fn flush(&mut self, regs: &[(i64, Option<u64>)]) {
        self.bytes(&[0x4C, 0x89, 0x0E]); // mov [rsi], r9: the fuel
        for (k, &(r, bits)) in regs.iter().enumerate() {
            if bits.is_some() {
                continue;
            }
            let x = 3 + k as u8;
            self.ucomisd(x, x);
            self.bytes(&[0x7B, 0x0F]); // jnp +15: not NaN
            self.imm64(0, Value::num(f64::NAN).0);
            self.rax_to_xmm(x);
            self.bytes(&[0xF2]);
            if x > 7 {
                self.bytes(&[0x44]);
            }
            self.bytes(&[0x0F, 0x11]);
            self.slot(x & 7, r); // movsd [rdi + 8r], xmmx
        }
    }
    /// Starts a register loop. Each place a jump or an entry can land in
    /// it gets a way in that loads and checks every register (leaving to
    /// Glow there if one holds no number) and then jumps inside.
    fn enter_region(&mut self, g: Region, insts: &[Inst], landings: &[usize]) {
        self.jmp(Target::Pc(g.start)); // falling in goes through the way in too
        for i in insts.iter().filter(|i| (g.start..=g.end).contains(&i.pc)) {
            if !landings.contains(&i.pc) {
                continue;
            }
            self.label(i.pc);
            for (k, &(r, bits)) in g.regs.iter().enumerate() {
                if let Some(bits) = bits {
                    self.imm64(0, bits);
                } else {
                    self.load(0, 7, 8 * r);
                    self.bytes(&[0x4C, 0x39, 0xC0]); // cmp rax, r8
                    self.jcc(0x83, Target::Exit(i.pc)); // jae: not a number
                }
                self.rax_to_xmm(3 + k as u8);
            }
            self.bytes(&[0x4C, 0x8B, 0x0E]); // mov r9, [rsi]: the fuel
            self.one_into_xmm2(); // xmm2 = 1.0 for the whole loop
            self.jmp(Target::In(i.pc));
        }
        self.region = Some(g);
    }
    /// Ends the register loop: falling out writes the registers back, and
    /// so does each stub that a jump out of the loop goes through.
    fn leave_region(&mut self) {
        let g = self.region.take().expect("in a register loop");
        self.flush(&g.regs);
        let done = self.forward(None);
        for &(k, t) in &g.stubs {
            self.fixups[k].1 = Target::At(self.out.len());
            self.flush(&g.regs);
            self.jmp(t);
        }
        self.here(done);
        self.nums.clear();
        self.shapes.clear();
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
        let number = match i.op {
            Add | Sub | Mul | Div | Inc | Dec | IncJmpLt | LoadInt | LoadNum => true,
            Mov => self.nums.contains(&a[1]),
            LoadUndef | LoadNull | LoadTrue | LoadFalse | GetProp | GetElem | GetGlobal | Call => {
                false
            }
            // These write no register.
            Jmp | JmpLt | JmpNotLt | JmpLe | JmpNotLe | JmpGt | JmpNotGt | JmpGe | JmpNotGe
            | SetProp | Ret => return,
            // Glow runs anything else, so this point is never reached in Ray.
            _ => return self.nums.clear(),
        };
        self.nums.retain(|&r| r != a[0]);
        self.shapes.retain(|s| s.0 != a[0]);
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
        if self.region.is_some() {
            // In a register loop the fuel is in r9 (written back on the way out).
            self.bytes(&[0x4D, 0x85, 0xC9]); // test r9, r9
            self.jcc(0x84, Target::Exit(pc)); // je
            self.bytes(&[0x49, 0xFF, 0xC9]); // dec r9
            return;
        }
        self.bytes(&[0x48, 0x83, 0x3E, 0x00]); // cmp qword [rsi], 0
        self.jcc(0x84, Target::Exit(pc)); // je
        self.bytes(&[0x48, 0xFF, 0x0E]); // dec qword [rsi]
    }
    /// A jump to `t`; a backward one is a loop turn and spends fuel.
    fn jump_from(&mut self, pc: usize, t: usize) {
        if t < pc {
            self.fuel(pc);
        }
        self.jmp(Target::Pc(t));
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
            GetProp if func.atoms[a[2] as usize] == crate::heap::A_LENGTH => {
                self.length(func, a[0], a[1], pc)
            }
            GetProp => self.prop(func, a[1], a[3], Some(a[0]), None, pc),
            SetProp => self.prop(func, a[0], a[3], None, Some(a[2]), pc),
            GetElem => self.elem(func, a[0], a[1], a[2], pc),
            GetGlobal => self.global(func, a[0], a[1], pc),
            // dst, callee | argc << 8, args | pc << 8
            Call => {
                let k = self.calls;
                self.calls += 1;
                self.call(func, a, pc, k);
            }
            // Return: the value goes to `Engine::ray_value`.
            Ret => {
                self.load(0, 7, 8 * a[0]); // mov rax, [rdi + 8v]
                self.store(3, L::RAY_VALUE as i64, 0); // mov [rbx + RAY_VALUE], rax
                self.bytes(&[0x5B, 0xB8]); // pop rbx; mov eax, RET
                self.u32(RET as u32);
                self.bytes(&[0xC3]); // ret
            }
            // Anything else: Glow runs it.
            _ => self.exit(pc),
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
    fn call(&mut self, func: &Func, a: &[i64], pc: usize, k: usize) {
        let (dst, callee, argc, args) = (a[0], a[1], a[2], a[3]);
        let next =
            pc + 1 + TABLE[Op::Call as usize].operands.iter().map(|o| o.size()).sum::<usize>();
        let packed = [dst, callee | argc << 8 | (k as i64) << 16, args | (pc as i64) << 8];
        if !self.direct {
            return self.helper(call as *const () as u64, func, packed, pc);
        }
        // Only the address is taken: `k` is below the number of `Call`s,
        // which is how many call sites there are.
        let site = self.sites.wrapping_add(k) as u64;
        let field = |off: usize| off as i64;
        let mut slow = Vec::new();
        self.load(0, 7, 8 * callee); // rax = the callee
        self.imm64(10, site); // r10 = the call site
        self.cmp_mem(0, 10, field(std::mem::offset_of!(CallSite, callee)));
        slow.push(self.forward(Some(0x85))); // jne: another function
        self.bytes(&[0x48, 0x83, 0x3E, 0x00]); // cmp qword [rsi], 0: no fuel
        slow.push(self.forward(Some(0x84)));
        self.load(0, 3, L::HEAP_BYTES as i64); // the collector is due
        self.cmp_mem(0, 3, L::NEXT_GC as i64);
        slow.push(self.forward(Some(0x83)));
        self.load(11, 3, L::FRAMES_LEN as i64); // too deep
        self.cmp_mem(11, 3, L::MAX_DEPTH as i64);
        slow.push(self.forward(Some(0x83)));
        self.lea(2, 7, 8 * func.regs as i64); // rdx = the new registers
        self.load32(0, 10, field(std::mem::offset_of!(CallSite, regs)));
        self.bytes(&[0x48, 0x8D, 0x04, 0xC2]); // lea rax, [rdx + rax*8]
        self.cmp_mem(0, 3, L::REGS_END as i64); // no room for them
        slow.push(self.forward(Some(0x87)));
        // The call happens: spend fuel, save the caller's place, push the frame.
        self.bytes(&[0x48, 0xFF, 0x0E]); // dec qword [rsi]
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
        self.load(0, 10, field(std::mem::offset_of!(CallSite, this)));
        self.store(1, L::FRAME_THIS as i64, 0);
        self.store_imm(1, L::FRAME_RET as i64, dst);
        self.bytes(&[0xC6]);
        self.mem(0, 1, L::FRAME_CONSTRUCT as i64);
        self.bytes(&[0x00]); // mov byte [rcx + CONSTRUCT], 0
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
        self.lea(7, 7, -8 * func.regs as i64); // lea rdi, [rdi - 8 * regs]
        self.bytes(&[0x3D]);
        self.u32(RET as u32); // cmp eax, RET
        let other = self.forward(Some(0x85));
        self.load(0, 3, L::RAY_VALUE as i64);
        self.store(7, 8 * dst, 0);
        self.bump(3, L::FRAMES_LEN as i64, -1);
        let end = self.forward(None);
        // The callee stopped early or threw: `after_call` finishes the call.
        self.here(other);
        self.bytes(&[0x41, 0x89, 0xC3]); // mov r11d, eax
        self.bytes(&[0x48, 0x89, 0xFA, 0x57, 0x56, 0x41, 0x50, 0x48, 0x83, 0xEC, 0x08]);
        self.bytes(&[0x48, 0x89, 0xDF, 0x48, 0xBE]); // mov rdi, rbx; mov rsi, func
        self.u64(func as *const Func as u64);
        self.bytes(&[0xB9]);
        self.u32(dst as u32);
        self.bytes(&[0x45, 0x89, 0xD8, 0x41, 0xB9]); // mov r8d, r11d; mov r9d, next
        self.u32(next as u32);
        self.bytes(&[0x48, 0xB8]);
        self.u64(after_call as *const () as u64);
        self.bytes(&[0xFF, 0xD0, 0x48, 0x83, 0xC4, 0x08, 0x41, 0x58, 0x5E, 0x5F]);
        self.bytes(&[0x85, 0xC0]); // test eax, eax
        let ok = self.forward(Some(0x84));
        self.jmp(Target::Exit(THROW));
        self.here(ok);
        let end2 = self.forward(None);
        for s in slow {
            self.here(s);
        }
        self.helper(call as *const () as u64, func, packed, pc);
        self.here(end);
        self.here(end2);
    }

    /// rcx = the fast table entry of the object in register `r`, or a jump
    /// to the misses in `miss` when it holds no object.
    fn fast_entry(&mut self, r: i64, miss: &mut Vec<usize>) {
        self.load(0, 7, 8 * r); // rax = the value
        self.bytes(&[0x48, 0x89, 0xC1, 0x48, 0xC1, 0xE9, 0x30]); // rcx = its tag
        self.bytes(&[0x81, 0xF9]);
        self.u32((Value::obj(0).0 >> 48) as u32); // cmp ecx, the object tag
        miss.push(self.forward(Some(0x85)));
        self.bytes(&[0x89, 0xC1, 0x48, 0xC1, 0xE1]); // ecx = its index; rcx <<= log2(FAST_SIZE)
        self.bytes(&[L::FAST_SIZE.trailing_zeros() as u8]);
        self.rex(true, 1, 3);
        self.bytes(&[0x03]);
        self.mem(1, 3, L::FAST_PTR as i64); // rcx = its fast entry
    }

    /// `dst = arr[key]` for an array and a whole number below its length,
    /// read by Ray code itself; anything else goes to the helper.
    fn elem(&mut self, func: &Func, dst: i64, arr: i64, key: i64, pc: usize) {
        let mut miss = Vec::new();
        self.fast_entry(arr, &mut miss);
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
        self.helper(get_elem as *const () as u64, func, [dst, arr, key], pc);
        self.here(done);
    }

    /// `dst = arr.length` for a real array, read by Ray code itself.
    fn length(&mut self, func: &Func, dst: i64, arr: i64, pc: usize) {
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
        self.helper(get_length as *const () as u64, func, [dst, arr, 0], pc);
        self.here(done);
    }

    /// `dst = name`, a global whose place the function has already found:
    /// read from the global object's values by Ray code itself.
    fn global(&mut self, func: &Func, dst: i64, name: i64, pc: usize) {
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
        self.helper(get_global as *const () as u64, func, [dst, name, 0], pc);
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
        pc: usize,
    ) {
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
        self.fast_entry(obj, &mut miss);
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
        } else {
            self.ic_dynamic(ic, get, set, &mut miss);
        }
        let done = self.forward(None);
        for m in miss {
            self.here(m);
        }
        match (get, set) {
            (Some(dst), _) => self.helper(get_prop as *const () as u64, func, [dst, obj, slot], pc),
            (_, Some(v)) => self.helper(set_prop as *const () as u64, func, [obj, v, slot], pc),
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

    /// Calls a property helper `f(vm, func, regs, x, y, z)`, then leaves
    /// to Glow at `pc` if it could not do the fast case.
    fn helper(&mut self, f: u64, func: &Func, [x, y, z]: [i64; 3], pc: usize) {
        self.rejoined = true;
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
        // 0: done. 1: Glow does it. 2: a call threw.
        self.bytes(&[0x85, 0xC0, 0x74, 14]); // test eax, eax; jz +14
        self.bytes(&[0x83, 0xF8, 0x01]); // cmp eax, 1
        self.jcc(0x84, Target::Exit(pc)); // je
        self.jmp(Target::Exit(THROW)); // the throw leaves this Ray code too
    }

    /// Hands bytecode offset `pc` back to Glow.
    fn exit(&mut self, pc: usize) {
        self.bytes(&[0x5B]); // pop rbx
        self.bytes(&[0xB8]);
        self.u32(pc as u32); // mov eax, pc
        self.bytes(&[0xC3]); // ret
    }

    /// Writes the exits and fills in every jump distance.
    fn finish(mut self) -> Vec<u8> {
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

/// `regs[dst] = regs[obj].name`, when the inline cache answers.
extern "sysv64" fn get_prop(
    vm: *mut Engine,
    f: *const Func,
    regs: *mut Value,
    dst: u32,
    obj: u32,
    slot: u32,
) -> u32 {
    let (vm, f) = unsafe { (&mut *vm, &*f) };
    let Some((i, off)) = vm.prop_site(f, slot as usize, unsafe { *regs.add(obj as usize) }) else {
        return 1;
    };
    unsafe { *regs.add(dst as usize) = vm.heap.obj(i).slots[off] };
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
    let Some((i, off)) = vm.prop_site(f, slot as usize, unsafe { *regs.add(obj as usize) }) else {
        return 1;
    };
    vm.heap.obj_mut(i).slots[off] = unsafe { *regs.add(v as usize) };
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
    let Some(x) = vm.array_get(a, k) else { return 1 };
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

/// `regs[dst] = regs[callee](...)` for a JavaScript function: see
/// `Engine::ray_call`. `x` packs the callee, the argument count and the
/// call site; `y` the first argument and the instruction's own offset.
extern "sysv64" fn call(
    vm: *mut Engine,
    f: *const Func,
    regs: *mut Value,
    dst: u32,
    x: u32,
    y: u32,
) -> u32 {
    let (callee, argc, site) = ((x & 0xFF) as usize, (x >> 8 & 0xFF) as usize, (x >> 16) as usize);
    let (args, pc) = ((y & 0xFF) as usize, (y >> 8) as usize);
    let next = pc + 1 + TABLE[Op::Call as usize].operands.iter().map(|o| o.size()).sum::<usize>();
    // The caller's own Ray code holds the call site.
    let sites = unsafe { (*f).ray.get() }.and_then(|r| r.as_ref());
    // SAFETY: `regs` are the calling function's registers (see above).
    unsafe {
        (*vm).ray_call(regs, dst as usize, callee, argc, args, pc, next, sites.map(|r| (r, site)))
    }
}

/// Finishes a direct call whose callee's Ray code stopped early (`code`
/// is where Glow continues it) or threw (`code` is `THROW`).
extern "sysv64" fn after_call(
    vm: *mut Engine,
    _: *const Func,
    regs: *mut Value,
    dst: u32,
    code: u32,
    next: u32,
) -> u32 {
    // SAFETY: as for `call`.
    unsafe { (*vm).ray_finish(regs, dst as usize, code as usize, next as usize) }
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
    let Some(n) = vm.array_length(unsafe { *regs.add(arr as usize) }) else { return 1 };
    unsafe { *regs.add(dst as usize) = n };
    0
}

/// Memory that can hold and run machine code.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod exec {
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
mod exec {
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
mod exec {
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
