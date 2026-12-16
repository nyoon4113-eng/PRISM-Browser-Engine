// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The instruction table: every bytecode instruction, described once.
//!
//! Each entry gives an instruction's name, its operands, whether it
//! records Rainbow typing colors, a short description, and what it does.
//! The [`instructions!`] macro turns this one table into:
//!
//! - the [`Op`] enum (one byte per opcode),
//! - [`TABLE`], which the compiler and disassembler read, and
//! - Glow, the interpreter loop itself.
//!
//! Ray blocks will later be generated from the same table, so every
//! light level agrees on what each instruction means.

use crate::engine::{Engine, St, Throw};
use crate::value::Value;

/// The kinds of operand an instruction can have, and their size in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operand {
    /// A register in the current function (1 byte).
    Reg,
    /// An index into a constant pool: numbers, names or functions (2 bytes).
    Idx,
    /// A Rainbow typing feedback slot (2 bytes).
    Fb,
    /// A jump distance in bytes from the start of the instruction (4 bytes).
    Jmp,
    /// A small count, like a number of arguments (1 byte).
    Count,
    /// A small signed number (1 byte).
    Small,
}

impl Operand {
    /// Size in bytes.
    pub fn size(self) -> usize {
        match self {
            Operand::Reg | Operand::Count | Operand::Small => 1,
            Operand::Idx | Operand::Fb => 2,
            Operand::Jmp => 4,
        }
    }
}

/// How many type colors an instruction records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feedback {
    /// None.
    Zero,
    /// One value's colors (and, for property access, its shape).
    One,
    /// Two values' colors, like both sides of `a + b`.
    Two,
}

/// One row of the instruction table.
pub struct OpInfo {
    pub name: &'static str,
    pub operands: &'static [Operand],
    pub feedback: Feedback,
    pub doc: &'static str,
}

/// Operand readers, one per operand kind. Names match the table.
#[allow(non_upper_case_globals)]
mod kinds {
    use super::Operand;
    pub const reg: Operand = Operand::Reg;
    pub const idx: Operand = Operand::Idx;
    pub const fb: Operand = Operand::Fb;
    pub const jmp: Operand = Operand::Jmp;
    pub const count: Operand = Operand::Count;
    pub const small: Operand = Operand::Small;
}
/// Glow reads each instruction as one window of this many bytes (no
/// instruction is longer), so every function's code ends with this many
/// spare zero bytes. `check` proves every instruction starts inside the
/// code, so the window read needs no bounds check.
pub const WINDOW: usize = 12;

/// The bytes of one instruction, read straight from the code (copying
/// them out first made the CPU wait on its own store).
#[derive(Clone, Copy)]
struct Window(*const u8);

impl Window {
    /// Byte `i` of the instruction, for `i < WINDOW`.
    #[inline(always)]
    fn byte(self, i: usize) -> u8 {
        debug_assert!(i < WINDOW);
        // SAFETY: a `Window` is only made in `glow`, at an instruction
        // start that `check` proved is at least WINDOW bytes before the
        // end of the code, and `i < WINDOW`. The code is kept alive by
        // the engine's list of functions while the instruction runs.
        unsafe { *self.0.add(i) }
    }
}

/// Operand readers, one per operand kind. `p` is a position in the window.
mod decode {
    use super::Window;
    #[inline(always)]
    pub fn reg(c: Window, p: &mut usize) -> usize {
        *p += 1;
        c.byte(*p - 1) as usize
    }
    pub use reg as count;
    #[inline(always)]
    pub fn small(c: Window, p: &mut usize) -> i8 {
        *p += 1;
        c.byte(*p - 1) as i8
    }
    #[inline(always)]
    pub fn idx(c: Window, p: &mut usize) -> usize {
        *p += 2;
        u16::from_le_bytes([c.byte(*p - 2), c.byte(*p - 1)]) as usize
    }
    pub use idx as fb;
    #[inline(always)]
    pub fn jmp(c: Window, p: &mut usize) -> isize {
        *p += 4;
        i32::from_le_bytes([c.byte(*p - 4), c.byte(*p - 3), c.byte(*p - 2), c.byte(*p - 1)])
            as isize
    }
}

/// Reads the instruction at `pc`: its opcode, its operands as numbers, and
/// where the next instruction starts. The disassembler and [`check`] use it.
pub fn read(code: &[u8], pc: usize) -> (usize, Vec<(Operand, i64)>, usize) {
    let op = code[pc] as usize;
    let mut at = pc + 1;
    let args = TABLE[op]
        .operands
        .iter()
        .map(|&kind| {
            let b = &code[at..];
            at += kind.size();
            let n = match kind {
                Operand::Reg | Operand::Count => b[0] as i64,
                Operand::Small => b[0] as i8 as i64,
                Operand::Idx | Operand::Fb => u16::from_le_bytes([b[0], b[1]]) as i64,
                Operand::Jmp => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64,
            };
            (kind, n)
        })
        .collect();
    (op, args, at)
}

/// Checks a compiled function before Glow may run it. Glow reads code and
/// registers without bounds checks, so this proves those reads stay inside:
/// every register operand is below `regs`, every feedback slot exists,
/// every jump and `catch` lands on an instruction start, and the last
/// instruction never falls through into the padding. A failure is a bug in
/// the compiler, so it panics.
pub fn check(f: &crate::compiler::Func) {
    let end = f.code.len() - WINDOW;
    let mut starts = vec![false; end + 1];
    let (mut pc, mut last, mut targets) = (0, 0, Vec::new());
    while pc < end {
        starts[pc] = true;
        let (op, args, next) = read(&f.code, pc);
        let mut count = 1; // A register after a count starts a list that long.
        for (kind, n) in args {
            match kind {
                Operand::Count => count = n,
                Operand::Reg => assert!(n + count <= f.regs as i64 || count == 0, "bad register"),
                Operand::Fb => assert!((n as usize) < f.slots.len(), "no such slot"),
                Operand::Jmp => targets.push(pc as i64 + n),
                _ => {}
            }
        }
        (last, pc) = (op, next);
    }
    let stops = [Op::Ret, Op::Jmp, Op::Throw, Op::ThrowError].map(|o| o as usize);
    assert!(pc == end && stops.contains(&last), "code runs off the end");
    targets.extend(f.handlers.iter().map(|h| h.target as i64));
    for t in targets {
        assert!((0..end as i64).contains(&t) && starts[t as usize], "bad jump target");
    }
}

/// A register in the current frame.
macro_rules! reg {
    ($vm:ident, $st:ident, $r:expr) => {
        // SAFETY: `check` proved that every register operand is below
        // `func.regs`, and the engine keeps `regs` at least `base +
        // func.regs` long for the running frame: calls grow it before a
        // frame starts, and it only shrinks after Glow has returned.
        *unsafe { $vm.regs.get_unchecked_mut($st.base + $r) }
    };
}
/// Unwraps a result; on an error, jumps to the nearest `catch` (or leaves
/// Glow when no handler is left in this run).
macro_rules! t {
    ($vm:ident, $st:ident, $e:expr) => {
        match $e {
            Ok(v) => v,
            // A copy, so `st` itself never leaves this function and can stay in CPU registers.
            Err(e) => match $vm.catch($st, e) {
                Ok(st) => {
                    $st = st;
                    continue;
                }
                Err(e) => return Err(e),
            },
        }
    };
}
/// `x` as a number: free when it already is one, else the full conversion.
macro_rules! num {
    ($vm:ident, $st:ident, $x:expr) => {
        if $x.is_num() { $x.as_num() } else { t!($vm, $st, $vm.to_number($x)) }
    };
}
/// A binary operator with a fast path for two numbers.
macro_rules! arith {
    ($vm:ident, $st:ident, $dst:ident, $a:ident, $b:ident, $fb:ident, |$x:ident, $y:ident| $fast:expr, $slow:ident) => {{
        let ($x, $y) = (reg!($vm, $st, $a), reg!($vm, $st, $b));
        reg!($vm, $st, $dst) = if $x.is_num() && $y.is_num() {
            let ($x, $y) = ($x.as_num(), $y.as_num());
            if $vm.feedback_on {
                $vm.note_nums(&$st.func, $fb, $x, $y);
            }
            $fast
        } else {
            $vm.note2(&$st.func, $fb, $x, $y);
            t!($vm, $st, $vm.$slow($x, $y))
        };
    }};
}
/// A compare-and-jump: jumps when `a <op> b` comes out as `$want`. It
/// records the same colors as the plain comparison and skips making a
/// boolean.
macro_rules! cmp_jump {
    ($vm:ident, $st:ident, $start:ident, $a:ident, $b:ident, $fb:ident, $off:ident, $want:expr, |$x:ident, $y:ident| $fast:expr, $slow:ident) => {{
        let ($x, $y) = (reg!($vm, $st, $a), reg!($vm, $st, $b));
        let c = if $x.is_num() && $y.is_num() {
            let ($x, $y) = ($x.as_num(), $y.as_num());
            if $vm.feedback_on {
                $vm.note_nums(&$st.func, $fb, $x, $y);
            }
            $fast
        } else {
            $vm.note2(&$st.func, $fb, $x, $y);
            t!($vm, $st, $vm.$slow($x, $y)) == Value::TRUE
        };
        if c == $want {
            $st.pc = $start;
            jump!($vm, $st, $off);
        }
    }};
}
/// Continues as Ray machine code from here, when the function has
/// settled and Ray can enter at this point. Once Ray has said no for a
/// function, this is one quick check.
macro_rules! ray_here {
    ($vm:ident, $st:ident) => {
        if $vm.ray_on && $st.func.warm.get() == 0 && !matches!($st.func.ray.get(), Some(None)) {
            match $vm.ray(&$st) {
                None => {}
                Some(crate::engine::RayExit::At(pc)) => $st.pc = pc,
                Some(crate::engine::RayExit::Return(v)) => {
                    if let Some(done) = $vm.ret_op(&mut $st, v) {
                        return Ok(done);
                    }
                }
                Some(crate::engine::RayExit::Throw(e)) => {
                    // A call inside Ray threw; Glow catches it after that call.
                    $st.pc = $vm.ray_pc;
                    t!($vm, $st, Err::<(), _>(e));
                }
            }
        }
    };
}
/// A jump: moves `pc`, and on a backward jump spends fuel and may collect garbage.
macro_rules! jump {
    ($vm:ident, $st:ident, $off:ident) => {{
        $st.pc = ($st.pc as isize + $off) as usize;
        if $off < 0 {
            t!($vm, $st, $vm.safepoint($st.at().top));
            $vm.warm_tick(&$st.func);
            // Hot code may continue as Ray machine code. Once Ray has
            // said no for a function, this is one quick check.
            ray_here!($vm, $st);
        }
    }};
}

macro_rules! instructions {
    ($vm:ident, $st:ident, $start:ident; $(
        $(#[doc = $doc:literal])+
        $name:ident ( $($arg:ident : $kind:ident),* ) $fbk:ident $body:block
    )*) => {
        /// Every opcode, in table order.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Op { $($name),* }
        /// The opcodes as plain bytes, so Glow can `match` on a byte.
        #[allow(non_upper_case_globals)]
        mod byte { $(pub const $name: u8 = super::Op::$name as u8;)* }

        /// The instruction table. Entry `n` describes opcode `n`.
        pub const TABLE: &[OpInfo] = &[$(OpInfo {
            name: stringify!($name),
            operands: &[$(kinds::$kind),*],
            feedback: Feedback::$fbk,
            doc: concat!($($doc),+),
        }),*];

        impl Engine {
            /// Glow: runs bytecode until the frame at depth `stop` returns.
            pub(crate) fn glow(&mut self, stop: usize) -> Result<Value, Throw> {
                let $vm = self;
                let mut $st = St::load($vm, stop);
                $vm.watch(&$st.func);
                loop {
                    if $vm.trail_full {
                        $vm.trail_step($st.func.id, $st.pc);
                    }
                    let $start = $st.pc;
                    $vm.cur_pc = $start;
                    // `pc` only ever holds instruction starts: the next
                    // instruction, a checked jump or `catch` target, or a saved
                    // return point. `check` proved each is at least WINDOW
                    // bytes before the end of the code, which `Window` needs.
                    // `wrapping_add` keeps making the pointer itself safe.
                    let w = Window($st.func.code.as_ptr().wrapping_add($start));
                    let mut p = 1;
                    match w.byte(0) {
                        $(byte::$name => {
                            $(let $arg = decode::$kind(w, &mut p);)*
                            $st.pc = $start + p;
                            $body
                        })*
                        _ => unreachable!("the compiler writes only known opcodes"),
                    }
                }
            }
        }
    };
}

instructions! { vm, st, start;
    /// Copy register `src` into `dst`.
    Mov(dst: reg, src: reg) Zero { reg!(vm, st, dst) = reg!(vm, st, src); }
    /// Load a number from the constant pool.
    LoadNum(dst: reg, k: idx) Zero { reg!(vm, st, dst) = Value::num(st.func.nums[k]); }
    /// Load a small whole number written in the instruction itself.
    LoadInt(dst: reg, n: small) Zero { reg!(vm, st, dst) = Value::num(n as f64); }
    /// Load a string from the constant pool.
    LoadStr(dst: reg, k: idx) Zero { reg!(vm, st, dst) = vm.heap.atom_value(st.func.atoms[k]); }
    /// Load `undefined`.
    LoadUndef(dst: reg) Zero { reg!(vm, st, dst) = Value::UNDEFINED; }
    /// Load `null`.
    LoadNull(dst: reg) Zero { reg!(vm, st, dst) = Value::NULL; }
    /// Load `true`.
    LoadTrue(dst: reg) Zero { reg!(vm, st, dst) = Value::TRUE; }
    /// Load `false`.
    LoadFalse(dst: reg) Zero { reg!(vm, st, dst) = Value::FALSE; }
    /// Mark a `let` or `const` as not yet set.
    LoadHole(dst: reg) Zero { reg!(vm, st, dst) = Value::HOLE; }
    /// Load `this`.
    LoadThis(dst: reg) Zero { reg!(vm, st, dst) = vm.this_value(); }
    /// Throw a ReferenceError if `r` is a `let` or `const` that is not set yet.
    CheckHole(r: reg, name: idx) Zero {
        if reg!(vm, st, r) == Value::HOLE {
            let n = vm.heap.atom_text(st.func.atoms[name]);
            t!(vm, st, Err::<(), _>(vm.error(crate::engine::ErrKind::Reference, &format!("cannot use '{n}' before it is set"))));
        }
    }
    /// Read a global variable; a missing one is a ReferenceError.
    GetGlobal(dst: reg, name: idx) Zero {
        reg!(vm, st, dst) = match vm.global_slot(&st.func, name) {
            Some(off) => vm.heap.obj(vm.global.as_obj().expect("global")).slots[off],
            None => t!(vm, st, vm.get_global(st.func.atoms[name], true)),
        };
    }
    /// Read a global variable; a missing one gives `undefined` (for `typeof`).
    GetGlobalSoft(dst: reg, name: idx) Zero { reg!(vm, st, dst) = t!(vm, st, vm.get_global(st.func.atoms[name], false)); }
    /// Write a global variable.
    SetGlobal(src: reg, name: idx) Zero {
        let v = reg!(vm, st, src);
        match vm.global_slot(&st.func, name) {
            Some(off) => vm.heap.obj_mut(vm.global.as_obj().expect("global")).slots[off] = v,
            None => vm.set_global_atom(st.func.atoms[name], v),
        }
    }
    /// Declare a global `var`: set it to `undefined` if it does not exist yet.
    DefGlobal(name: idx) Zero { vm.def_global(st.func.atoms[name]); }
    /// Open a new scope with `n` slots for captured variables.
    PushScope(n: count) Zero { vm.push_scope(n); }
    /// Close the innermost scope.
    PopScope() Zero { vm.pop_scope(); }
    /// Replace the innermost scope with a fresh copy (each loop turn gets its own `let`).
    CopyScope() Zero { vm.copy_scope(); }
    /// Read slot `i` of the scope `depth` steps out.
    GetSlot(dst: reg, depth: count, i: count) Zero { reg!(vm, st, dst) = vm.slot(depth, i); }
    /// Write slot `i` of the scope `depth` steps out.
    SetSlot(src: reg, depth: count, i: count) Zero { let v = reg!(vm, st, src); vm.set_slot(depth, i, v); }
    /// Save the current scope in a register (at the start of a `try`).
    GetEnv(dst: reg) Zero { reg!(vm, st, dst) = vm.frames.last().expect("frame").env; }
    /// Restore the current scope from a register (in a `catch` or `finally`).
    SetEnv(src: reg) Zero { let v = reg!(vm, st, src); vm.frames.last_mut().expect("frame").env = v; }
    /// `dst = a + b` (numbers add, strings join).
    Add(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num(x + y), add_slow) }
    /// `dst = a - b`.
    Sub(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num(x - y), sub_slow) }
    /// `dst = a * b`.
    Mul(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num(x * y), mul_slow) }
    /// `dst = a / b`.
    Div(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num(x / y), div_slow) }
    /// `dst = a % b`.
    Mod(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num(x % y), mod_slow) }
    /// `dst = a ** b`.
    Exp(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num(crate::convert::pow(x, y)), exp_slow) }
    /// `dst = a & b`.
    BitAnd(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num((crate::convert::to_i32(x) & crate::convert::to_i32(y)) as f64), and_slow) }
    /// `dst = a | b`.
    BitOr(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num((crate::convert::to_i32(x) | crate::convert::to_i32(y)) as f64), or_slow) }
    /// `dst = a ^ b`.
    BitXor(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num((crate::convert::to_i32(x) ^ crate::convert::to_i32(y)) as f64), xor_slow) }
    /// `dst = a << b`.
    Shl(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num(crate::convert::to_i32(x).wrapping_shl(crate::convert::to_i32(y) as u32) as f64), shl_slow) }
    /// `dst = a >> b`.
    Shr(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num(crate::convert::to_i32(x).wrapping_shr(crate::convert::to_i32(y) as u32) as f64), shr_slow) }
    /// `dst = a >>> b`.
    UShr(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num((crate::convert::to_i32(x) as u32).wrapping_shr(crate::convert::to_i32(y) as u32) as f64), ushr_slow) }
    /// `dst = a == b` (loose equality).
    Eq(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::bool(x == y), loose_eq) }
    /// `dst = a != b`.
    Ne(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::bool(x != y), loose_ne) }
    /// `dst = a === b`.
    StrictEq(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::bool(x == y), strict_eq) }
    /// `dst = a !== b`.
    StrictNe(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::bool(x != y), strict_ne) }
    /// `dst = a < b`.
    Lt(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::bool(x < y), lt_slow) }
    /// `dst = a <= b`.
    Le(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::bool(x <= y), le_slow) }
    /// `dst = a > b`.
    Gt(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::bool(x > y), gt_slow) }
    /// `dst = a >= b`.
    Ge(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::bool(x >= y), ge_slow) }
    /// `dst = a instanceof b`.
    InstanceOf(dst: reg, a: reg, b: reg) Zero {
        let (a, b) = (reg!(vm, st, a), reg!(vm, st, b));
        reg!(vm, st, dst) = t!(vm, st, vm.instance_of(a, b));
    }
    /// `dst = key in obj`.
    In(dst: reg, key: reg, obj: reg) Zero {
        let (k, o) = (reg!(vm, st, key), reg!(vm, st, obj));
        reg!(vm, st, dst) = t!(vm, st, vm.has_property(o, k));
    }
    /// `dst = -a`.
    Neg(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = Value::num(-num!(vm, st, x)); }
    /// `dst = +a`: turn `a` into a number.
    Plus(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = Value::num(t!(vm, st, vm.to_number(x))); }
    /// `dst = a + 1`, after turning `a` into a number.
    Inc(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = Value::num(num!(vm, st, x) + 1.0); }
    /// `dst = a - 1`, after turning `a` into a number.
    Dec(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = Value::num(num!(vm, st, x) - 1.0); }
    /// `dst = ~a`.
    BitNot(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = Value::num(!crate::convert::to_i32(t!(vm, st, vm.to_number(x))) as f64); }
    /// `dst = !a`.
    Not(dst: reg, a: reg) Zero { let x = reg!(vm, st, a); reg!(vm, st, dst) = Value::bool(!vm.truthy(x)); }
    /// `dst = typeof a`.
    Typeof(dst: reg, a: reg) Zero { let x = reg!(vm, st, a); reg!(vm, st, dst) = vm.type_of(x); }
    /// Turn `a` into a string (for template literals).
    ToStr(dst: reg, a: reg) Zero { let x = reg!(vm, st, a); reg!(vm, st, dst) = t!(vm, st, vm.to_string_value(x)); }
    /// Jump by `off` bytes.
    Jmp(off: jmp) Zero { st.pc = start; jump!(vm, st, off); }
    /// Jump if `c` is truthy.
    JmpTrue(c: reg, off: jmp) Zero { let x = reg!(vm, st, c); if vm.truthy(x) { st.pc = start; jump!(vm, st, off); } }
    /// Jump if `c` is falsy.
    JmpFalse(c: reg, off: jmp) Zero { let x = reg!(vm, st, c); if !vm.truthy(x) { st.pc = start; jump!(vm, st, off); } }
    /// Jump if `a < b`.
    JmpLt(a: reg, b: reg, f: fb, off: jmp) Two { cmp_jump!(vm, st, start, a, b, f, off, true, |x, y| x < y, lt_slow) }
    /// Jump unless `a < b`.
    JmpNotLt(a: reg, b: reg, f: fb, off: jmp) Two { cmp_jump!(vm, st, start, a, b, f, off, false, |x, y| x < y, lt_slow) }
    /// Jump if `a <= b`.
    JmpLe(a: reg, b: reg, f: fb, off: jmp) Two { cmp_jump!(vm, st, start, a, b, f, off, true, |x, y| x <= y, le_slow) }
    /// Jump unless `a <= b`.
    JmpNotLe(a: reg, b: reg, f: fb, off: jmp) Two { cmp_jump!(vm, st, start, a, b, f, off, false, |x, y| x <= y, le_slow) }
    /// Jump if `a > b`.
    JmpGt(a: reg, b: reg, f: fb, off: jmp) Two { cmp_jump!(vm, st, start, a, b, f, off, true, |x, y| x > y, gt_slow) }
    /// Jump unless `a > b`.
    JmpNotGt(a: reg, b: reg, f: fb, off: jmp) Two { cmp_jump!(vm, st, start, a, b, f, off, false, |x, y| x > y, gt_slow) }
    /// Jump if `a >= b`.
    JmpGe(a: reg, b: reg, f: fb, off: jmp) Two { cmp_jump!(vm, st, start, a, b, f, off, true, |x, y| x >= y, ge_slow) }
    /// Jump unless `a >= b`.
    JmpNotGe(a: reg, b: reg, f: fb, off: jmp) Two { cmp_jump!(vm, st, start, a, b, f, off, false, |x, y| x >= y, ge_slow) }
    /// `a += 1`, then jump back if `a < b`: the bottom of a counting loop
    /// like `for (let i = 0; i < n; i++)`, in one instruction. Records the
    /// colors of the new `a` and of `b`.
    IncJmpLt(a: reg, b: reg, f: fb, off: jmp) Two {
        let x = reg!(vm, st, a);
        reg!(vm, st, a) = Value::num(num!(vm, st, x) + 1.0);
        cmp_jump!(vm, st, start, a, b, f, off, true, |x, y| x < y, lt_slow)
    }
    /// Jump if `c` is neither `null` nor `undefined` (for `??`).
    JmpNotNullish(c: reg, off: jmp) Zero { if !reg!(vm, st, c).is_nullish() { st.pc = start; jump!(vm, st, off); } }
    /// Make an empty object.
    NewObject(dst: reg) Zero { reg!(vm, st, dst) = vm.new_object(); }
    /// Make an empty array.
    NewArray(dst: reg) Zero { reg!(vm, st, dst) = vm.new_array(Vec::new()); }
    /// Add `v` to the end of the new array `arr` (for array literals).
    Push(arr: reg, v: reg) Zero { let (a, v) = (reg!(vm, st, arr), reg!(vm, st, v)); vm.literal_push(a, v); }
    /// `dst = obj.name`.
    GetProp(dst: reg, obj: reg, name: idx, f: fb) One {
        let o = reg!(vm, st, obj);
        reg!(vm, st, dst) = match vm.prop_site(&st.func, f, o) {
            Some((i, off)) => vm.heap.obj(i).slots[off],
            None if st.func.atoms[name] == crate::heap::A_LENGTH && vm.array_length(o).is_some() => {
                vm.array_length(o).expect("an array")
            }
            None => {
                let v = t!(vm, st, vm.get_named(o, st.func.atoms[name]));
                vm.ic_fill(&st.func, f, o, st.func.atoms[name]);
                v
            }
        };
    }
    /// `obj.name = v`.
    SetProp(obj: reg, name: idx, v: reg, f: fb) One {
        let (o, v) = (reg!(vm, st, obj), reg!(vm, st, v));
        match vm.prop_site(&st.func, f, o) {
            Some((i, off)) => vm.heap.obj_mut(i).slots[off] = v,
            None => {
                t!(vm, st, vm.set_named(o, st.func.atoms[name], v));
                vm.ic_fill(&st.func, f, o, st.func.atoms[name]);
            }
        }
    }
    /// Define `obj.name = v` in an object literal.
    InitProp(obj: reg, name: idx, v: reg) Zero {
        let (o, v) = (reg!(vm, st, obj), reg!(vm, st, v));
        t!(vm, st, vm.set_named(o, st.func.atoms[name], v));
    }
    /// `dst = obj[key]`.
    GetElem(dst: reg, obj: reg, key: reg, f: fb) Two {
        let (o, k) = (reg!(vm, st, obj), reg!(vm, st, key));
        if vm.feedback_on { vm.note2(&st.func, f, o, k); }
        reg!(vm, st, dst) = match vm.array_get(o, k) {
            Some(x) => x,
            None => t!(vm, st, vm.get_elem(o, k)),
        };
    }
    /// `obj[key] = v`.
    SetElem(obj: reg, key: reg, v: reg, f: fb) Two {
        let (o, k, v) = (reg!(vm, st, obj), reg!(vm, st, key), reg!(vm, st, v));
        if vm.feedback_on { vm.note2(&st.func, f, o, k); }
        t!(vm, st, vm.set_elem(o, k, v));
    }
    /// `dst = f(args...)`, with `argc` arguments in registers from `args`.
    Call(dst: reg, func: reg, argc: count, args: reg, f: fb) One {
        let callee = reg!(vm, st, func);
        vm.note1(&st.func, f, callee);
        if let Some((func, base)) = t!(vm, st, vm.call_op(st.at(), dst, callee, Value::UNDEFINED, argc, args, false)) {
            st.enter(func, base);
            ray_here!(vm, st);
        }
    }
    /// `dst = this_.f(args...)`: a call with a `this` value.
    CallMethod(dst: reg, func: reg, this: reg, argc: count, args: reg, f: fb) One {
        let (callee, this) = (reg!(vm, st, func), reg!(vm, st, this));
        vm.note1(&st.func, f, callee);
        if let Some((func, base)) = t!(vm, st, vm.call_op(st.at(), dst, callee, this, argc, args, false)) {
            st.enter(func, base);
        }
    }
    /// `dst = new f(args...)`.
    New(dst: reg, func: reg, argc: count, args: reg, f: fb) One {
        let callee = reg!(vm, st, func);
        vm.note1(&st.func, f, callee);
        if let Some((func, base)) = t!(vm, st, vm.call_op(st.at(), dst, callee, Value::UNDEFINED, argc, args, true)) {
            st.enter(func, base);
        }
    }
    /// Return `v` from the current function.
    Ret(v: reg) Zero {
        let v = reg!(vm, st, v);
        if let Some(done) = vm.ret_op(&mut st, v) {
            return Ok(done);
        }
    }
    /// Make a closure from inner function `k`, closing over the current scope.
    Closure(dst: reg, k: idx) Zero { reg!(vm, st, dst) = vm.closure(st.func.funcs[k].clone()); }
    /// Throw `v`.
    Throw(v: reg) Zero { let v = reg!(vm, st, v); t!(vm, st, Err::<(), _>(Throw::Value(v))); }
    /// Throw a new error of type `kind` (see `ErrKind`) with message `msg`.
    ThrowError(kind: count, msg: idx) Zero {
        let m = vm.heap.atom_text(st.func.atoms[msg]);
        t!(vm, st, Err::<(), _>(vm.error(crate::engine::ErrKind::ALL[kind], &m)));
    }
}
