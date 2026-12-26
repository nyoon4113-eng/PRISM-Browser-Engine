// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//! Values as bytes, and back: what goes to a worker or into a database is
//! a copy made this way (the standard calls it structured cloning). The
//! keys of a database have bytes of their own, which sort as the keys do.

use crate::builtins::arg;
use crate::bytes::{Item, View};
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::value::Value;
use std::collections::HashMap;

type Got = Result<Value, Throw>;

/// Things in things this deep are refused.
const DEEPEST: u32 = 2_000;

mod tag {
    pub const UNDEFINED: u8 = 0;
    pub const NULL: u8 = 1;
    pub const TRUE: u8 = 2;
    pub const FALSE: u8 = 3;
    pub const NUMBER: u8 = 4;
    pub const SMALL: u8 = 5;
    pub const TEXT: u8 = 6;
    /// The same, with a byte for each letter.
    pub const ASCII: u8 = 7;
    pub const BIG: u8 = 8;
    pub const ARRAY: u8 = 9;
    pub const OBJECT: u8 = 10;
    /// Something that was there before, by its number.
    pub const AGAIN: u8 = 11;
    pub const DATE: u8 = 12;
    pub const REGEX: u8 = 13;
    pub const MAP: u8 = 14;
    pub const SET: u8 = 15;
    pub const BYTES: u8 = 16;
    pub const VIEW: u8 = 17;
    pub const BOXED: u8 = 18;
    /// One of the window's library's own, by name and with a plain value.
    pub const LIBRARY: u8 = 19;
    pub const HOLE: u8 = 20;
}

struct Packer {
    out: Vec<u8>,
    /// The objects so far, by where they are in the heap.
    seen: HashMap<u32, u32>,
    deep: u32,
}

impl Packer {
    fn number(&mut self, n: usize) {
        self.out.extend((n as u32).to_le_bytes());
    }

    fn text(&mut self, s: &[u16]) {
        if s.iter().all(|&c| c < 128) {
            self.out.push(tag::ASCII);
            self.number(s.len());
            self.out.extend(s.iter().map(|&c| c as u8));
        } else {
            self.out.push(tag::TEXT);
            self.number(s.len());
            self.out.extend(s.iter().flat_map(|c| c.to_le_bytes()));
        }
    }

    fn value(&mut self, vm: &mut Engine, v: Value) -> Result<(), Throw> {
        match v {
            Value::UNDEFINED => self.out.push(tag::UNDEFINED),
            Value::NULL => self.out.push(tag::NULL),
            Value::TRUE => self.out.push(tag::TRUE),
            Value::FALSE => self.out.push(tag::FALSE),
            Value::HOLE => self.out.push(tag::HOLE),
            v if v.is_num() => {
                let n = v.as_num();
                let small = n as i32;
                if f64::from(small) == n && !(n == 0.0 && n.is_sign_negative()) {
                    self.out.push(tag::SMALL);
                    self.out.extend(small.to_le_bytes());
                } else {
                    self.out.push(tag::NUMBER);
                    self.out.extend(n.to_le_bytes());
                }
            }
            v if v.is_str() => {
                let s = vm.heap.flat(v.as_str().expect("a string"));
                self.text(&s);
            }
            v if v.as_big().is_some() => {
                self.out.push(tag::BIG);
                let s = vm.to_string_value(v)?;
                let s = vm.heap.flat(s.as_str().expect("a string"));
                self.text(&s);
            }
            v if v.is_obj() => return self.object(vm, v),
            _ => return Err(refuse(vm, "A symbol")),
        }
        Ok(())
    }

    fn object(&mut self, vm: &mut Engine, v: Value) -> Result<(), Throw> {
        let i = v.as_obj().expect("an object");
        if let Some(&n) = self.seen.get(&i) {
            self.out.push(tag::AGAIN);
            self.number(n as usize);
            return Ok(());
        }
        if vm.is_callable(v) {
            return Err(refuse(vm, "A function"));
        }
        self.deep += 1;
        if self.deep > DEEPEST {
            return Err(vm.error(ErrKind::Range, "Maximum call stack size exceeded"));
        }
        vm.spend(1)?;
        self.seen.insert(i, self.seen.len() as u32);
        // Reading a property may run a script.
        vm.temp.push(v);
        match &vm.heap.obj(i).kind {
            Kind::Date(t) => {
                let t = *t;
                self.out.push(tag::DATE);
                self.out.extend(t.to_le_bytes());
            }
            Kind::Regex(r) => {
                let both = [r.source.clone(), r.flags.clone()];
                self.out.push(tag::REGEX);
                for s in both {
                    self.text(&s.encode_utf16().collect::<Vec<_>>());
                }
            }
            Kind::Bytes(b) => {
                self.out.push(tag::BYTES);
                self.out.extend((b.len() as u32).to_le_bytes());
                self.out.extend_from_slice(b);
            }
            Kind::View(view) => {
                let view = *view;
                self.out.extend([tag::VIEW, view.item as u8]);
                self.number(view.offset);
                self.number(vm.view_len(&view));
                self.value(vm, view.buffer)?;
            }
            Kind::Boxed(v) => {
                let v = *v;
                self.out.push(tag::BOXED);
                self.value(vm, v)?;
            }
            Kind::Table(t) if !t.weak => {
                let entries: Vec<_> = t.entries.iter().flatten().copied().collect();
                let set = t.set;
                self.out.push(if set { tag::SET } else { tag::MAP });
                self.number(entries.len());
                for (k, v) in entries {
                    self.value(vm, k)?;
                    if !set {
                        self.value(vm, v)?;
                    }
                }
            }
            Kind::Array(items) => {
                let items = items.clone();
                self.out.push(tag::ARRAY);
                self.number(items.len());
                for v in items {
                    self.value(vm, v)?;
                }
            }
            Kind::Plain => {
                // The library's own things, and errors, it takes apart.
                let made = match vm.heap.obj(i).proto == vm.intr.object {
                    true => Value::UNDEFINED,
                    false => vm.ask_hook("pack", &[v])?,
                };
                if let Some(Kind::Array(parts)) = made.as_obj().map(|i| &vm.heap.obj(i).kind) {
                    let parts = [arg(parts, 0), arg(parts, 1)];
                    vm.temp.push(made);
                    self.out.push(tag::LIBRARY);
                    self.value(vm, parts[0])?;
                    self.value(vm, parts[1])?;
                    vm.temp.pop();
                } else {
                    let keys = vm.shown_keys(i)?;
                    self.out.push(tag::OBJECT);
                    self.number(keys.len());
                    for k in keys {
                        let name = vm.heap.atoms[k as usize].0.clone();
                        self.text(&name);
                        let v = vm.get_from(i, k, v)?;
                        self.value(vm, v)?;
                    }
                }
            }
            _ => return Err(refuse(vm, "This object")),
        }
        vm.temp.pop();
        self.deep -= 1;
        Ok(())
    }
}

fn refuse(vm: &mut Engine, what: &str) -> Throw {
    let what = vm.str_value(&format!("{what} could not be cloned."));
    match vm.ask_hook("refuse", &[what]) {
        Err(e) => e,
        Ok(_) => vm.error(ErrKind::Type, "it could not be cloned"),
    }
}

struct Reader<'a> {
    from: &'a [u8],
    seen: Vec<Value>,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (part, rest) = self.from.split_at_checked(n)?;
        self.from = rest;
        Some(part)
    }

    fn number(&mut self) -> Option<usize> {
        let four = self.take(4)?.try_into().ok()?;
        Some(u32::from_le_bytes(four) as usize)
    }

    fn float(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn text(&mut self) -> Option<Vec<u16>> {
        let wide = self.take(1)?[0] == tag::TEXT;
        let n = self.number()?;
        Some(match wide {
            true => {
                let bytes = self.take(n.checked_mul(2)?)?;
                bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect()
            }
            false => self.take(n)?.iter().map(|&b| b.into()).collect(),
        })
    }

    /// Notes an object, and keeps it alive while the rest is read.
    fn note(&mut self, vm: &mut Engine, v: Value) -> Value {
        self.seen.push(v);
        vm.temp.push(v);
        v
    }

    /// Nothing for bytes that are cut off, which the engine never writes.
    fn value(&mut self, vm: &mut Engine) -> Result<Option<Value>, Throw> {
        macro_rules! or {
            ($e:expr) => {
                match $e {
                    Some(v) => v,
                    None => return Ok(None),
                }
            };
        }
        let &first = or!(self.from.first());
        if matches!(first, tag::TEXT | tag::ASCII) {
            let s = or!(self.text());
            return Ok(Some(vm.heap.string(&s)));
        }
        self.take(1);
        Ok(Some(match first {
            tag::UNDEFINED => Value::UNDEFINED,
            tag::NULL => Value::NULL,
            tag::TRUE => Value::TRUE,
            tag::FALSE => Value::FALSE,
            tag::HOLE => Value::HOLE,
            tag::NUMBER => Value::num(or!(self.float())),
            tag::SMALL => Value::num(f64::from(or!(self.number()) as u32 as i32)),
            tag::BIG => {
                let s = String::from_utf16_lossy(&or!(self.text()));
                match s.parse() {
                    Ok(n) => vm.new_big(n),
                    Err(_) => return Ok(None),
                }
            }
            tag::AGAIN => {
                let n = or!(self.number());
                *or!(self.seen.get(n))
            }
            tag::DATE => {
                let t = Value::num(or!(self.float()));
                let d = crate::date::make(vm, Value::UNDEFINED, &[t])?;
                self.note(vm, d)
            }
            tag::REGEX => {
                let [source, flags] = [or!(self.text()), or!(self.text())];
                let [source, flags] = [source, flags].map(|s| String::from_utf16_lossy(&s));
                let r = vm.new_regex(&source, &flags)?;
                self.note(vm, r)
            }
            tag::BYTES => {
                let n = or!(self.number());
                let bytes = or!(self.take(n)).to_vec();
                let b = vm.new_bytes(bytes);
                self.note(vm, b)
            }
            tag::VIEW => {
                let item = or!(Item::at(or!(self.take(1))[0]));
                let (offset, len) = (or!(self.number()), or!(self.number()));
                let at = self.seen.len();
                self.note(vm, Value::NULL);
                let buffer = or!(self.value(vm)?);
                let v = View { buffer, item, offset, len };
                let v = vm.heap.new_obj(vm.intr.object, Kind::View(v));
                self.seen[at] = v;
                vm.temp.push(v);
                vm.ask_hook("view", &[v, Value::num(f64::from(item as u8))])?;
                v
            }
            tag::BOXED => {
                let at = self.seen.len();
                self.note(vm, Value::NULL);
                let v = or!(self.value(vm)?);
                let v = vm.object_of(v)?;
                self.seen[at] = v;
                vm.temp.push(v);
                v
            }
            tag::MAP | tag::SET => {
                let set = first == tag::SET;
                let t = crate::collections::make(vm, false, set);
                self.note(vm, t);
                for _ in 0..or!(self.number()) {
                    let k = or!(self.value(vm)?);
                    let v = if set { k } else { or!(self.value(vm)?) };
                    crate::collections::put(vm, t, &[k, v])?;
                }
                t
            }
            tag::ARRAY => {
                let n = or!(self.number());
                let list = vm.new_array(Vec::with_capacity(n.min(self.from.len())));
                self.note(vm, list);
                for _ in 0..n {
                    let v = or!(self.value(vm)?);
                    match &mut vm.heap.obj_mut(list.as_obj().expect("array")).kind {
                        Kind::Array(items) => items.push(v),
                        _ => unreachable!("just made"),
                    }
                }
                vm.heap.bytes += n * 8;
                list
            }
            tag::OBJECT => {
                let o = vm.new_object();
                self.note(vm, o);
                let i = o.as_obj().expect("object");
                for _ in 0..or!(self.number()) {
                    let name = or!(self.text());
                    let key = vm.heap.atom16(&name);
                    let v = or!(self.value(vm)?);
                    match vm.heap.find(vm.heap.obj(i), key) {
                        Some(off) => vm.heap.obj_mut(i).slots[off] = v,
                        None => vm.heap.add_prop(i, key, v),
                    }
                }
                o
            }
            tag::LIBRARY => {
                let at = self.seen.len();
                self.note(vm, Value::NULL);
                let [name, v] = [or!(self.value(vm)?), or!(self.value(vm)?)];
                vm.temp.push(v);
                let v = vm.ask_hook("unpack", &[name, v])?;
                self.seen[at] = v;
                vm.temp.push(v);
                v
            }
            _ => return Ok(None),
        }))
    }
}

/// `N.pack(value)`: a buffer with a copy of it.
pub(crate) fn pack(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let mut p = Packer { out: Vec::new(), seen: HashMap::new(), deep: 0 };
    let held = vm.temp.len();
    let done = p.value(vm, arg(a, 0));
    vm.temp.truncate(held);
    done?;
    Ok(vm.new_bytes(p.out))
}

/// `N.unpack(buffer)`: the copy.
pub(crate) fn unpack(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let from = vm.bytes(arg(a, 0)).to_vec();
    let mut r = Reader { from: &from, seen: Vec::new() };
    let held = vm.temp.len();
    let v = r.value(vm);
    vm.temp.truncate(held);
    Ok(v?.unwrap_or(Value::UNDEFINED))
}

// ----- keys -----

/// Writes a key so that bytes sort as keys do: numbers, dates, texts,
/// bytes, then lists. False if it cannot be one.
fn key(vm: &mut Engine, v: Value, out: &mut Vec<u8>, deep: u32) -> Result<bool, Throw> {
    let number = |out: &mut Vec<u8>, kind: u8, n: f64| {
        out.push(kind);
        let n = if n == 0.0 { 0.0 } else { n };
        let bits = n.to_bits();
        // All of a negative number is turned round, only the sign of others.
        let bits = if bits >> 63 == 1 { !bits } else { bits | 1 << 63 };
        out.extend(bits.to_be_bytes());
    };
    // A zero ends a part, so one inside it is written as two bytes.
    let part = |out: &mut Vec<u8>, bytes: &mut dyn Iterator<Item = u8>| {
        for b in bytes {
            out.push(b);
            if b == 0 {
                out.push(255);
            }
        }
        out.extend([0, 0]);
    };
    if v.is_num() {
        if v.as_num().is_nan() {
            return Ok(false);
        }
        number(out, 1, v.as_num());
        return Ok(true);
    }
    if v.is_str() {
        let s = vm.heap.flat(v.as_str().expect("a string"));
        out.push(3);
        part(out, &mut s.iter().flat_map(|c| c.to_be_bytes()));
        return Ok(true);
    }
    let Some(i) = v.as_obj().filter(|_| deep < 100) else { return Ok(false) };
    match &vm.heap.obj(i).kind {
        Kind::Date(t) if !t.is_nan() => number(out, 2, *t),
        Kind::Bytes(b) => {
            out.push(4);
            part(out, &mut b.iter().copied());
        }
        Kind::View(view) => {
            let view = *view;
            let n = vm.view_len(&view) * view.item.size();
            let bytes = &vm.bytes(view.buffer)[view.offset..view.offset + n];
            out.push(4);
            part(out, &mut bytes.iter().copied());
        }
        Kind::Array(items) => {
            let items = items.clone();
            out.push(5);
            for v in items {
                if !key(vm, v, out, deep + 1)? {
                    return Ok(false);
                }
            }
            out.push(0);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn read_key(vm: &mut Engine, from: &mut &[u8]) -> Option<Value> {
    fn part(from: &mut &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            let (&b, rest) = from.split_first()?;
            *from = rest;
            if b == 0 {
                let (&next, rest) = from.split_first()?;
                *from = rest;
                if next == 0 {
                    return Some(out);
                }
            }
            out.push(b);
        }
    }
    let (&kind, rest) = from.split_first()?;
    *from = rest;
    Some(match kind {
        1 | 2 => {
            let (eight, rest) = from.split_first_chunk::<8>()?;
            *from = rest;
            let bits = u64::from_be_bytes(*eight);
            let bits = if bits >> 63 == 1 { bits & !(1 << 63) } else { !bits };
            let n = Value::num(f64::from_bits(bits));
            match kind {
                1 => n,
                _ => crate::date::make(vm, Value::UNDEFINED, &[n]).ok()?,
            }
        }
        3 => {
            let bytes = part(from)?;
            let s = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_be_bytes(*b));
            vm.heap.string(&s.collect::<Vec<_>>())
        }
        4 => {
            let bytes = part(from)?;
            vm.new_bytes(bytes)
        }
        5 => {
            let mut items = Vec::new();
            while *from.first()? != 0 {
                items.push(read_key(vm, from)?);
            }
            *from = &from[1..];
            vm.new_array(items)
        }
        _ => return None,
    })
}

/// `N.toKey(value)`: the bytes of a key, or nothing if it cannot be one.
pub(crate) fn to_key(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let mut out = Vec::new();
    let fits = key(vm, arg(a, 0), &mut out, 0)?;
    Ok(if fits { vm.new_bytes(out) } else { Value::UNDEFINED })
}

/// `N.fromKey(buffer)`: the key.
pub(crate) fn from_key(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let from = vm.bytes(arg(a, 0)).to_vec();
    Ok(read_key(vm, &mut &from[..]).unwrap_or(Value::UNDEFINED))
}
