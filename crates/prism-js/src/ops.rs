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
mod decode {
    #[inline(always)]
    pub fn reg(c: &[u8], p: &mut usize) -> usize {
        *p += 1;
        c[*p - 1] as usize
    }
    pub use reg as count;
    #[inline(always)]
    pub fn small(c: &[u8], p: &mut usize) -> i8 {
        *p += 1;
        c[*p - 1] as i8
    }
    #[inline(always)]
    pub fn idx(c: &[u8], p: &mut usize) -> usize {
        *p += 2;
        u16::from_le_bytes([c[*p - 2], c[*p - 1]]) as usize
    }
    pub use idx as fb;
    #[inline(always)]
    pub fn jmp(c: &[u8], p: &mut usize) -> isize {
        *p += 4;
        i32::from_le_bytes([c[*p - 4], c[*p - 3], c[*p - 2], c[*p - 1]]) as isize
    }
}

/// A register in the current frame.
macro_rules! reg {
    ($vm:ident, $st:ident, $r:expr) => {
        $vm.regs[$st.base + $r]
    };
}
/// Unwraps a result; on an error, jumps to the nearest `catch` (or leaves
/// Glow when no handler is left in this run).
macro_rules! t {
    ($vm:ident, $st:ident, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => match $vm.catch(&mut $st, e) {
                None => continue,
                Some(e) => return Err(e),
            },
        }
    };
}
/// A binary operator with a fast path for two numbers.
macro_rules! arith {
    ($vm:ident, $st:ident, $dst:ident, $a:ident, $b:ident, $fb:ident, |$x:ident, $y:ident| $fast:expr, $slow:ident) => {{
        let ($x, $y) = (reg!($vm, $st, $a), reg!($vm, $st, $b));
        reg!($vm, $st, $dst) = if $x.is_num() && $y.is_num() {
            let ($x, $y) = ($x.as_num(), $y.as_num());
            if $vm.feedback_on {
                $vm.note_nums(&$st, $fb, $x, $y);
            }
            $fast
        } else {
            $vm.note2(&$st, $fb, $x, $y);
            t!($vm, $st, $vm.$slow($x, $y))
        };
    }};
}
/// A jump: moves `pc`, and on a backward jump spends fuel and may collect garbage.
macro_rules! jump {
    ($vm:ident, $st:ident, $off:ident) => {{
        $st.pc = ($st.pc as isize + $off) as usize;
        if $off < 0 {
            t!($vm, $st, $vm.safepoint(&$st));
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
        const ALL: &[Op] = &[$(Op::$name),*];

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
                loop {
                    if $vm.trail_full {
                        $vm.trail_step(&$st);
                    }
                    let $start = $st.pc;
                    $vm.cur_pc = $start;
                    let mut p = $start + 1;
                    match ALL[$st.func.code[$start] as usize] {
                        $(Op::$name => {
                            $(let $arg = decode::$kind(&$st.func.code, &mut p);)*
                            $st.pc = p;
                            $body
                        })*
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
    GetGlobal(dst: reg, name: idx) Zero { reg!(vm, st, dst) = t!(vm, st, vm.get_global(st.func.atoms[name], true)); }
    /// Read a global variable; a missing one gives `undefined` (for `typeof`).
    GetGlobalSoft(dst: reg, name: idx) Zero { reg!(vm, st, dst) = t!(vm, st, vm.get_global(st.func.atoms[name], false)); }
    /// Write a global variable.
    SetGlobal(src: reg, name: idx) Zero { let v = reg!(vm, st, src); vm.set_global_atom(st.func.atoms[name], v); }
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
    Neg(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st, f, x); reg!(vm, st, dst) = Value::num(-t!(vm, st, vm.to_number(x))); }
    /// `dst = +a`: turn `a` into a number.
    Plus(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st, f, x); reg!(vm, st, dst) = Value::num(t!(vm, st, vm.to_number(x))); }
    /// `dst = a + 1`, after turning `a` into a number.
    Inc(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st, f, x); reg!(vm, st, dst) = Value::num(t!(vm, st, vm.to_number(x)) + 1.0); }
    /// `dst = a - 1`, after turning `a` into a number.
    Dec(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st, f, x); reg!(vm, st, dst) = Value::num(t!(vm, st, vm.to_number(x)) - 1.0); }
    /// `dst = ~a`.
    BitNot(dst: reg, a: reg, f: fb) One { let x = reg!(vm, st, a); vm.note1(&st, f, x); reg!(vm, st, dst) = Value::num(!crate::convert::to_i32(t!(vm, st, vm.to_number(x))) as f64); }
    /// `dst = !a`.
    Not(dst: reg, a: reg) Zero { reg!(vm, st, dst) = Value::bool(!vm.truthy(reg!(vm, st, a))); }
    /// `dst = typeof a`.
    Typeof(dst: reg, a: reg) Zero { reg!(vm, st, dst) = vm.type_of(reg!(vm, st, a)); }
    /// Turn `a` into a string (for template literals).
    ToStr(dst: reg, a: reg) Zero { let x = reg!(vm, st, a); reg!(vm, st, dst) = t!(vm, st, vm.to_string_value(x)); }
    /// Jump by `off` bytes.
    Jmp(off: jmp) Zero { st.pc = start; jump!(vm, st, off); }
    /// Jump if `c` is truthy.
    JmpTrue(c: reg, off: jmp) Zero { if vm.truthy(reg!(vm, st, c)) { st.pc = start; jump!(vm, st, off); } }
    /// Jump if `c` is falsy.
    JmpFalse(c: reg, off: jmp) Zero { if !vm.truthy(reg!(vm, st, c)) { st.pc = start; jump!(vm, st, off); } }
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
        vm.note_shape(&st, f, o);
        reg!(vm, st, dst) = t!(vm, st, vm.get_named(o, st.func.atoms[name]));
    }
    /// `obj.name = v`.
    SetProp(obj: reg, name: idx, v: reg, f: fb) One {
        let (o, v) = (reg!(vm, st, obj), reg!(vm, st, v));
        vm.note_shape(&st, f, o);
        t!(vm, st, vm.set_named(o, st.func.atoms[name], v));
    }
    /// Define `obj.name = v` in an object literal.
    InitProp(obj: reg, name: idx, v: reg) Zero {
        let (o, v) = (reg!(vm, st, obj), reg!(vm, st, v));
        t!(vm, st, vm.set_named(o, st.func.atoms[name], v));
    }
    /// `dst = obj[key]`.
    GetElem(dst: reg, obj: reg, key: reg, f: fb) Two {
        let (o, k) = (reg!(vm, st, obj), reg!(vm, st, key));
        if vm.feedback_on { vm.note2(&st, f, o, k); }
        reg!(vm, st, dst) = t!(vm, st, vm.get_elem(o, k));
    }
    /// `obj[key] = v`.
    SetElem(obj: reg, key: reg, v: reg, f: fb) Two {
        let (o, k, v) = (reg!(vm, st, obj), reg!(vm, st, key), reg!(vm, st, v));
        if vm.feedback_on { vm.note2(&st, f, o, k); }
        t!(vm, st, vm.set_elem(o, k, v));
    }
    /// `dst = f(args...)`, with `argc` arguments in registers from `args`.
    Call(dst: reg, func: reg, argc: count, args: reg, f: fb) One {
        let callee = reg!(vm, st, func);
        vm.note1(&st, f, callee);
        t!(vm, st, vm.call_op(&mut st, dst, callee, Value::UNDEFINED, argc, args, false));
    }
    /// `dst = this_.f(args...)`: a call with a `this` value.
    CallMethod(dst: reg, func: reg, this: reg, argc: count, args: reg, f: fb) One {
        let (callee, this) = (reg!(vm, st, func), reg!(vm, st, this));
        vm.note1(&st, f, callee);
        t!(vm, st, vm.call_op(&mut st, dst, callee, this, argc, args, false));
    }
    /// `dst = new f(args...)`.
    New(dst: reg, func: reg, argc: count, args: reg, f: fb) One {
        let callee = reg!(vm, st, func);
        vm.note1(&st, f, callee);
        t!(vm, st, vm.call_op(&mut st, dst, callee, Value::UNDEFINED, argc, args, true));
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
