// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `JSON.parse` and `JSON.stringify`. A reviver runs in the library.

use crate::builtins::{arg, flat_string};
use crate::convert::num_to_string;
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::value::Value;

type Got<T = Value> = Result<T, Throw>;

/// How deep values may lie in each other.
const DEEPEST: usize = 2000;

struct Reader<'a> {
    s: &'a [u16],
    at: usize,
    deep: usize,
}

pub(crate) fn parse(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let s = flat_string(vm, arg(a, 0))?;
    vm.spend(s.len())?;
    let mut r = Reader { s: &s, at: 0, deep: 0 };
    let held = vm.temp.len();
    let v = r.value(vm);
    vm.temp.truncate(held);
    let v = v?;
    r.space();
    if r.at < s.len() {
        return Err(r.wrong(vm));
    }
    Ok(v)
}

impl Reader<'_> {
    fn peek(&self) -> u16 {
        self.s.get(self.at).copied().unwrap_or(0)
    }

    fn space(&mut self) {
        while matches!(self.peek(), 32 | 9 | 10 | 13) {
            self.at += 1;
        }
    }

    fn wrong(&self, vm: &mut Engine) -> Throw {
        let what = match self.s.get(self.at) {
            Some(&c) => {
                let c = String::from_utf16_lossy(&[c]);
                format!("Unexpected token '{c}' in JSON at position {}", self.at)
            }
            None => "Unexpected end of JSON input".into(),
        };
        vm.error(ErrKind::Syntax, &what)
    }

    fn word(&mut self, vm: &mut Engine, word: &str, v: Value) -> Got {
        for c in word.bytes() {
            if self.peek() != u16::from(c) {
                return Err(self.wrong(vm));
            }
            self.at += 1;
        }
        Ok(v)
    }

    fn value(&mut self, vm: &mut Engine) -> Got {
        self.space();
        match self.peek() as u8 {
            _ if self.peek() > 127 => Err(self.wrong(vm)),
            b'{' | b'[' if self.deep == DEEPEST => {
                Err(vm.error(ErrKind::Range, "Maximum call stack size exceeded"))
            }
            b'{' => {
                self.deep += 1;
                self.at += 1;
                let o = vm.new_object();
                vm.temp.push(o);
                let i = o.as_obj().expect("object");
                self.space();
                let mut first = true;
                while self.peek() != u16::from(b'}') {
                    if !first {
                        self.word(vm, ",", o)?;
                        self.space();
                    }
                    first = false;
                    if self.peek() != u16::from(b'"') {
                        return Err(self.wrong(vm));
                    }
                    let key = self.string(vm)?;
                    let key = vm.heap.atom16(&key);
                    self.space();
                    self.word(vm, ":", o)?;
                    let v = self.value(vm)?;
                    match vm.heap.find(vm.heap.obj(i), key) {
                        Some(off) => vm.heap.obj_mut(i).slots[off] = v,
                        None => vm.heap.add_prop(i, key, v),
                    }
                    self.space();
                }
                self.at += 1;
                self.deep -= 1;
                vm.temp.pop();
                Ok(o)
            }
            b'[' => {
                self.deep += 1;
                self.at += 1;
                // Nothing here collects garbage, so a plain list is safe.
                let mut list = Vec::new();
                self.space();
                while self.peek() != u16::from(b']') {
                    if !list.is_empty() {
                        self.word(vm, ",", Value::NULL)?;
                    }
                    list.push(self.value(vm)?);
                    self.space();
                }
                self.at += 1;
                self.deep -= 1;
                Ok(vm.new_array(list))
            }
            b'"' => {
                let s = self.string(vm)?;
                // Short texts come again and again: one copy does.
                Ok(vm.heap.string(&s))
            }
            b't' => self.word(vm, "true", Value::TRUE),
            b'f' => self.word(vm, "false", Value::FALSE),
            b'n' => self.word(vm, "null", Value::NULL),
            _ => self.number(vm),
        }
    }

    fn number(&mut self, vm: &mut Engine) -> Got {
        let from = self.at;
        let digits = |r: &mut Self| {
            let from = r.at;
            while matches!(r.peek(), 48..=57) {
                r.at += 1;
            }
            r.at - from
        };
        if self.peek() == u16::from(b'-') {
            self.at += 1;
        }
        let zero = self.peek() == 48;
        let n = digits(self);
        if n == 0 || (zero && n > 1) {
            self.at -= n.saturating_sub(1);
            return Err(self.wrong(vm));
        }
        if self.peek() == u16::from(b'.') {
            self.at += 1;
            if digits(self) == 0 {
                return Err(self.wrong(vm));
            }
        }
        if matches!(self.peek(), 69 | 101) {
            self.at += 1;
            if matches!(self.peek(), 43 | 45) {
                self.at += 1;
            }
            if digits(self) == 0 {
                return Err(self.wrong(vm));
            }
        }
        let text: String = self.s[from..self.at].iter().map(|&c| c as u8 as char).collect();
        Ok(Value::num(text.parse().unwrap_or(f64::NAN)))
    }

    fn string(&mut self, vm: &mut Engine) -> Got<std::borrow::Cow<'_, [u16]>> {
        self.at += 1;
        let from = self.at;
        while !matches!(self.peek(), 0..32 | 34 | 92) {
            self.at += 1;
        }
        if self.peek() == 34 {
            self.at += 1;
            return Ok(self.s[from..self.at - 1].into());
        }
        let mut out = self.s[from..self.at].to_vec();
        loop {
            let c = self.peek();
            match c {
                34 => {
                    self.at += 1;
                    return Ok(out.into());
                }
                0..32 => return Err(self.wrong(vm)),
                92 => {
                    self.at += 1;
                    let c = self.peek() as u8;
                    let to = match c {
                        b'n' => 10,
                        b't' => 9,
                        b'r' => 13,
                        b'b' => 8,
                        b'f' => 12,
                        b'"' | b'\\' | b'/' => u16::from(c),
                        b'u' => {
                            let mut n = 0;
                            for _ in 0..4 {
                                self.at += 1;
                                let d = char::from_u32(self.peek().into());
                                match d.and_then(|d| d.to_digit(16)) {
                                    Some(d) => n = n * 16 + d as u16,
                                    None => return Err(self.wrong(vm)),
                                }
                            }
                            n
                        }
                        _ => return Err(self.wrong(vm)),
                    };
                    out.push(to);
                    self.at += 1;
                }
                c => {
                    out.push(c);
                    self.at += 1;
                }
            }
        }
    }
}

struct Writer {
    out: Vec<u16>,
    step: Vec<u16>,
    indent: Vec<u16>,
    /// A function that changes values, or the only names to write.
    change: Value,
    only: Option<Vec<Atom>>,
    inside: Vec<u32>,
    to_json: Atom,
}

fn quote(out: &mut Vec<u16>, s: &[u16]) {
    out.push(34);
    for (i, &c) in s.iter().enumerate() {
        let short = match c {
            34 | 92 => c,
            10 => u16::from(b'n'),
            9 => u16::from(b't'),
            13 => u16::from(b'r'),
            8 => u16::from(b'b'),
            12 => u16::from(b'f'),
            _ => 0,
        };
        // Half of a pair alone is no letter: it is written by its number.
        let alone = match c {
            0xD800..0xDC00 => !matches!(s.get(i + 1), Some(0xDC00..0xE000)),
            0xDC00..0xE000 => i == 0 || !matches!(s[i - 1], 0xD800..0xDC00),
            _ => false,
        };
        if short != 0 {
            out.extend([92, short]);
        } else if c < 32 || alone {
            out.extend(format!("\\u{c:04x}").encode_utf16());
        } else {
            out.push(c);
        }
    }
    out.push(34);
}

pub(crate) fn stringify(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let mut only = None;
    let mut change = arg(a, 1);
    if !vm.is_callable(change) {
        if change.is_obj() {
            let mut names = Vec::new();
            for v in vm.list_of(change)? {
                if v.is_str() || v.is_num() || v.is_obj() {
                    let k = vm.key_atom(v)?;
                    if !names.contains(&k) {
                        names.push(k);
                    }
                }
            }
            only = Some(names);
        }
        change = Value::UNDEFINED;
    }
    let mut step = arg(a, 2);
    if let Some(Kind::Boxed(v)) = step.as_obj().map(|i| &vm.heap.obj(i).kind) {
        step = *v;
    }
    let step = if step.is_num() {
        vec![32; step.as_num().clamp(0.0, 10.0) as usize]
    } else if step.is_str() {
        let s = flat_string(vm, step)?;
        s[..s.len().min(10)].to_vec()
    } else {
        Vec::new()
    };
    let to_json = vm.heap.atom("toJSON");
    let mut w = Writer {
        out: Vec::new(),
        step,
        indent: vec![10],
        change,
        only,
        inside: Vec::new(),
        to_json,
    };
    let holder = vm.new_object();
    let empty = vm.heap.atom("");
    vm.heap.add_prop(holder.as_obj().expect("object"), empty, arg(a, 0));
    vm.temp.push(holder);
    let r = w.write(vm, holder, empty, arg(a, 0));
    vm.temp.pop();
    vm.spend(w.out.len())?;
    Ok(if r? { vm.heap.string(&w.out) } else { Value::UNDEFINED })
}

impl Writer {
    /// Writes a value. False if it is nothing JSON has.
    fn write(&mut self, vm: &mut Engine, holder: Value, key: Atom, mut v: Value) -> Got<bool> {
        if v.is_obj() || v.as_big().is_some() {
            let f = vm.get_named(v, self.to_json)?;
            if vm.is_callable(f) {
                let k = vm.heap.key_value(key);
                v = vm.call_value(f, v, &[k])?;
            }
        }
        if self.change != Value::UNDEFINED {
            let k = vm.heap.key_value(key);
            v = vm.call_value(self.change, holder, &[k, v])?;
        }
        if let Some(Kind::Boxed(p)) = v.as_obj().map(|i| &vm.heap.obj(i).kind) {
            v = *p;
        }
        if v.is_num() {
            let n = v.as_num();
            let text = if n.is_finite() { num_to_string(n) } else { "null".into() };
            self.out.extend(text.encode_utf16());
            return Ok(true);
        }
        if let Some(s) = v.as_str() {
            let s = vm.heap.flat(s);
            quote(&mut self.out, &s);
            return Ok(true);
        }
        if v == Value::NULL || v.is_bool() {
            let text = vm.to_rust_string(v)?;
            self.out.extend(text.encode_utf16());
            return Ok(true);
        }
        if v.as_big().is_some() {
            return Err(vm.error(ErrKind::Type, "Do not know how to serialize a BigInt"));
        }
        let Some(i) = v.as_obj().filter(|_| !vm.is_callable(v)) else { return Ok(false) };
        if self.inside.contains(&i) {
            return Err(vm.error(ErrKind::Type, "Converting circular structure to JSON"));
        }
        if self.inside.len() > DEEPEST / 4 {
            return Err(vm.error(ErrKind::Range, "Maximum call stack size exceeded"));
        }
        self.inside.push(i);
        vm.temp.push(v);
        let deeper = self.indent.len();
        self.indent.extend_from_within(..0);
        let step = self.step.clone();
        self.indent.extend(step);
        let a = [v];
        let array = crate::object::array_is(vm, v, &a)? == Value::TRUE;
        let mut any = false;
        self.out.push(u16::from(if array { b'[' } else { b'{' }));
        if array {
            let n = vm.get_named(v, A_LENGTH)?;
            let n = vm.to_number(n)? as u32;
            for k in 0..n {
                self.next(&mut any);
                let x = vm.get_elem(v, Value::num(k.into()))?;
                let key = vm.heap.index_atom(k);
                if !self.write(vm, v, key, x)? {
                    self.out.extend("null".encode_utf16());
                }
            }
        } else {
            let keys = match &self.only {
                Some(only) => only.clone(),
                None => vm.shown_keys(i)?,
            };
            for k in keys {
                let x = vm.get_from(i, k, v)?;
                let (from, had) = (self.out.len(), any);
                self.next(&mut any);
                let name = vm.heap.atoms[k as usize].0.clone();
                quote(&mut self.out, &name);
                self.out.push(58);
                if !self.step.is_empty() {
                    self.out.push(32);
                }
                if !self.write(vm, v, k, x)? {
                    self.out.truncate(from);
                    any = had;
                }
            }
        }
        self.indent.truncate(deeper);
        if any && !self.step.is_empty() {
            self.out.extend_from_slice(&self.indent);
        }
        self.out.push(u16::from(if array { b']' } else { b'}' }));
        self.inside.pop();
        vm.temp.pop();
        Ok(true)
    }

    /// Before each value in an array or object.
    fn next(&mut self, any: &mut bool) {
        if std::mem::replace(any, true) {
            self.out.push(44);
        }
        if !self.step.is_empty() {
            self.out.extend_from_slice(&self.indent);
        }
    }
}
