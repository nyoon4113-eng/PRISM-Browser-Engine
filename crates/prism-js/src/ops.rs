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
    /// A count that may be larger, like a scope's slots (2 bytes).
    Wide,
    /// A small signed number (1 byte).
    Small,
}

impl Operand {
    /// Size in bytes.
    pub fn size(self) -> usize {
        match self {
            Operand::Reg | Operand::Count | Operand::Small => 1,
            Operand::Idx | Operand::Fb | Operand::Wide => 2,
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
    pub const wide: Operand = Operand::Wide;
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
    pub use {idx as fb, idx as wide};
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
                Operand::Idx | Operand::Fb | Operand::Wide => {
                    u16::from_le_bytes([b[0], b[1]]) as i64
                }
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
            // One instruction for Ray: who called it catches.
            Err(e) if ONE => {
                $vm.ray_pc = $st.pc;
                return Err(e);
            }
            Err(e) => match $vm.catch($st, e) {
                Ok(crate::engine::Caught::At(st)) => {
                    $st = st;
                    continue;
                }
                Ok(crate::engine::Caught::Done(v)) => return Ok(v),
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
/// Goes where a call came to: on to its result, or into its frame.
macro_rules! go {
    ($vm:ident, $st:ident, $dst:ident, $e:expr) => {
        match t!($vm, $st, $e) {
            crate::engine::Go::Done(v) => {
                reg!($vm, $st, $dst) = v;
                ray_here!($vm, $st);
            }
            crate::engine::Go::Enter(func, base) => {
                $st.enter(func, base);
                $st.pc = $vm.frames.last().expect("the call").pc;
                ray_here!($vm, $st);
            }
            crate::engine::Go::EnterThrow(e) => {
                $st.resume($vm);
                t!($vm, $st, Err::<(), _>(e));
            }
        }
    };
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
        while !ONE
            && $vm.ray_on
            && $st.func.warm.get() == 0
            && !matches!($st.func.ray.get(), Some(None))
        {
            match $vm.ray(&$st) {
                None => break,
                Some(crate::engine::RayExit::At(pc)) => {
                    $st.pc = pc;
                    break;
                }
                Some(crate::engine::RayExit::Deep) => {
                    $st.resume($vm);
                    $vm.watch(&$st.func);
                    if let Some(e) = $vm.take_pending() {
                        t!($vm, $st, Err::<(), _>(e));
                    }
                    break;
                }
                // Its caller may go on in Ray too.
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
                self.shine::<false>(stop, 0)
            }

            /// Runs the one instruction at `pc` of the innermost frame, for
            /// Ray, and leaves in `ray_pc` where to go on (after a throw too).
            /// Not for one that starts or ends a frame.
            pub(crate) fn glow_one(&mut self, pc: usize) -> Result<Value, Throw> {
                self.shine::<true>(usize::MAX, pc)
            }

            fn shine<const ONE: bool>(&mut self, stop: usize, pc: usize) -> Result<Value, Throw> {
                let $vm = self;
                let mut $st = St::load($vm, stop);
                let mut done = false;
                if ONE {
                    $st.pc = pc;
                } else {
                    $vm.watch(&$st.func);
                    if let Some(e) = $vm.take_pending() {
                        match $vm.catch($st, e)? {
                            crate::engine::Caught::At(st) => $st = st,
                            crate::engine::Caught::Done(v) => return Ok(v),
                        }
                    }
                }
                loop {
                    if ONE {
                        if done {
                            $vm.ray_pc = $st.pc;
                            return Ok(Value::UNDEFINED);
                        }
                        done = true;
                    }
                    if $vm.trail_full {
                        $vm.trail_step($vm.script_id(&$st.func), $st.pc);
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
    /// Load `this`; null and undefined become the global object.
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
            None => t!(vm, st, vm.set_global_atom(st.func.atoms[name], v)),
        }
    }
    /// Declare a global `var`: set it to `undefined` if it does not exist yet.
    DefGlobal(name: idx) Zero { vm.def_global(st.func.atoms[name]); }
    /// Let other scripts find slot `i` of the innermost scope as `name`: a
    /// `let` or class of the script itself, or with `fixed` a `const`.
    Share(name: idx, i: wide, fixed: count) Zero { t!(vm, st, vm.share(st.func.atoms[name], i, fixed != 0)); }
    /// Open a new scope with `n` slots for captured variables.
    PushScope(n: wide) Zero { vm.push_scope(n); }
    /// Close the innermost scope.
    PopScope() Zero { vm.pop_scope(); }
    /// Replace the innermost scope with a fresh copy (each loop turn gets its own `let`).
    CopyScope() Zero { vm.copy_scope(); }
    /// Read slot `i` of the scope `depth` steps out.
    GetSlot(dst: reg, depth: count, i: wide) Zero { reg!(vm, st, dst) = vm.slot(depth, i); }
    /// Write slot `i` of the scope `depth` steps out.
    SetSlot(src: reg, depth: count, i: wide) Zero { let v = reg!(vm, st, src); vm.set_slot(depth, i, v); }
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
    Neg(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = if x.is_num() { Value::num(-x.as_num()) } else { t!(vm, st, vm.one_sided(x, '-')) }; }
    /// `dst = +a`: turn `a` into a number.
    Plus(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = Value::num(t!(vm, st, vm.to_number(x))); }
    /// `dst = a + 1`, after turning `a` into a number.
    Inc(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = if x.is_num() { Value::num(x.as_num() + 1.0) } else { t!(vm, st, vm.one_sided(x, 'i')) }; }
    /// `dst = a - 1`, after turning `a` into a number.
    Dec(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = if x.is_num() { Value::num(x.as_num() - 1.0) } else { t!(vm, st, vm.one_sided(x, 'd')) }; }
    /// `dst = ~a`.
    BitNot(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st.func, f, x); reg!(vm, st, dst) = if x.is_num() { Value::num(!crate::convert::to_i32(x.as_num()) as f64) } else { t!(vm, st, vm.one_sided(x, '~')) }; }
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
            None if let Some((v, false)) = o.as_obj().and_then(|i| vm.stub(i, st.func.atoms[name])) => v,
            None => match vm.far(&st.func, f, o) {
                Some((v, false)) => v,
                Some((getter, true)) => t!(vm, st, vm.run_getter(getter, o)),
                None => {
                    let v = t!(vm, st, vm.get_named(o, st.func.atoms[name]));
                    vm.ic_fill(&st.func, f, o, st.func.atoms[name]);
                    v
                }
            },
        };
    }
    /// `obj.name = v`.
    SetProp(obj: reg, name: idx, v: reg, f: fb) One {
        let (o, v) = (reg!(vm, st, obj), reg!(vm, st, v));
        match vm.prop_site(&st.func, f, o) {
            Some((i, off)) => vm.heap.obj_mut(i).slots[off] = v,
            None if vm.add_known(&st.func, f, o, v) => {}
            None if let Some((i, off)) = o.as_obj().and_then(|i| Some((i, vm.stub_own(i, st.func.atoms[name])?))) => {
                vm.heap.obj_mut(i).slots[off] = v;
            }
            None => {
                let was = o.as_obj().map(|i| vm.heap.obj(i).shape);
                t!(vm, st, vm.set_op(o, st.func.atoms[name], v, st.func.strict));
                vm.ic_fill(&st.func, f, o, st.func.atoms[name]);
                if let Some(shape) = was {
                    vm.note_added(&st.func, f, o, shape, st.func.atoms[name]);
                }
            }
        }
    }
    /// Define `obj.name = v` in an object literal.
    InitProp(obj: reg, name: idx, v: reg) Zero {
        let (o, v) = (reg!(vm, st, obj), reg!(vm, st, v));
        vm.init_prop(o, st.func.atoms[name], v);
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
        go!(vm, st, dst, vm.call_op(st.at(), dst, callee, Value::UNDEFINED, argc, args, false))
    }
    /// `dst = this_.f(args...)`: a call with a `this` value.
    CallMethod(dst: reg, func: reg, this: reg, argc: count, args: reg, f: fb) One {
        let (callee, this) = (reg!(vm, st, func), reg!(vm, st, this));
        vm.note1(&st.func, f, callee);
        go!(vm, st, dst, vm.call_op(st.at(), dst, callee, this, argc, args, false))
    }
    /// `dst = new f(args...)`.
    New(dst: reg, func: reg, argc: count, args: reg, f: fb) One {
        let callee = reg!(vm, st, func);
        vm.note1(&st.func, f, callee);
        go!(vm, st, dst, vm.call_op(st.at(), dst, callee, Value::UNDEFINED, argc, args, true))
    }
    /// Return `v` from the current function.
    Ret(v: reg) Zero {
        let v = reg!(vm, st, v);
        if let Some(done) = vm.ret_op(&mut st, v) {
            return Ok(done);
        }
        ray_here!(vm, st);
    }
    /// Make a closure from inner function `k`, closing over the current scope.
    Closure(dst: reg, k: idx) Zero { reg!(vm, st, dst) = vm.closure(st.func.funcs[k].awake().clone()); }
    /// Throw `v`.
    Throw(v: reg) Zero { let v = reg!(vm, st, v); t!(vm, st, Err::<(), _>(Throw::Value(v))); }
    /// Throw a new error of type `kind` (see `ErrKind`) with message `msg`.
    ThrowError(kind: count, msg: idx) Zero {
        let m = vm.heap.atom_text(st.func.atoms[msg]);
        t!(vm, st, Err::<(), _>(vm.error(crate::engine::ErrKind::ALL[kind], &m)));
    }
    /// Load `this` as it was given.
    LoadSelf(dst: reg) Zero { reg!(vm, st, dst) = vm.frames.last().expect("frame").this; }
    /// Load `new.target`.
    NewTarget(dst: reg) Zero { reg!(vm, st, dst) = vm.frames.last().expect("frame").new_target; }
    /// Load a BigInt, written as its digits.
    LoadBig(dst: reg, digits: idx) Zero {
        let text = vm.heap.atom_text(st.func.atoms[digits]);
        reg!(vm, st, dst) = vm.big_literal(&text);
    }
    /// Make a regular expression from its pattern and flags.
    LoadRegex(dst: reg, body: idx, flags: idx) Zero {
        let (body, flags) = (vm.heap.atom_text(st.func.atoms[body]), vm.heap.atom_text(st.func.atoms[flags]));
        reg!(vm, st, dst) = t!(vm, st, vm.new_regex(&body, &flags));
    }
    /// Jump if `c` is an object.
    JmpObj(c: reg, off: jmp) Zero { if reg!(vm, st, c).is_obj() { st.pc = start; jump!(vm, st, off); } }
    /// Jump unless `c` is `undefined`.
    JmpDefined(c: reg, off: jmp) Zero { if reg!(vm, st, c) != Value::UNDEFINED { st.pc = start; jump!(vm, st, off); } }
    /// Jump if `c` is `null` or `undefined` (for `?.`).
    JmpNullish(c: reg, off: jmp) Zero { if reg!(vm, st, c).is_nullish() { st.pc = start; jump!(vm, st, off); } }
    /// The arguments in `all` from the `n`th on, as an array.
    RestArgs(dst: reg, all: reg, n: count) Zero {
        let all = reg!(vm, st, all);
        reg!(vm, st, dst) = vm.rest_args(all, n);
    }
    /// Throw a TypeError if `v` is `null` or `undefined`, which cannot be taken apart.
    NeedObject(v: reg) Zero { let v = reg!(vm, st, v); t!(vm, st, vm.need_object(v)); }
    /// Turn `a` into a property key.
    ToKey(dst: reg, a: reg) Zero {
        let k = reg!(vm, st, a);
        let k = if k.is_num() { k } else { let a = t!(vm, st, vm.key_atom(k)); vm.heap.key_value(a) };
        reg!(vm, st, dst) = k;
    }
    /// Set the prototype of the new object `obj` (`{ __proto__: v }`).
    SetProto(obj: reg, name: idx, v: reg) Zero {
        let _ = name;
        let (o, v) = (reg!(vm, st, obj), reg!(vm, st, v));
        if v.is_obj() || v == Value::NULL {
            vm.heap.set_proto(o.as_obj().expect("object"), v);
        }
    }
    /// Define a member: a value, getter or setter, seen by `for-in` or not.
    Define(obj: reg, key: reg, v: reg, how: count) Zero {
        let (o, k, v) = (reg!(vm, st, obj), reg!(vm, st, key), reg!(vm, st, v));
        t!(vm, st, vm.define_op(o, k, v, how));
    }
    /// Copy the own properties of `from` to `obj` (`{ ...from }`).
    CopyProps(obj: reg, from: reg) Zero {
        let (o, from) = (reg!(vm, st, obj), reg!(vm, st, from));
        t!(vm, st, vm.copy_props(o, from, &[]));
    }
    /// `from` without the keys in the array `taken` (`{ a, ...dst } = from`).
    RestProps(dst: reg, from: reg, taken: reg) Zero {
        let (from, taken) = (reg!(vm, st, from), reg!(vm, st, taken));
        reg!(vm, st, dst) = t!(vm, st, vm.rest_props(from, taken));
    }
    /// `dst = delete obj[key]`.
    Delete(dst: reg, obj: reg, key: reg) Zero {
        let (o, k) = (reg!(vm, st, obj), reg!(vm, st, key));
        reg!(vm, st, dst) = t!(vm, st, vm.delete_op(o, k, st.func.strict));
    }
    /// Add everything `v` holds to the end of the array `arr` (`[...v]`).
    PushAll(arr: reg, v: reg) Zero {
        let (a, v) = (reg!(vm, st, arr), reg!(vm, st, v));
        t!(vm, st, vm.push_all(a, v));
    }
    /// Start to walk what `v` holds: 0 its values, 1 its names, 2 values to wait for.
    GetIter(dst: reg, v: reg, how: count) Zero {
        let v = reg!(vm, st, v);
        reg!(vm, st, dst) = t!(vm, st, vm.get_iter(v, how));
    }
    /// The next value of a walk, or jump at its end.
    IterNext(dst: reg, it: reg, off: jmp) Zero {
        let it = reg!(vm, st, it);
        match t!(vm, st, vm.iter_next(it)) {
            Some(v) => reg!(vm, st, dst) = v,
            None => { st.pc = start; jump!(vm, st, off); }
        }
    }
    /// The next value of a walk, or `undefined` past its end.
    IterTake(dst: reg, it: reg) Zero {
        let it = reg!(vm, st, it);
        reg!(vm, st, dst) = t!(vm, st, vm.iter_next(it)).unwrap_or(Value::UNDEFINED);
    }
    /// End a walk early. If `why` holds 1 an error is on its way, and a new one is not heard of.
    IterClose(it: reg, why: reg) Zero {
        let (it, why) = (reg!(vm, st, it), reg!(vm, st, why));
        t!(vm, st, vm.iter_close(it, why == Value::num(1.0)));
    }
    /// Send `v` on to the inner iterator of a `yield*`: `how` 0 as a value, 1 as a return, 2 as a throw.
    Delegate(dst: reg, it: reg, v: reg, how: count) Zero {
        let (it, v) = (reg!(vm, st, it), reg!(vm, st, v));
        reg!(vm, st, dst) = t!(vm, st, vm.delegate_op(it, v, Value::num(how as f64)));
    }
    /// The same, with `how` in a register.
    DelegateBy(dst: reg, it: reg, v: reg, how: reg) Zero {
        let (it, v, how) = (reg!(vm, st, it), reg!(vm, st, v), reg!(vm, st, how));
        reg!(vm, st, dst) = t!(vm, st, vm.delegate_op(it, v, how));
    }
    /// `dst = f(...list)`, with `this`.
    CallSpread(dst: reg, func: reg, this: reg, list: reg) Zero {
        let (f, this, list) = (reg!(vm, st, func), reg!(vm, st, this), reg!(vm, st, list));
        go!(vm, st, dst, vm.call_spread(st.at(), dst, f, this, list, false))
    }
    /// `dst = new f(...list)`.
    NewSpread(dst: reg, func: reg, list: reg) Zero {
        let (f, list) = (reg!(vm, st, func), reg!(vm, st, list));
        go!(vm, st, dst, vm.call_spread(st.at(), dst, f, Value::UNDEFINED, list, true))
    }
    /// `dst = super(...list)`: the object, made by the class's parent.
    SuperCall(dst: reg, class: reg, list: reg, new: reg) Zero {
        let (class, list, new) = (reg!(vm, st, class), reg!(vm, st, list), reg!(vm, st, new));
        go!(vm, st, dst, vm.super_call(st.at(), dst, class, list, new))
    }
    /// `dst = super[key]`, looked for above `home`.
    SuperGet(dst: reg, home: reg, key: reg, this: reg) Zero {
        let (home, k, this) = (reg!(vm, st, home), reg!(vm, st, key), reg!(vm, st, this));
        reg!(vm, st, dst) = t!(vm, st, vm.super_get(home, k, this));
    }
    /// Tie a class to its parent (a hole for none), and make its prototype.
    ClassUp(class: reg, home: reg, parent: reg) Zero {
        let (class, parent) = (reg!(vm, st, class), reg!(vm, st, parent));
        reg!(vm, st, home) = t!(vm, st, vm.class_up(class, parent));
    }
    /// Make the hidden key behind a `#name`.
    NewPrivate(dst: reg, name: idx) Zero {
        let n = vm.heap.atom_text(st.func.atoms[name]);
        reg!(vm, st, dst) = Value::sym(vm.heap.private(&n));
    }
    /// The array of a tagged template's pieces.
    Template(dst: reg, n: wide) Zero { reg!(vm, st, dst) = vm.template(&st.func, n); }
    /// Make the object this generator or async function pauses in.
    Begin() Zero { t!(vm, st, vm.begin()); }
    /// Pause a generator before its body: the caller gets the generator.
    Pause() Zero {
        let g = vm.pause_fresh(st.pc);
        if let Some(done) = vm.leave_paused(&mut st, g) { return Ok(done); }
    }
    /// Pause and give `v`: 0 a yield, 1 an async generator's wait, 2 and 3
    /// one step of a `yield*` as it came. `dst` gets what is sent back, and
    /// `how` whether to return (or for a `yield*`, 0, 1 or 2 as `Delegate` takes).
    Yield(dst: reg, v: reg, how: reg, what: count) Zero {
        let v = reg!(vm, st, v);
        vm.pause(st.pc, dst, Some(how), what >= 2);
        let v = vm.yielded(v, what);
        if let Some(done) = vm.leave_paused(&mut st, v) { return Ok(done); }
    }
    /// Pause an async function until the promise in `v` is settled.
    Await(dst: reg, v: reg) Zero {
        let v = reg!(vm, st, v);
        let p = vm.await_on(st.pc, dst, v);
        if let Some(done) = vm.leave_paused(&mut st, p) { return Ok(done); }
    }
    /// `dst = import(v)`, asked by the module `meta` is of.
    Import(dst: reg, v: reg, meta: reg) Zero {
        let (v, meta) = (reg!(vm, st, v), reg!(vm, st, meta));
        reg!(vm, st, dst) = t!(vm, st, vm.import(v, meta));
    }
}
