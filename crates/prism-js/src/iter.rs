// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Going through things: what `for-of`, `...` and `[a, b] = c` use.
//!
//! An array is walked by its index, with no `next()` calls and no
//! `{ value, done }` objects, as long as nobody changed how arrays iterate.

use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::pause::How;
use crate::value::Value;

type Got<T = Value> = Result<T, Throw>;

/// A walk in progress.
pub(crate) struct Iter {
    /// The array, or the iterator.
    pub from: Value,
    /// The iterator's `next`, or [`Value::HOLE`] for an array.
    pub next: Value,
    at: usize,
    pub done: bool,
}

impl Engine {
    fn iter_mut(&mut self, it: Value) -> &mut Iter {
        match &mut self.heap.obj_mut(it.as_obj().expect("a walk")).kind {
            Kind::Iter(it) => it,
            _ => unreachable!("not a walk"),
        }
    }

    /// Whether `v` is an array that is walked by its index.
    pub(crate) fn plain_array(&self, v: Value) -> Option<u32> {
        let i = v.as_obj()?;
        let o = self.heap.obj(i);
        let usual = matches!(o.kind, Kind::Array(_)) && o.proto == self.intr.array;
        (usual && o.shape == 0 && self.arrays_usual).then_some(i)
    }

    /// Starts to walk `v`. `how` is 0 for its values, 1 for its names (as
    /// `for-in` does) and 2 for values that are waited for.
    pub(crate) fn get_iter(&mut self, v: Value, how: usize) -> Got {
        let walk = |vm: &mut Engine, from, next| {
            let it = Iter { from, next, at: 0, done: false };
            vm.heap.new_obj(Value::NULL, Kind::Iter(Box::new(it)))
        };
        if how == 1 {
            let keys = self.all_keys(v)?;
            let list = keys.into_iter().map(|k| self.heap.atom_value(k)).collect();
            let list = self.new_array(list);
            let it = walk(self, list, Value::HOLE);
            // A name that is deleted on the way is passed over.
            if v.is_obj() {
                self.heap.obj_mut(it.as_obj().expect("a walk")).slots.push(v);
            }
            return Ok(it);
        }
        if how == 0 && self.plain_array(v).is_some() {
            return Ok(walk(self, v, Value::HOLE));
        }
        let mut wrap = false;
        let mut f = Value::UNDEFINED;
        if how == 2 {
            f = self.get_named(v, S_ASYNC_ITERATOR)?;
            wrap = f.is_nullish();
        }
        if f.is_nullish() {
            f = if v.is_nullish() { v } else { self.get_named(v, S_ITERATOR)? };
        }
        if !self.is_callable(f) {
            let what = format!("{} is not iterable", self.describe(v));
            return Err(self.error(ErrKind::Type, &what));
        }
        let mut from = self.call_value(f, v, &[])?;
        if !from.is_obj() {
            return Err(self.error(ErrKind::Type, "the result of [Symbol.iterator]() is no object"));
        }
        if wrap {
            let f = self.lib("asyncFrom")?;
            from = self.call_value(f, Value::UNDEFINED, &[from])?;
        }
        self.temp.push(from);
        let next = self.get_named(from, A_NEXT);
        self.temp.pop();
        Ok(walk(self, from, next?))
    }

    /// The next value, or `None` at the end.
    pub(crate) fn iter_next(&mut self, it: Value) -> Got<Option<Value>> {
        let i = it.as_obj().expect("a walk");
        loop {
            let w = self.iter_mut(it);
            if w.done {
                return Ok(None);
            }
            let (from, next, at) = (w.from, w.next, w.at);
            if next != Value::HOLE {
                let r = self.call_value(next, from, &[]);
                let r = r.and_then(|r| match r.is_obj() {
                    true => Ok(r),
                    false => {
                        let what = format!("Iterator result {} is not an object", self.describe(r));
                        Err(self.error(ErrKind::Type, &what))
                    }
                });
                let step = r.and_then(|r| {
                    let done = self.get_named(r, A_DONE)?;
                    match self.truthy(done) {
                        true => Ok(None),
                        false => self.get_named(r, A_VALUE).map(Some),
                    }
                });
                if !matches!(step, Ok(Some(_))) {
                    self.iter_mut(it).done = true;
                }
                return step;
            }
            w.at += 1;
            let Kind::Array(e) = &self.heap.obj(from.as_obj().expect("an array")).kind else {
                return Ok(None);
            };
            let Some(&v) = e.get(at) else {
                self.iter_mut(it).done = true;
                return Ok(None);
            };
            // `for-in`: is the name still there?
            if let Some(&on) = self.heap.obj(i).slots.first()
                && self.has_property(on, v)? == Value::FALSE
            {
                continue;
            }
            return Ok(Some(if v == Value::HOLE { Value::UNDEFINED } else { v }));
        }
    }

    /// Ends a walk before its end. With `quiet`, as an error is on its way,
    /// another one is not heard of.
    pub(crate) fn iter_close(&mut self, it: Value, quiet: bool) -> Got<()> {
        let w = self.iter_mut(it);
        if std::mem::replace(&mut w.done, true) || w.next == Value::HOLE {
            return Ok(());
        }
        let from = w.from;
        let r = self.get_named(from, A_RETURN).and_then(|f| match f.is_nullish() {
            true => Ok(Value::UNDEFINED),
            false => self.call_value(f, from, &[]),
        });
        match r {
            Err(e @ Throw::Abort(_)) => Err(e),
            Err(e) if !quiet => Err(e),
            _ => Ok(()),
        }
    }

    /// Adds everything `v` holds (or a walk still has) to the array `arr`.
    pub(crate) fn push_all(&mut self, arr: Value, v: Value) -> Got<()> {
        if let Some(i) = self.plain_array(v) {
            let Kind::Array(e) = &self.heap.obj(i).kind else { unreachable!() };
            let plain = |&v: &Value| if v == Value::HOLE { Value::UNDEFINED } else { v };
            let list: Vec<Value> = e.iter().map(plain).collect();
            self.spend(list.len())?;
            self.heap.bytes += list.len() * 8;
            let i = arr.as_obj().expect("array");
            if let Kind::Array(e) = &mut self.heap.obj_mut(i).kind {
                e.extend(list);
            }
            self.heap.sync(i);
            return Ok(());
        }
        let walk = v.as_obj().is_some_and(|i| matches!(self.heap.obj(i).kind, Kind::Iter(_)));
        let it = if walk { v } else { self.get_iter(v, 0)? };
        self.temp.extend([it, arr]);
        let r = loop {
            match self.iter_next(it).and_then(|v| self.spend(64).map(|()| v)) {
                Ok(Some(v)) => self.literal_push(arr, v),
                Ok(None) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        self.temp.truncate(self.temp.len() - 2);
        r
    }

    /// Everything `v` holds.
    pub(crate) fn all_of(&mut self, v: Value) -> Got<Vec<Value>> {
        let arr = self.new_array(Vec::new());
        self.push_all(arr, v)?;
        self.list_of(arr)
    }

    /// One step of `yield*`: passes on what was sent. Gives the inner
    /// iterator's answer.
    pub(crate) fn delegate(&mut self, it: Value, v: Value, how: How) -> Got {
        let w = self.iter_mut(it);
        let (from, next, at) = (w.from, w.next, w.at);
        if next == Value::HOLE {
            if how == How::Throw {
                return Err(Throw::Value(v));
            }
            if how == How::Return {
                return Ok(self.iter_step(v, true));
            }
            let _ = at;
            return Ok(match self.iter_next(it)? {
                Some(v) => self.iter_step(v, false),
                None => self.iter_step(Value::UNDEFINED, true),
            });
        }
        let (f, name) = match how {
            How::Next => return self.call_value(next, from, &[v]),
            How::Return => (self.get_named(from, A_RETURN)?, "return"),
            How::Throw => (self.get_named(from, A_THROW)?, "throw"),
        };
        if !f.is_nullish() {
            return self.call_value(f, from, &[v]);
        }
        if name == "return" {
            return Ok(self.iter_step(v, true));
        }
        self.iter_close(it, true)?;
        Err(self.error(ErrKind::Type, "The iterator does not provide a 'throw' method"))
    }
}

/// What the instructions for objects and patterns do.
impl Engine {
    pub(crate) fn rest_args(&mut self, all: Value, n: usize) -> Value {
        let list = match &self.heap.obj(all.as_obj().expect("the arguments")).kind {
            Kind::Array(e) => e.get(n..).unwrap_or(&[]).to_vec(),
            _ => Vec::new(),
        };
        self.new_array(list)
    }

    pub(crate) fn need_object(&mut self, v: Value) -> Got<()> {
        if v.is_nullish() {
            let what = format!("Cannot destructure '{}' as it is not an object", self.describe(v));
            return Err(self.error(ErrKind::Type, &what));
        }
        Ok(())
    }

    /// Defines a property of an object literal, which is new and plain.
    #[inline]
    pub(crate) fn init_prop(&mut self, o: Value, key: Atom, v: Value) {
        let i = o.as_obj().expect("object");
        match self.heap.find(self.heap.obj(i), key) {
            None => self.heap.add_prop(i, key, v),
            Some(_) => {
                let _ = self.define(i, key, v, PLAIN);
            }
        }
    }

    /// `o.key = v`, which in strict code fails aloud.
    #[inline(never)]
    pub(crate) fn set_op(&mut self, o: Value, key: Atom, v: Value, strict: bool) -> Got<()> {
        let Some(i) = o.as_obj() else { return self.set_named(o, key, v) };
        if !self.set_on(i, key, v, o)? && strict {
            let name = self.heap.atom_text(key);
            let what = format!("Cannot assign to read only property '{name}' of object");
            return Err(self.error(ErrKind::Type, &what));
        }
        Ok(())
    }

    pub(crate) fn define_op(&mut self, o: Value, k: Value, v: Value, how: usize) -> Got<()> {
        let i = o.as_obj().expect("object");
        let key = self.key_atom(k)?;
        // A function whose name was not known when it was compiled gets it now.
        if let Some(f) = v.as_obj()
            && let Kind::Closure { func, .. } = &self.heap.obj(f).kind
            && func.name.is_empty()
            && self.heap.find(self.heap.obj(f), A_NAME).is_none()
        {
            let name = match self.heap.is_name(key) {
                true => self.heap.atom_text(key),
                false => format!("[{}]", self.heap.atom_text(key)),
            };
            let name = self.str_value(&name);
            self.heap.add_with(f, A_NAME, name, CONFIG);
        }
        let flags = if how & 4 != 0 { PLAIN } else { HIDDEN };
        let ok = match how & 3 {
            0 => self.define(i, key, v, flags)?,
            1 => self.define_accessor(i, key, Some(v), None, flags)?,
            _ => self.define_accessor(i, key, None, Some(v), flags)?,
        };
        if !ok {
            let what = format!("Cannot redefine property: {}", self.heap.atom_text(key));
            return Err(self.error(ErrKind::Type, &what));
        }
        Ok(())
    }

    /// Copies what `from` itself has and shows to `to`, but for some keys.
    pub(crate) fn copy_props(&mut self, to: Value, from: Value, but: &[Atom]) -> Got<()> {
        if from.is_nullish() || from.is_num() || from.is_bool() {
            return Ok(());
        }
        let from = self.to_object(from)?;
        let (i, to) = (from.as_obj().expect("object"), to.as_obj().expect("object"));
        self.temp.push(from);
        let mut run = || {
            for k in self.own_keys(i)? {
                if but.contains(&k) {
                    continue;
                }
                let Some(p) = self.own_prop(i, k)?.filter(|p| p.flags & SHOWN != 0) else {
                    continue;
                };
                let proxy = matches!(self.heap.obj(i).kind, Kind::Proxy { .. });
                let v = match p.flags & ACCESSOR != 0 || proxy {
                    true => self.get_from(i, k, from)?,
                    false => p.value,
                };
                self.define(to, k, v, PLAIN)?;
            }
            Ok(())
        };
        let r = run();
        self.temp.pop();
        r
    }

    pub(crate) fn rest_props(&mut self, from: Value, taken: Value) -> Got {
        let mut but = Vec::new();
        for k in self.list_of(taken)? {
            but.push(self.key_atom(k)?);
        }
        let o = self.new_object();
        self.temp.push(o);
        let r = self.copy_props(o, from, &but);
        self.temp.pop();
        r.map(|()| o)
    }

    pub(crate) fn delete_op(&mut self, o: Value, k: Value, strict: bool) -> Got {
        self.need_object(o)?;
        let key = self.key_atom(k)?;
        let gone = self.delete(o, key)?;
        if !gone && strict {
            let what = format!("Cannot delete property '{}'", self.heap.atom_text(key));
            return Err(self.error(ErrKind::Type, &what));
        }
        Ok(Value::bool(gone))
    }

    pub(crate) fn delegate_op(&mut self, it: Value, v: Value, how: Value) -> Got {
        let how = match how.as_num() {
            1.0 => How::Return,
            2.0 => How::Throw,
            _ => How::Next,
        };
        self.delegate(it, v, how)
    }

    pub(crate) fn call_spread(
        &mut self,
        st: crate::engine::At,
        dst: usize,
        f: Value,
        this: Value,
        list: Value,
        new: bool,
    ) -> Got<crate::engine::Go> {
        self.frames.last_mut().expect("caller").pc = st.pc;
        let args = self.list_of(list)?;
        if new && !self.is_constructor(f) {
            let what = format!("{} is not a constructor", self.describe(f));
            return Err(self.error(ErrKind::Type, &what));
        }
        self.call_list(st, dst, f, this, args, new.then_some(f))
    }

    pub(crate) fn super_get(&mut self, home: Value, k: Value, this: Value) -> Got {
        let key = self.key_atom(k)?;
        match self.proto_of(home.as_obj().expect("object"))?.as_obj() {
            Some(p) => self.get_from(p, key, this),
            None => Ok(Value::UNDEFINED),
        }
    }

    /// What the caller of a generator gets for a pause (see `Op::Yield`).
    pub(crate) fn yielded(&mut self, v: Value, what: usize) -> Value {
        match what {
            // A step of `yield*` goes on as it came.
            2 => v,
            1 => {
                let o = self.iter_step(v, false);
                let k = self.heap.atom("wait");
                self.heap.add_prop(o.as_obj().expect("object"), k, Value::TRUE);
                o
            }
            _ => self.iter_step(v, false),
        }
    }

    /// One of the library's functions.
    pub(crate) fn lib(&mut self, name: &str) -> Got {
        let k = self.heap.atom(name);
        self.get_named(self.library, k)
    }

    /// `import(address)`
    pub(crate) fn import(&mut self, address: Value, meta: Value) -> Got {
        let f = self.lib("import")?;
        self.call_value(f, Value::UNDEFINED, &[address, meta])
    }
}
