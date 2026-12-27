// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Values, packed into 64 bits with NaN-boxing.
//!
//! A number is stored as a normal 64-bit float. Every other value hides
//! inside the bit patterns that a float uses for "not a number" (NaN):
//! the top 16 bits say what kind of value it is, and the low 48 bits
//! hold its data (for strings and objects, an index into the heap).

/// One JavaScript value in 64 bits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Value(pub(crate) u64);

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_num() {
            write!(f, "Value({})", self.as_num())
        } else {
            write!(f, "Value({:#x})", self.0)
        }
    }
}

const MISC: u64 = 0xFFF9 << 48;
const STR: u64 = 0xFFFA << 48;
const OBJ: u64 = 0xFFFB << 48;
const SYM: u64 = 0xFFFC << 48;
const BIG: u64 = 0xFFFD << 48;
const PAYLOAD: u64 = (1 << 48) - 1;

impl Value {
    /// `undefined`.
    pub const UNDEFINED: Value = Value(MISC);
    /// `null`.
    pub const NULL: Value = Value(MISC | 1);
    /// `false`.
    pub const FALSE: Value = Value(MISC | 2);
    /// `true`.
    pub const TRUE: Value = Value(MISC | 3);
    /// An empty slot: a `let` not yet set, or a hole in an array.
    /// Scripts never see it.
    pub(crate) const HOLE: Value = Value(MISC | 4);

    /// Makes a number. Every NaN becomes the same NaN, so it can never
    /// look like a boxed value.
    pub fn num(n: f64) -> Value {
        if n.is_nan() { Value(0x7FF8 << 48) } else { Value(n.to_bits()) }
    }
    /// Makes `true` or `false`.
    pub fn bool(b: bool) -> Value {
        if b { Value::TRUE } else { Value::FALSE }
    }
    /// The string kept for a name. No other of these has the same text, so
    /// two that differ are not equal.
    pub(crate) fn name(i: u32) -> Value {
        Value(STR | 1 << 32 | i as u64)
    }
    pub(crate) fn is_name(self) -> bool {
        self.0 >> 32 == (STR >> 32) | 1
    }
    pub(crate) fn str(i: u32) -> Value {
        Value(STR | i as u64)
    }
    pub(crate) fn obj(i: u32) -> Value {
        Value(OBJ | i as u64)
    }
    pub(crate) fn sym(a: u32) -> Value {
        Value(SYM | a as u64)
    }
    pub(crate) fn big(i: u32) -> Value {
        Value(BIG | i as u64)
    }
    /// The atom of a symbol, if this is one.
    pub(crate) fn as_sym(self) -> Option<u32> {
        (self.0 & !PAYLOAD == SYM).then_some((self.0 & PAYLOAD) as u32)
    }
    /// The place of a BigInt in the heap, if this is one.
    pub(crate) fn as_big(self) -> Option<u32> {
        (self.0 & !PAYLOAD == BIG).then_some((self.0 & PAYLOAD) as u32)
    }
    /// Is this a number?
    pub fn is_num(self) -> bool {
        self.0 < MISC
    }
    /// The number inside (only meaningful when [`Value::is_num`]).
    pub fn as_num(self) -> f64 {
        f64::from_bits(self.0)
    }
    /// The heap index of a string, if this is one.
    pub(crate) fn as_str(self) -> Option<u32> {
        (self.0 & !PAYLOAD == STR).then_some((self.0 & PAYLOAD) as u32)
    }
    /// The heap index of an object, if this is one.
    pub(crate) fn as_obj(self) -> Option<u32> {
        (self.0 & !PAYLOAD == OBJ).then_some((self.0 & PAYLOAD) as u32)
    }
    /// Is this a string?
    pub fn is_str(self) -> bool {
        self.as_str().is_some()
    }
    /// Is this an object (including arrays and functions)?
    pub fn is_obj(self) -> bool {
        self.as_obj().is_some()
    }
    /// Is this `null` or `undefined`?
    pub fn is_nullish(self) -> bool {
        self == Value::UNDEFINED || self == Value::NULL
    }
    /// Is this `true` or `false`?
    pub fn is_bool(self) -> bool {
        self == Value::TRUE || self == Value::FALSE
    }
}

/// The type "colors" that Rainbow typing records. Each color is one bit,
/// so a set of colors fits in one byte.
pub mod color {
    /// A whole number that fits in 32 bits.
    pub const SMALL_INT: u8 = 1;
    /// Any other number, like 0.5, NaN or 1e300.
    pub const DECIMAL: u8 = 2;
    /// A string.
    pub const STRING: u8 = 4;
    /// `true` or `false`.
    pub const BOOLEAN: u8 = 8;
    /// `null` or `undefined`.
    pub const NULLISH: u8 = 16;
    /// A plain object (its shape is recorded separately).
    pub const OBJECT: u8 = 32;
    /// An array.
    pub const ARRAY: u8 = 64;
    /// A function.
    pub const FUNCTION: u8 = 128;
    /// Short names, in bit order, for printing a color set.
    pub const NAMES: [&str; 8] = ["int", "num", "str", "bool", "nullish", "obj", "arr", "fn"];

    /// Writes a color set like `int|str`, or `-` when empty.
    pub fn describe(set: u8) -> String {
        let names: Vec<&str> = (0..8).filter(|b| set & (1 << b) != 0).map(|b| NAMES[b]).collect();
        if names.is_empty() { "-".into() } else { names.join("|") }
    }
}

/// The color of a number.
/// A number is a small integer when it fits in an `i32` exactly (and is
/// not `-0`). This runs on every math instruction, so it reads the bits
/// instead of converting: the exponent `e` says how many bits come before
/// the binary point, and every bit after the point must be zero.
#[inline]
pub(crate) fn num_color(n: f64) -> u8 {
    let b = n.to_bits();
    let e = ((b >> 52) & 0x7ff) as i64 - 1023;
    let small = match e {
        ..0 => b == 0,
        0..31 => b << (12 + e) == 0,
        _ => b == (-2147483648f64).to_bits(),
    };
    if small { color::SMALL_INT } else { color::DECIMAL }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bit-reading `num_color` agrees with the plain definition.
    #[test]
    fn num_color_matches_the_definition() {
        let plain = |n: f64| {
            let small = n.fract() == 0.0 && n >= i32::MIN as f64 && n <= i32::MAX as f64;
            if small && !(n == 0.0 && n.is_sign_negative()) {
                color::SMALL_INT
            } else {
                color::DECIMAL
            }
        };
        let mut x = 0x1234_5678_9abc_def1u64;
        let mut values = vec![0.0, -0.0, 1.0, -1.0, 0.5, f64::NAN, f64::INFINITY, -f64::INFINITY];
        values.extend([2147483647.0, 2147483648.0, -2147483648.0, -2147483649.0, 1e-300]);
        for _ in 0..100_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            values.push(f64::from_bits(x));
            values.push((x % 5_000_000_000) as f64 - 2_500_000_000.0);
        }
        for n in values {
            assert_eq!(num_color(n), plain(n), "{n}");
        }
    }
}
