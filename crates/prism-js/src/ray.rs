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
//! jumps and number comparisons. It is only built for x86-64 Linux; on
//! other systems Glow runs everything.

use crate::compiler::Func;
use crate::engine::Engine;
use crate::ops::{Op, Operand, TABLE, WINDOW, read};
use crate::value::Value;

/// What Ray code returns when a call inside it threw (see
/// `Engine::ray_call`).
pub const THROW: usize = u32::MAX as usize;

/// Machine code for one function, and where Glow may enter it.
pub struct Ray {
    code: exec::Code,
    /// Loop tops (bytecode offsets) whose whole loop Ray knows.
    entries: Vec<u32>,
}

impl std::fmt::Debug for Ray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ray(entries {:?})", self.entries)
    }
}

impl Ray {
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
            let f: extern "C" fn(*mut Value, *mut u64, u32, *mut Engine) -> u32 =
                std::mem::transmute(self.code.ptr());
            f(regs, fuel, pc as u32, vm) as usize
        }
    }
}

/// Builds Ray code for `func`, or `None` when it has no loop Ray knows
/// completely (then entering Ray would only cost time) or the system is
/// not supported.
pub fn compile(func: &Func) -> Option<Ray> {
    if !cfg!(all(target_arch = "x86_64", target_os = "linux")) {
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
    let mut a = Asm::default();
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
    for i in &insts {
        a.label(i.pc);
        a.inst(func, i);
    }
    exec::Code::new(&a.finish()).map(|code| Ray { code, entries })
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
}

/// A tiny x86-64 assembler: exactly the instructions Ray writes.
/// Registers: rdi = the frame's registers, rsi = &fuel, r8 = the
/// first non-number, rax/rcx = values, xmm0/xmm1 = numbers.
#[derive(Default)]
struct Asm {
    out: Vec<u8>,
    /// Machine code offset of each bytecode instruction.
    labels: std::collections::HashMap<usize, usize>,
    /// rel32 fields to fill in, and where they jump.
    fixups: Vec<(usize, Target)>,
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
        self.fixups.push((self.out.len(), t));
        self.u32(0);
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
        self.bytes(&[0x48, 0x8B]);
        self.slot(x, r); // mov rax/rcx, [rdi + 8r]
        self.bytes(&[0x4C, 0x39, 0xC0 | x]); // cmp rax/rcx, r8
        self.jcc(0x83, Target::Exit(pc)); // jae: not a number
        self.bytes(&[0x66, 0x48, 0x0F, 0x6E, 0xC0 | x << 3 | x]); // movq xmm0/xmm1, rax/rcx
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
                self.helper(get_length as *const () as u64, func, [a[0], a[1], 0], pc)
            }
            GetProp => self.helper(get_prop as *const () as u64, func, [a[0], a[1], a[3]], pc),
            SetProp => self.helper(set_prop as *const () as u64, func, [a[0], a[2], a[3]], pc),
            GetElem => self.helper(get_elem as *const () as u64, func, [a[0], a[1], a[2]], pc),
            GetGlobal => self.helper(get_global as *const () as u64, func, [a[0], a[1], 0], pc),
            // dst, callee | argc << 8, args | pc << 8
            Call => self.helper(
                call as *const () as u64,
                func,
                [a[0], a[1] | a[2] << 8, a[3] | (pc as i64) << 8],
                pc,
            ),
            // Ray stops at `Ret`; Glow (or the Ray call that got here) returns.
            Ret => self.exit(pc),
            // Anything else: Glow runs it.
            _ => self.exit(pc),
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
                Target::Exit(_) => unreachable!("exits were placed above"),
            };
            let rel = dest as i64 - (at as i64 + 4);
            self.out[at..at + 4].copy_from_slice(&(rel as i32).to_le_bytes());
        }
        self.out
    }
}

// The fast cases of property instructions, called from Ray code with
// (engine, function, registers, operands). Each returns 0 when done, or 1
// when Glow must run the instruction; then nothing has changed.
//
// SAFETY (all four): Ray code calls these only from `Ray::run`, whose
// caller vouches that `vm` is valid and unused during the call; `func` is
// the function whose Ray code this is (alive, since it owns that code);
// `regs` are its `func.regs` registers, and every operand is a register
// below `func.regs` (proved by `check`) or a feedback slot it owns.

/// `regs[dst] = regs[obj].name`, when the inline cache answers.
extern "C" fn get_prop(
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
extern "C" fn set_prop(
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
extern "C" fn get_elem(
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
extern "C" fn get_global(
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
/// `Engine::ray_call`. `x` packs the callee and the argument count, `y`
/// the first argument and the instruction's own offset.
extern "C" fn call(
    vm: *mut Engine,
    _: *const Func,
    regs: *mut Value,
    dst: u32,
    x: u32,
    y: u32,
) -> u32 {
    let (callee, argc, args, pc) =
        ((x & 0xFF) as usize, (x >> 8) as usize, (y & 0xFF) as usize, (y >> 8) as usize);
    let next = pc + 1 + TABLE[Op::Call as usize].operands.iter().map(|o| o.size()).sum::<usize>();
    // SAFETY: `regs` are the calling function's registers (see above).
    unsafe { (*vm).ray_call(regs, dst as usize, callee, argc, args, pc, next) }
}

/// `regs[dst] = regs[arr].length` for a real array.
extern "C" fn get_length(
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

/// Other systems: no Ray code yet, so Glow runs everything.
#[cfg(not(all(target_arch = "x86_64", target_os = "linux")))]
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
