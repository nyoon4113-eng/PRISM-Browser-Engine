// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! BigInt: whole numbers of any size. The numbers live beside the heap for
//! as long as the engine does, as few pages make many.

use crate::builtins::arg;
use crate::convert;
use crate::engine::{Engine, ErrKind, Throw};
use crate::value::Value;
use num_bigint::BigInt;
use std::cmp::Ordering;

type Got<T = Value> = Result<T, Throw>;

fn to_f64(b: &BigInt) -> f64 {
    b.to_string().parse().unwrap_or(f64::NAN)
}

impl Engine {
    pub(crate) fn new_big(&mut self, n: BigInt) -> Value {
        self.heap.bigs.push(n);
        Value::big(self.heap.bigs.len() as u32 - 1)
    }

    /// The digits of a literal.
    pub(crate) fn big_literal(&mut self, digits: &str) -> Value {
        let n = digits.parse().unwrap_or_default();
        self.new_big(n)
    }

    /// `BigInt(v)`, which takes whole numbers and their texts.
    pub(crate) fn to_big(&mut self, v: Value, numbers: bool) -> Got<BigInt> {
        let v = self.to_primitive(v, false)?;
        if let Some(b) = v.as_big() {
            return Ok(self.heap.bigs[b as usize].clone());
        }
        if v.is_bool() {
            return Ok(BigInt::from(u8::from(v == Value::TRUE)));
        }
        if v.is_num() && numbers {
            let n = v.as_num();
            if n != n.trunc() || n.is_infinite() {
                let what = format!("The number {n} cannot be converted to a BigInt");
                return Err(self.error(ErrKind::Range, &what));
            }
            return Ok(format!("{n:.0}").parse().unwrap_or_default());
        }
        let what = self.describe(v);
        if v.is_str() {
            let text = self.to_rust_string(v)?;
            let text = text.trim();
            let (radix, digits) = match text.get(..2) {
                Some("0x" | "0X") => (16, &text[2..]),
                Some("0o" | "0O") => (8, &text[2..]),
                Some("0b" | "0B") => (2, &text[2..]),
                _ => (10, text),
            };
            return match BigInt::parse_bytes(digits.as_bytes(), radix) {
                Some(n) => Ok(n),
                None if digits.is_empty() => Ok(BigInt::ZERO),
                None => {
                    let what = format!("Cannot convert {what} to a BigInt");
                    Err(self.error(ErrKind::Syntax, &what))
                }
            };
        }
        Err(self.error(ErrKind::Type, &format!("Cannot convert {what} to a BigInt")))
    }

    /// Its lowest 64 bits, for typed arrays.
    pub(crate) fn big_low_bits(&mut self, v: Value) -> Got<u64> {
        let n = self.to_big(v, false)? & BigInt::from(u64::MAX);
        Ok(n.try_into().unwrap_or(0))
    }

    pub(crate) fn big_compare(&mut self, a: Value, b: Value) -> Option<Ordering> {
        if let (Some(x), Some(y)) = (a.as_big(), b.as_big()) {
            return Some(self.heap.bigs[x as usize].cmp(&self.heap.bigs[y as usize]));
        }
        let mut n = [0.0; 2];
        for (n, v) in n.iter_mut().zip([a, b]) {
            *n = match v.as_big() {
                Some(i) => to_f64(&self.heap.bigs[i as usize]),
                None => self.to_number(v).ok()?,
            };
        }
        n[0].partial_cmp(&n[1])
    }

    /// Two-sided math where a side is a BigInt. `op` is the name of the
    /// instruction's slow path.
    pub(crate) fn big_math(&mut self, a: Value, b: Value, op: &str) -> Got {
        let (Some(x), Some(y)) = (a.as_big(), b.as_big()) else {
            let what = "Cannot mix BigInt and other types, use explicit conversions";
            return Err(self.error(ErrKind::Type, what));
        };
        let (x, y) = (self.heap.bigs[x as usize].clone(), self.heap.bigs[y as usize].clone());
        let small = |y: &BigInt| u32::try_from(y).ok().filter(|&n| n < 1 << 20);
        let n = match op {
            "add_slow" => x + y,
            "sub_slow" => x - y,
            "mul_slow" => x * y,
            "div_slow" | "mod_slow" if y == BigInt::ZERO => {
                return Err(self.error(ErrKind::Range, "Division by zero"));
            }
            "div_slow" => x / y,
            "mod_slow" => x % y,
            "and_slow" => x & y,
            "or_slow" => x | y,
            "xor_slow" => x ^ y,
            "exp_slow" | "shl_slow" | "shr_slow" => {
                let (left, n) = match small(&y) {
                    Some(n) => (op != "shr_slow", n),
                    None => match small(&-y) {
                        Some(n) if op != "exp_slow" => (op == "shr_slow", n),
                        _ => return Err(self.error(ErrKind::Range, "Maximum BigInt size exceeded")),
                    },
                };
                match op {
                    "exp_slow" => x.pow(n),
                    _ if left => x << n,
                    _ => x >> n,
                }
            }
            _ => {
                let what = "BigInts have no unsigned right shift, use >> instead";
                return Err(self.error(ErrKind::Type, what));
            }
        };
        Ok(self.new_big(n))
    }

    /// `-v`, `~v`, `v + 1` and `v - 1`.
    pub(crate) fn one_sided(&mut self, v: Value, op: char) -> Got {
        let v = self.to_primitive(v, false)?;
        let Some(b) = v.as_big() else {
            let n = self.to_number(v)?;
            return Ok(Value::num(match op {
                '-' => -n,
                '~' => f64::from(!convert::to_i32(n)),
                'i' => n + 1.0,
                'd' => n - 1.0,
                _ => n,
            }));
        };
        let n = self.heap.bigs[b as usize].clone();
        let n = match op {
            '-' => -n,
            '~' => -n - 1,
            'i' => n + 1,
            'd' => n - 1,
            _ => n,
        };
        Ok(self.new_big(n))
    }
}

/// `BigInt(v)`
pub(crate) fn make(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let n = vm.to_big(arg(a, 0), true)?;
    Ok(vm.new_big(n))
}

/// `Number(big)`
pub(crate) fn number(vm: &mut Engine, v: Value) -> Got {
    let Some(b) = v.as_big() else { return vm.to_number(v).map(Value::num) };
    Ok(Value::num(to_f64(&vm.heap.bigs[b as usize])))
}

/// For the library: `BigInt.asUintN(bits, big)`, and `asIntN` with `true`.
pub(crate) fn fit(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let bits = vm.to_number(arg(a, 0))?.clamp(0.0, 4096.0) as u32;
    let n = vm.to_big(arg(a, 1), false)?;
    let whole = BigInt::from(1) << bits;
    let mut n = ((n % &whole) + &whole) % &whole;
    if vm.truthy(arg(a, 2)) && bits > 0 && n >= BigInt::from(1) << (bits - 1) {
        n -= whole;
    }
    Ok(vm.new_big(n))
}

/// `big.toString(radix)`
pub(crate) fn text(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let n = vm.to_big(arg(a, 0), false)?;
    let radix = match arg(a, 1) {
        Value::UNDEFINED => 10.0,
        v => vm.to_number(v)?,
    };
    if !(2.0..=36.0).contains(&radix) {
        return Err(vm.error(ErrKind::Range, "toString() radix must be between 2 and 36"));
    }
    Ok(vm.str_value(&n.to_str_radix(radix as u32)))
}
