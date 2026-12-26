// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Methods of strings and numbers that are not in the library.

use crate::builtins::{arg, flat_string, integer, this_string};
use crate::convert::{is_space, num_to_string};
use crate::engine::{Engine, ErrKind, Throw};
use crate::value::Value;
use crate::heap::Units;
use std::rc::Rc;

type Got<T = Value> = Result<T, Throw>;

fn number(vm: &mut Engine, a: &[Value], i: usize, or: f64) -> Got<f64> {
    match arg(a, i) {
        Value::UNDEFINED => Ok(or),
        v => vm.to_number(v).map(integer),
    }
}

/// Where `find` is in `s`, at or after `from`.
pub(crate) fn find(s: &[u16], find: &[u16], from: usize) -> Option<usize> {
    let (&first, n) = (find.first()?, find.len());
    let mut at = from;
    while at + n <= s.len() {
        at += s[at..=s.len() - n].iter().position(|&c| c == first)?;
        if s[at..].starts_with(find) {
            return Some(at);
        }
        at += 1;
    }
    None
}

pub(crate) fn at(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let s = this_string(vm, this)?;
    let n = number(vm, a, 0, 0.0)?;
    let n = if n < 0.0 { s.len() as f64 + n } else { n };
    let c = if n < 0.0 { None } else { s.get(n as usize) };
    Ok(c.map_or(Value::UNDEFINED, |&c| vm.heap.string(&[c])))
}

pub(crate) fn code_point_at(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let s = this_string(vm, this)?;
    let n = number(vm, a, 0, 0.0)?;
    if n < 0.0 || n as usize >= s.len() {
        return Ok(Value::UNDEFINED);
    }
    let n = n as usize;
    Ok(Value::num(f64::from(match char::decode_utf16(s[n..].iter().copied()).next() {
        Some(Ok(c)) => c as u32,
        _ => u32::from(s[n]),
    })))
}

/// `String.fromCharCode(...)`
pub(crate) fn from_codes(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let mut out = Vec::with_capacity(a.len());
    for &v in a {
        out.push(crate::convert::to_i32(vm.to_number(v)?) as u16);
    }
    Ok(vm.heap.string(&out))
}

/// `String.fromCodePoint(...)`
pub(crate) fn from_points(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let mut out = Vec::with_capacity(a.len());
    for &v in a {
        let n = vm.to_number(v)?;
        if n != n.trunc() || !(0.0..=1114111.0).contains(&n) {
            let what = format!("Invalid code point {}", num_to_string(n));
            return Err(vm.error(ErrKind::Range, &what));
        }
        match char::from_u32(n as u32) {
            Some(c) => out.extend_from_slice(c.encode_utf16(&mut [0; 2])),
            None => out.push(n as u16),
        }
    }
    Ok(vm.heap.string(&out))
}

pub(crate) fn substring(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let s = this_string(vm, this)?;
    let len = s.len() as f64;
    let x = number(vm, a, 0, 0.0)?.clamp(0.0, len) as usize;
    let y = number(vm, a, 1, len)?.clamp(0.0, len) as usize;
    Ok(vm.heap.piece(&s, x.min(y), x.max(y)))
}

pub(crate) fn substr(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let s = this_string(vm, this)?;
    let len = s.len() as f64;
    let from = number(vm, a, 0, 0.0)?;
    let from = if from < 0.0 { (len + from).max(0.0) } else { from.min(len) };
    let count = number(vm, a, 1, len)?.clamp(0.0, len - from);
    Ok(vm.heap.piece(&s, from as usize, (from + count) as usize))
}

fn cased(vm: &mut Engine, this: Value, upper: bool) -> Got {
    let s = this_string(vm, this)?;
    vm.spend(s.len())?;
    if s.iter().all(|&c| c < 128) {
        let turn = |c: u16| match upper {
            true => u16::from((c as u8).to_ascii_uppercase()),
            false => u16::from((c as u8).to_ascii_lowercase()),
        };
        let out: Vec<u16> = s.iter().map(|&c| turn(c)).collect();
        return Ok(vm.heap.string(&out));
    }
    // Lone surrogates have no case: text is turned around them.
    let mut out = Vec::with_capacity(s.len());
    let mut part = String::new();
    let flush = |part: &mut String, out: &mut Vec<u16>| {
        let t = if upper { part.to_uppercase() } else { part.to_lowercase() };
        out.extend(t.encode_utf16());
        part.clear();
    };
    for c in char::decode_utf16(s.iter().copied()) {
        match c {
            Ok(c) => part.push(c),
            Err(e) => {
                flush(&mut part, &mut out);
                out.push(e.unpaired_surrogate());
            }
        }
    }
    flush(&mut part, &mut out);
    Ok(vm.heap.string(&out))
}

pub(crate) fn lower(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    cased(vm, this, false)
}
pub(crate) fn upper(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    cased(vm, this, true)
}

fn trimmed(vm: &mut Engine, this: Value, start: bool, end: bool) -> Got {
    let s = this_string(vm, this)?;
    let mut t = &s[..];
    while start && t.first().is_some_and(|&c| is_space(c)) {
        t = &t[1..];
    }
    while end && t.last().is_some_and(|&c| is_space(c)) {
        t = &t[..t.len() - 1];
    }
    if t.len() == s.len() && this.is_str() {
        return Ok(this);
    }
    Ok(vm.heap.string(t))
}

pub(crate) fn trim(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    trimmed(vm, this, true, true)
}
pub(crate) fn trim_start(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    trimmed(vm, this, true, false)
}
pub(crate) fn trim_end(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    trimmed(vm, this, false, true)
}

fn padded(vm: &mut Engine, this: Value, a: &[Value], start: bool) -> Got {
    let s = this_string(vm, this)?;
    let want = number(vm, a, 0, 0.0)?.max(0.0);
    let with = match arg(a, 1) {
        Value::UNDEFINED => Rc::<[u16]>::from([32]).into(),
        v => flat_string(vm, v)?,
    };
    let more = want as usize - (want as usize).min(s.len());
    if more == 0 || with.is_empty() {
        return Ok(vm.heap.string(&s));
    }
    if want > (1 << 28) as f64 {
        return Err(vm.error(ErrKind::Range, "Invalid string length"));
    }
    let pad = with.iter().copied().cycle().take(more);
    let out: Vec<u16> = match start {
        true => pad.chain(s.iter().copied()).collect(),
        false => s.iter().copied().chain(pad).collect(),
    };
    Ok(vm.heap.string(&out))
}

pub(crate) fn pad_start(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    padded(vm, this, a, true)
}
pub(crate) fn pad_end(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    padded(vm, this, a, false)
}

pub(crate) fn repeat(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let s = this_string(vm, this)?;
    let n = number(vm, a, 0, 0.0)?;
    if n < 0.0 || n.is_infinite() {
        let what = format!("Invalid count value: {}", num_to_string(n));
        return Err(vm.error(ErrKind::Range, &what));
    }
    if s.len() as f64 * n > (1 << 28) as f64 {
        return Err(vm.error(ErrKind::Range, "Invalid string length"));
    }
    vm.spend(s.len() * n as usize)?;
    Ok(vm.heap.string(&s.repeat(n as usize)))
}

/// The text to look for, which may be no regular expression.
fn wanted(vm: &mut Engine, v: Value) -> Got<Units> {
    if v.as_obj().is_some_and(|i| matches!(vm.heap.obj(i).kind, crate::heap::Kind::Regex(_))) {
        return Err(vm.error(ErrKind::Type, "First argument must not be a regular expression"));
    }
    flat_string(vm, v)
}

pub(crate) fn starts_with(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let (s, t) = (this_string(vm, this)?, wanted(vm, arg(a, 0))?);
    let from = number(vm, a, 1, 0.0)?.clamp(0.0, s.len() as f64) as usize;
    Ok(Value::bool(s[from..].starts_with(&t)))
}
pub(crate) fn ends_with(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let (s, t) = (this_string(vm, this)?, wanted(vm, arg(a, 0))?);
    let len = s.len() as f64;
    let to = number(vm, a, 1, len)?.clamp(0.0, len) as usize;
    Ok(Value::bool(s[..to].ends_with(&t)))
}
pub(crate) fn includes(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let (s, t) = (this_string(vm, this)?, wanted(vm, arg(a, 0))?);
    let from = number(vm, a, 1, 0.0)?.clamp(0.0, s.len() as f64) as usize;
    vm.spend(s.len())?;
    Ok(Value::bool(t.is_empty() || find(&s, &t, from).is_some()))
}

pub(crate) fn last_index_of(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let (s, t) = (this_string(vm, this)?, flat_string(vm, arg(a, 0))?);
    let n = vm.to_number(arg(a, 1))?;
    let most = s.len().saturating_sub(t.len());
    let from = if n.is_nan() { most } else { (integer(n).max(0.0) as usize).min(most) };
    if t.len() > s.len() {
        return Ok(Value::num(-1.0));
    }
    let at = (0..=from).rev().find(|&i| s[i..].starts_with(&t));
    Ok(Value::num(at.map_or(-1.0, |i| i as f64)))
}

pub(crate) fn concat(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let mut out = vm.to_string_value(this)?;
    for &v in a {
        let v = vm.to_string_value(v)?;
        out = vm.concat(out, v)?;
    }
    Ok(out)
}

/// Orders texts as people do: by letter first, then accents, then case.
pub(crate) fn compare(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let (s, t) = (this_string(vm, this)?, flat_string(vm, arg(a, 0))?);
    let (s, t) = (String::from_utf16_lossy(&s), String::from_utf16_lossy(&t));
    let rank = |c: char| match c {
        c if c.is_alphabetic() => (3, c.to_lowercase().next().unwrap_or(c)),
        c if c.is_numeric() => (2, c),
        c if c.is_whitespace() => (0, c),
        c => (1, c),
    };
    let first = s.chars().map(rank).cmp(t.chars().map(rank));
    // Small letters come before large ones.
    let order = first.then_with(|| t.cmp(&s));
    Ok(Value::num(f64::from(order as i8)))
}

/// For the library: `s.split(text)` for a plain text.
pub(crate) fn split(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let (s, by) = (flat_string(vm, arg(a, 0))?, flat_string(vm, arg(a, 1))?);
    let most = match arg(a, 2) {
        Value::UNDEFINED => usize::MAX,
        v => crate::convert::to_i32(vm.to_number(v)?) as u32 as usize,
    };
    vm.spend(s.len())?;
    let mut out = Vec::new();
    if by.is_empty() {
        out.extend(s.iter().take(most).map(|&c| vm.heap.string(&[c])));
        return Ok(vm.new_array(out));
    }
    let mut from = 0;
    while out.len() < most {
        let Some(at) = find(&s, &by, from) else {
            out.push(vm.heap.piece(&s, from, s.len()));
            break;
        };
        out.push(vm.heap.piece(&s, from, at));
        from = at + by.len();
    }
    Ok(vm.new_array(out))
}

/// For the library: the places a plain text is at in another, one or all.
pub(crate) fn places(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let (s, t) = (flat_string(vm, arg(a, 0))?, flat_string(vm, arg(a, 1))?);
    let all = vm.truthy(arg(a, 2));
    let mut out = Vec::new();
    if t.is_empty() {
        let n = if all { s.len() } else { 0 };
        out.extend((0..=n).map(|i| Value::num(i as f64)));
        return Ok(vm.new_array(out));
    }
    let mut from = 0;
    while let Some(at) = find(&s, &t, from) {
        out.push(Value::num(at as f64));
        from = at + t.len();
        if !all {
            break;
        }
    }
    vm.spend(s.len())?;
    Ok(vm.new_array(out))
}

/// `encodeURIComponent` and `encodeURI`, which leaves the letters in
/// `keep` too.
pub(crate) fn encode(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let s = flat_string(vm, arg(a, 0))?;
    let keep = vm.to_rust_string(arg(a, 1))?;
    let Ok(text) = String::from_utf16(&s) else {
        return Err(vm.error(ErrKind::Uri, "URI malformed"));
    };
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c) || keep.contains(c) {
            out.push(c);
        } else {
            for b in c.encode_utf8(&mut [0; 4]).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    Ok(vm.str_value(&out))
}

/// `decodeURIComponent` and `decodeURI`, which leaves what stands for the
/// letters in `keep`.
pub(crate) fn decode(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let s = flat_string(vm, arg(a, 0))?;
    let keep = vm.to_rust_string(arg(a, 1))?;
    let mut out: Vec<u16> = Vec::with_capacity(s.len());
    let mut i = 0;
    let byte = |i: usize| -> Option<u8> {
        let hex = |c: &u16| char::from_u32(u32::from(*c))?.to_digit(16);
        let on = s.get(i) == Some(&(b'%' as u16));
        on.then(|| Some((hex(s.get(i + 1)?)? * 16 + hex(s.get(i + 2)?)?) as u8))?
    };
    while i < s.len() {
        if s[i] != b'%' as u16 {
            out.push(s[i]);
            i += 1;
            continue;
        }
        let first = byte(i);
        let n = match first {
            Some(0..0x80) => 1,
            Some(0xC2..0xE0) => 2,
            Some(0xE0..0xF0) => 3,
            Some(0xF0..0xF5) => 4,
            _ => 0,
        };
        let all: Option<Vec<u8>> = (0..n).map(|k| byte(i + k * 3)).collect();
        let text = all.filter(|b| !b.is_empty()).and_then(|b| String::from_utf8(b).ok());
        let Some(text) = text else {
            return Err(vm.error(ErrKind::Uri, "URI malformed"));
        };
        if keep.contains(&text) {
            out.extend_from_slice(&s[i..i + n * 3]);
        } else {
            out.extend(text.encode_utf16());
        }
        i += n * 3;
    }
    Ok(vm.heap.string(&out))
}

/// For the library: text as UTF-8 bytes, and bytes as text.
pub(crate) fn to_utf8(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let s = flat_string(vm, arg(a, 0))?;
    let bytes = String::from_utf16_lossy(&s).into_bytes();
    Ok(vm.new_bytes(bytes))
}
pub(crate) fn from_utf8(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let v = vm.view_of(arg(a, 0))?;
    let len = vm.view_len(&v);
    let b = &vm.bytes(v.buffer)[v.offset..v.offset + len];
    let text = String::from_utf8_lossy(b).into_owned();
    Ok(vm.str_value(text.strip_prefix('\u{feff}').unwrap_or(&text)))
}

// ----- numbers -----

/// `n.toString(radix)`
pub(crate) fn radix(vm: &mut Engine, n: f64, radix: f64) -> Got {
    if !(2.0..=36.0).contains(&radix) {
        return Err(vm.error(ErrKind::Range, "toString() radix must be between 2 and 36"));
    }
    let r = radix as u32;
    if r == 10 || !n.is_finite() {
        return Ok(vm.str_value(&num_to_string(n)));
    }
    let digit = |d: u32| char::from_digit(d, r).expect("a digit");
    let (mut whole, mut part) = (n.abs().trunc(), n.abs().fract());
    let mut out = Vec::new();
    while whole >= 1.0 {
        out.push(digit((whole % radix) as u32));
        whole = (whole / radix).trunc();
    }
    if out.is_empty() {
        out.push('0');
    }
    if n < 0.0 {
        out.push('-');
    }
    out.reverse();
    if part > 0.0 {
        out.push('.');
        // As many digits as the number is exact to.
        let mut unit = (n.abs() * f64::EPSILON / 2.0).max(f64::MIN_POSITIVE);
        while part > unit && out.len() < 1100 {
            part *= radix;
            unit *= radix;
            let mut d = part.trunc();
            part -= d;
            if part > 0.5 && part + unit > 1.0 {
                d += 1.0;
                part = 0.0;
            }
            out.push(digit((d as u32).min(r - 1)));
        }
    }
    Ok(vm.str_value(&out.into_iter().collect::<String>()))
}

/// For the library: `(n, digits)` for `toFixed`, `toExponential` (1) and
/// `toPrecision` (2).
pub(crate) fn digits(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let n = vm.to_number(arg(a, 0))?;
    let d = number(vm, a, 1, 0.0)?;
    let how = vm.to_number(arg(a, 2))?;
    let least = if how == 2.0 { 1.0 } else { 0.0 };
    if !(least..=100.0).contains(&d) {
        return Err(vm.error(ErrKind::Range, "the number of digits must be between 0 and 100"));
    }
    if !n.is_finite() || (how == 0.0 && n.abs() >= 1e21) {
        return Ok(vm.str_value(&num_to_string(n)));
    }
    let n = if n == 0.0 { 0.0 } else { n };
    let d = d as usize;
    // Halves go up, as they do in JavaScript: Rust sends them to even.
    let sci = |d: usize| {
        let t = format!("{n:.d$e}");
        let (m, e) = t.split_once('e').expect("an exponent");
        (m.to_owned(), e.parse::<i32>().unwrap_or(0))
    };
    let with_sign = |e: i32| format!("e{}{}", if e < 0 { '-' } else { '+' }, e.abs());
    let text = match how as u8 {
        0 => {
            let exact = format!("{:.*}", d + 30, n);
            let cut = exact.len() - 30;
            let half = exact.as_bytes()[cut] == b'5' && exact[cut + 1..].bytes().all(|b| b == b'0');
            let up = if half { n + n.signum() * 10f64.powi(-(d as i32)) / 4.0 } else { n };
            let t = format!("{up:.d$}");
            if t.starts_with('-') && t.bytes().all(|b| b"-0.".contains(&b)) {
                t[usize::from(n == 0.0)..].to_owned()
            } else {
                t
            }
        }
        1 => {
            let (m, e) = match arg(a, 1) {
                Value::UNDEFINED => {
                    let t = format!("{n:e}");
                    let (m, e) = t.split_once('e').expect("an exponent");
                    (m.to_owned(), e.parse().unwrap_or(0))
                }
                _ => sci(d),
            };
            m + &with_sign(e)
        }
        _ => {
            let (m, e) = sci(d - 1);
            if e < -6 || e >= d as i32 {
                m + &with_sign(e)
            } else {
                format!("{:.*}", (d as i32 - 1 - e) as usize, n)
            }
        }
    };
    Ok(vm.str_value(&text))
}
