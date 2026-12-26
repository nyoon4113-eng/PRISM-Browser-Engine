// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `Map`, `Set` and their weak forms: a list of entries in the order they
//! came, and an index of where each key is.

use crate::builtins::arg;
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::value::Value;

type Got = Result<Value, Throw>;

#[derive(Default)]
pub(crate) struct Table {
    /// Each key by its bits, or a string by its atom.
    index: FxMap<u64, u32>,
    /// Entries in order. One that is deleted leaves a gap, so a walk that is
    /// going on does not lose its place.
    pub entries: Vec<Option<(Value, Value)>>,
    pub weak: bool,
    pub set: bool,
}

impl Table {
    /// Keeps the entries whose key passes.
    pub fn retain(&mut self, keep: impl Fn(Value) -> bool) {
        for e in &mut self.entries {
            if e.is_some_and(|(k, _)| !keep(k)) {
                *e = None;
            }
        }
        let entries = &self.entries;
        self.index.retain(|_, i| entries[*i as usize].is_some());
        // Nobody walks a weak map, so its gaps can go.
        let mut to = 0;
        let mut moved = vec![0u32; self.entries.len()];
        for (i, e) in self.entries.iter().enumerate() {
            moved[i] = to;
            to += u32::from(e.is_some());
        }
        self.index.values_mut().for_each(|i| *i = moved[*i as usize]);
        self.entries.retain(Option::is_some);
    }
}

impl Engine {
    /// What a key is found by: equal strings and `0` and `-0` are the same.
    fn table_key(&mut self, k: Value) -> u64 {
        if let Some(s) = k.as_str() {
            let text = self.heap.flat(s);
            return 1 << 63 | 1 << 40 | u64::from(self.heap.atom16(&text));
        }
        if let Some(b) = k.as_big() {
            let text = self.heap.bigs[b as usize].to_string();
            return 1 << 63 | 1 << 41 | u64::from(self.heap.atom(&text));
        }
        if k.is_num() && k.as_num() == 0.0 { 0 } else { k.0 }
    }

    fn table(&mut self, v: Value, what: &str) -> Result<&mut Table, Throw> {
        let ok = v.as_obj().is_some_and(|i| matches!(self.heap.obj(i).kind, Kind::Table(_)));
        if !ok {
            let what = format!("Method {what} called on incompatible receiver");
            return Err(self.error(ErrKind::Type, &what));
        }
        match &mut self.heap.obj_mut(v.as_obj().expect("object")).kind {
            Kind::Table(t) => Ok(t),
            _ => unreachable!("checked"),
        }
    }
}

/// `new Map()` and the others, still empty.
pub(crate) fn make(vm: &mut Engine, weak: bool, set: bool) -> Value {
    let t = Table { weak, set, ..Table::default() };
    let proto = vm.intr.tables[usize::from(weak) * 2 + usize::from(set)];
    vm.heap.new_obj(proto, Kind::Table(Box::new(t)))
}

pub(crate) fn get(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let k = vm.table_key(arg(a, 0));
    let t = vm.table(this, "get")?;
    let at = t.index.get(&k).and_then(|&i| t.entries[i as usize]);
    Ok(at.map_or(Value::UNDEFINED, |e| e.1))
}

pub(crate) fn has(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let k = vm.table_key(arg(a, 0));
    let t = vm.table(this, "has")?;
    Ok(Value::bool(t.index.contains_key(&k)))
}

/// `map.set(key, value)` and `set.add(value)`.
pub(crate) fn put(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let (key, k) = (arg(a, 0), vm.table_key(arg(a, 0)));
    let t = vm.table(this, "set")?;
    let v = if t.set { key } else { arg(a, 1) };
    if t.weak && !key.is_obj() && key.as_sym().is_none() {
        return Err(vm.error(ErrKind::Type, "Invalid value used as weak map key"));
    }
    match t.index.get(&k) {
        Some(&i) => {
            if !t.set {
                t.entries[i as usize] = Some((key, v));
            }
        }
        None => {
            t.index.insert(k, t.entries.len() as u32);
            let key = if key.is_num() && key.as_num() == 0.0 { Value::num(0.0) } else { key };
            t.entries.push(Some((key, v)));
            vm.heap.bytes += 40;
        }
    }
    Ok(this)
}

pub(crate) fn delete(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let k = vm.table_key(arg(a, 0));
    let t = vm.table(this, "delete")?;
    let Some(i) = t.index.remove(&k) else { return Ok(Value::FALSE) };
    t.entries[i as usize] = None;
    // A queue made of a map must not grow for ever.
    if t.index.is_empty() && t.entries.len() > 32 {
        t.entries.iter_mut().for_each(|e| *e = None);
    }
    Ok(Value::TRUE)
}

pub(crate) fn clear(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    let t = vm.table(this, "clear")?;
    t.index.clear();
    t.entries.iter_mut().for_each(|e| *e = None);
    Ok(Value::UNDEFINED)
}

pub(crate) fn size(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    let n = vm.table(this, "size")?.index.len();
    Ok(Value::num(n as f64))
}

/// For the walks in the library: the first entry at or after place `a[0]`,
/// as the place after it. Its key and value go in the array `a[1]`.
pub(crate) fn after(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let from = vm.to_number(arg(a, 1))? as usize;
    let t = vm.table(arg(a, 0), "next")?;
    let Some(n) = (from..t.entries.len()).find(|&i| t.entries[i].is_some()) else {
        return Ok(Value::num(-1.0));
    };
    let (k, v) = t.entries[n].expect("found");
    let out = arg(a, 2).as_obj().expect("an array");
    if let Kind::Array(e) = &mut vm.heap.obj_mut(out).kind {
        (e[0], e[1]) = (k, v);
    }
    Ok(Value::num((n + 1) as f64))
}
