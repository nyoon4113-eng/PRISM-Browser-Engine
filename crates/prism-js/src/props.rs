// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Objects and their properties: reading, writing, defining and deleting
//! them, through prototypes, getters, setters and proxies.

use crate::convert;
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::value::Value;

/// What a property is: its value (or the [`Kind::Accessor`] behind it) and
/// what can be done with it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Prop {
    pub value: Value,
    pub flags: u8,
}

type Got<T = Value> = Result<T, Throw>;

impl Engine {
    /// A property `i` itself has. Kinds of object that work some out
    /// instead of storing them answer here too.
    pub(crate) fn own_prop(&mut self, i: u32, key: Atom) -> Got<Option<Prop>> {
        let o = self.heap.obj(i);
        if let Some((off, flags)) = self.heap.find_with(o, key) {
            return Ok(Some(Prop { value: o.slots[off], flags }));
        }
        let has = |value, flags| Ok(Some(Prop { value, flags }));
        match &o.kind {
            Kind::Plain | Kind::Scope { .. } | Kind::Accessor { .. } => Ok(None),
            Kind::Array(e) => {
                if key == A_LENGTH {
                    return has(Value::num(e.len() as f64), if o.frozen { 0 } else { WRITE });
                }
                if key == A_LENGTH {
                    return has(Value::num(e.len() as f64), HIDDEN);
                }
                let flags = if o.frozen { SHOWN } else { PLAIN };
                match self.heap.index_of(key).and_then(|n| e.get(n as usize)) {
                    Some(&v) if v != Value::HOLE => has(v, flags),
                    _ => Ok(None),
                }
            }
            Kind::Closure { func, .. } => match key {
                A_NAME => {
                    let name = func.name.clone();
                    let v = self.str_value(&name);
                    has(v, CONFIG)
                }
                A_LENGTH => has(Value::num(func.length as f64), CONFIG),
                A_PROTOTYPE if !func.method || func.kind.is_generator() => {
                    // Made the first time someone asks for it.
                    let (func, p) = (func.clone(), self.new_object());
                    let j = p.as_obj().expect("object");
                    if func.kind.is_generator() {
                        self.heap.set_proto(j, self.intr.gen_proto(func.kind));
                    } else {
                        self.heap.add_with(j, A_CONSTRUCTOR, Value::obj(i), HIDDEN);
                    }
                    self.heap.add_with(i, A_PROTOTYPE, p, WRITE);
                    has(p, WRITE)
                }
                _ => Ok(None),
            },
            Kind::Native(id) | Kind::Held(id, _) => {
                let n = &crate::builtins::NATIVES[*id as usize];
                match key {
                    A_NAME => {
                        let v = self.str_value(n.name);
                        has(v, CONFIG)
                    }
                    A_LENGTH => has(Value::num(n.len as f64), CONFIG),
                    _ => Ok(None),
                }
            }
            Kind::Boxed(p) => {
                let Some(s) = p.as_str() else { return Ok(None) };
                if key == A_LENGTH {
                    return has(Value::num(self.heap.str_len(s) as f64), 0);
                }
                let Some(n) = self.heap.index_of(key) else { return Ok(None) };
                match self.heap.flat(s).get(n as usize) {
                    Some(&u) => {
                        let v = self.heap.string(&[u]);
                        has(v, SHOWN)
                    }
                    None => Ok(None),
                }
            }
            Kind::View(v) => match self.heap.index_of(key) {
                Some(n) => {
                    let v = *v;
                    Ok(self.view_get(&v, n as usize).map(|value| Prop { value, flags: PLAIN }))
                }
                None => Ok(None),
            },
            Kind::List(_) => {
                if key == A_LENGTH {
                    let n = self.list_items(i).len();
                    return has(Value::num(n as f64), CONFIG);
                }
                let Some(n) = self.heap.index_of(key) else { return Ok(None) };
                match self.list_items(i).get(n as usize) {
                    Some(&node) => {
                        let value = self.node_value(node);
                        has(value, SHOWN | CONFIG)
                    }
                    None => Ok(None),
                }
            }
            Kind::Node(node, view) => {
                let (node, view) = (*node, *view);
                Ok(self.node_prop(node, view, key)?.map(|value| Prop { value, flags: PLAIN }))
            }
            Kind::Proxy { .. } => {
                let Some((trap, handler, target)) = self.trap(i, "getOwnPropertyDescriptor")?
                else {
                    return self.own_prop(self.proxy_target(i), key);
                };
                let k = self.heap.key_value(key);
                let d = self.call_value(trap, handler, &[target, k])?;
                match d.is_obj() {
                    true => self.read_descriptor(d).map(|d| Some(d.finish())),
                    false => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    /// Looks up a property on an object and its prototypes. For one with a
    /// getter, that is its [`Kind::Accessor`].
    pub(crate) fn find_prop(&mut self, mut i: u32, key: Atom) -> Got<Option<Prop>> {
        loop {
            if let Kind::Proxy { .. } = self.heap.obj(i).kind {
                let receiver = Value::obj(i);
                if !self.proxy_has(i, key)? {
                    return Ok(None);
                }
                let value = self.proxy_get(i, key, receiver)?;
                return Ok(Some(Prop { value, flags: PLAIN }));
            }
            if let Some(p) = self.own_prop(i, key)? {
                return Ok(Some(p));
            }
            match self.heap.obj(i).proto.as_obj() {
                Some(p) => i = p,
                None => return Ok(None),
            }
        }
    }

    /// The value of object `i`'s property, asked by `receiver`.
    pub(crate) fn get_from(&mut self, mut i: u32, key: Atom, receiver: Value) -> Got {
        loop {
            // The usual case, without the cost of the full one.
            let o = self.heap.obj(i);
            if let Some((off, flags)) = self.heap.find_with(o, key) {
                let v = o.slots[off];
                return if flags & ACCESSOR == 0 { Ok(v) } else { self.run_getter(v, receiver) };
            }
            if !matches!(o.kind, Kind::Plain) {
                if let Kind::Proxy { .. } = o.kind {
                    return self.proxy_get(i, key, receiver);
                }
                if let Some(p) = self.own_prop(i, key)? {
                    return if p.flags & ACCESSOR == 0 {
                        Ok(p.value)
                    } else {
                        self.run_getter(p.value, receiver)
                    };
                }
            }
            match self.heap.obj(i).proto.as_obj() {
                Some(p) => i = p,
                None if receiver == self.global => return Ok(self.by_id(key)),
                None => return Ok(Value::UNDEFINED),
            }
        }
    }

    /// The element of the page with this id: scripts know it by its name,
    /// unless they have another thing of that name.
    #[cold]
    pub(crate) fn by_id(&mut self, name: Atom) -> Value {
        if !self.window.open {
            return Value::UNDEFINED;
        }
        let name = self.heap.atom_text(name).to_string();
        match self.page(crate::host::Ask::ById(&name)) {
            crate::host::Answer::Node(n) => self.node_value(n),
            _ => Value::UNDEFINED,
        }
    }

    fn accessor(&self, v: Value) -> (Value, Value) {
        match self.heap.obj(v.as_obj().expect("an accessor")).kind {
            Kind::Accessor { get, set } => (get, set),
            _ => (Value::UNDEFINED, Value::UNDEFINED),
        }
    }

    #[inline(never)]
    pub(crate) fn run_getter(&mut self, accessor: Value, receiver: Value) -> Got {
        match self.accessor(accessor).0 {
            Value::UNDEFINED => Ok(Value::UNDEFINED),
            f => self.call_value(f, receiver, &[]),
        }
    }

    /// The object whose methods a primitive has.
    fn home_of(&mut self, v: Value, key: Atom) -> Got<u32> {
        let i = &self.intr;
        let home = if v.is_str() {
            i.string
        } else if v.is_num() {
            i.number
        } else if v.is_bool() {
            i.boolean
        } else if v.as_sym().is_some() {
            i.symbol
        } else if v.as_big().is_some() {
            i.bigint
        } else {
            let (what, k) = (self.describe(v), self.heap.atom_text(key));
            let what = format!("Cannot read properties of {what} (reading '{k}')");
            return Err(self.error(ErrKind::Type, &what));
        };
        Ok(home.as_obj().expect("object"))
    }

    /// `v.key`
    #[inline(never)]
    pub(crate) fn get_named(&mut self, v: Value, key: Atom) -> Got {
        if let Some(i) = v.as_obj() {
            return self.get_from(i, key, v);
        }
        if let Some(s) = v.as_str() {
            if key == A_LENGTH {
                return Ok(Value::num(self.heap.str_len(s) as f64));
            }
            if let Some(n) = self.heap.index_of(key) {
                return Ok(match self.heap.flat(s).get(n as usize) {
                    Some(&u) => self.heap.string(&[u]),
                    None => Value::UNDEFINED,
                });
            }
        }
        let home = self.home_of(v, key)?;
        self.get_from(home, key, v)
    }

    /// `v.key = val`
    #[inline(never)]
    pub(crate) fn set_named(&mut self, v: Value, key: Atom, val: Value) -> Got<()> {
        let Some(i) = v.as_obj() else {
            if v.is_nullish() {
                let (what, k) = (self.describe(v), self.heap.atom_text(key));
                let what = format!("Cannot set properties of {what} (setting '{k}')");
                return Err(self.error(ErrKind::Type, &what));
            }
            return Ok(());
        };
        self.set_on(i, key, val, v).map(|_| ())
    }

    /// Sets a property found from object `i` up, for `receiver`. False when
    /// it may not be set.
    pub(crate) fn set_on(&mut self, i: u32, key: Atom, val: Value, receiver: Value) -> Got<bool> {
        let own = Value::obj(i) == receiver;
        // A function's `prototype` is made when it is first needed.
        if key == A_PROTOTYPE && matches!(self.heap.obj(i).kind, Kind::Closure { .. }) {
            self.own_prop(i, key)?;
        }
        let mut at = i;
        loop {
            let o = self.heap.obj(at);
            if let Some((off, flags)) = self.heap.find_with(o, key) {
                if flags & ACCESSOR != 0 {
                    let set = self.accessor(o.slots[off]).1;
                    if set == Value::UNDEFINED {
                        return Ok(false);
                    }
                    self.call_value(set, receiver, &[val])?;
                    return Ok(true);
                }
                if flags & WRITE == 0 {
                    return Ok(false);
                }
                if own && at == i {
                    self.heap.obj_mut(i).slots[off] = val;
                    return Ok(true);
                }
                break;
            }
            match o.kind {
                Kind::Plain => {}
                Kind::Proxy { .. } => return self.proxy_set(at, key, val, receiver),
                Kind::Node(node, view) if at == i => {
                    if self.set_node_prop(node, view, key, val)? {
                        return Ok(true);
                    }
                }
                Kind::Array(_) if at == i && own => {
                    if key == A_LENGTH {
                        if o.frozen {
                            return Ok(false);
                        }
                        return self.set_length(i, val).map(|()| true);
                    }
                    if let Some(n) = self.heap.index_of(key) {
                        self.set_elem(receiver, Value::num(n.into()), val)?;
                        return Ok(true);
                    }
                }
                Kind::View(v) if at == i => {
                    if let Some(n) = self.heap.index_of(key) {
                        return self.view_set(&v, n as usize, val).map(|()| true);
                    }
                }
                // A text's length and letters stay.
                Kind::Boxed(p) if p.is_str() => {
                    if !matches!(self.own_prop(at, key), Ok(None)) {
                        return Ok(false);
                    }
                }
                Kind::Closure { .. } | Kind::Native(_) | Kind::Held(..)
                    if key == A_NAME || key == A_LENGTH =>
                {
                    return Ok(false);
                }
                _ => {}
            }
            match self.heap.obj(at).proto.as_obj() {
                Some(p) => at = p,
                None => break,
            }
        }
        if own {
            if self.heap.obj(i).closed {
                return Ok(false);
            }
            self.heap.add_prop(i, key, val);
            return Ok(true);
        }
        let Some(r) = receiver.as_obj() else { return Ok(false) };
        // The receiver is another object (`super.x = 1`, `Reflect.set`): it
        // gets the property, whatever `i` has.
        match self.own_prop(r, key)? {
            Some(p) if p.flags & ACCESSOR != 0 || p.flags & WRITE == 0 => Ok(false),
            Some(p) => self.define(r, key, val, p.flags),
            None => self.define(r, key, val, PLAIN),
        }
    }

    /// Gives object `i` a property of its own, whatever its prototypes say.
    /// False when it may not have it.
    pub(crate) fn define(&mut self, i: u32, key: Atom, val: Value, flags: u8) -> Got<bool> {
        if let Kind::Proxy { .. } = self.heap.obj(i).kind {
            let d = Prop { value: val, flags };
            return self.proxy_define(i, key, d);
        }
        let old = self.heap.find_with(self.heap.obj(i), key);
        if let Some((off, was)) = old {
            if was & CONFIG == 0 {
                // It stays as it is, but a value that can change may.
                let same = was & ACCESSOR == flags & ACCESSOR && was & SHOWN == flags & SHOWN;
                let now = self.heap.obj(i).slots[off];
                let ok = same
                    && flags & CONFIG == 0
                    && (was & WRITE != 0 || (flags & WRITE == 0 && self.same_value(now, val)));
                if !ok {
                    return Ok(false);
                }
            }
            if was != flags {
                self.heap.reflag(i, |k, f| if k == key { flags } else { f });
                if i == self.global_index() && flags & (ACCESSOR | WRITE) != WRITE {
                    self.forget_globals();
                }
            }
            self.heap.obj_mut(i).slots[off] = val;
            return Ok(true);
        }
        if let Some(n) = self.heap.index_of(key)
            && flags & ACCESSOR == 0
            && matches!(self.heap.obj(i).kind, Kind::Array(_))
        {
            if self.heap.obj(i).frozen {
                return Ok(false);
            }
            self.set_elem(Value::obj(i), Value::num(n.into()), val)?;
            return Ok(true);
        }
        if key == A_LENGTH && matches!(self.heap.obj(i).kind, Kind::Array(_)) {
            self.set_length(i, val)?;
            // A length that cannot change means no new elements.
            if flags & WRITE == 0 {
                self.heap.obj_mut(i).closed = true;
            }
            return Ok(true);
        }
        if self.heap.obj(i).closed {
            return Ok(false);
        }
        self.heap.add_with(i, key, val, flags);
        Ok(true)
    }

    /// Defines a getter or setter, beside the other one if it is there.
    pub(crate) fn define_accessor(
        &mut self,
        i: u32,
        key: Atom,
        get: Option<Value>,
        set: Option<Value>,
        flags: u8,
    ) -> Got<bool> {
        let old = match self.own_prop(i, key)? {
            Some(p) if p.flags & ACCESSOR != 0 => self.accessor(p.value),
            _ => (Value::UNDEFINED, Value::UNDEFINED),
        };
        let kind = Kind::Accessor { get: get.unwrap_or(old.0), set: set.unwrap_or(old.1) };
        let a = self.heap.new_obj(Value::NULL, kind);
        self.temp.push(a);
        let r = self.define(i, key, a, (flags & !WRITE) | ACCESSOR);
        self.temp.pop();
        r
    }

    /// `delete obj.key`. False when it may not go.
    pub(crate) fn delete(&mut self, obj: Value, key: Atom) -> Got<bool> {
        let Some(i) = obj.as_obj() else { return Ok(true) };
        if let Some((_, flags)) = self.heap.find_with(self.heap.obj(i), key) {
            if flags & CONFIG == 0 {
                return Ok(false);
            }
            self.heap.remove_prop(i, key);
            if i == self.global_index() {
                self.forget_globals();
            }
            return Ok(true);
        }
        let index = self.heap.index_of(key);
        if self.heap.obj(i).frozen {
            return Ok(index.is_none());
        }
        match &mut self.heap.obj_mut(i).kind {
            Kind::Array(e) if index.is_some_and(|n| (n as usize) < e.len()) => {
                e[index.expect("an index") as usize] = Value::HOLE;
                Ok(true)
            }
            Kind::Array(_) => Ok(key != A_LENGTH),
            Kind::Boxed(p) if p.is_str() => Ok(matches!(self.own_prop(i, key), Ok(None))),
            Kind::Node(node, crate::node::View::Data) => {
                let node = *node;
                self.remove_data(node, key)?;
                Ok(true)
            }
            Kind::Proxy { .. } => match self.trap(i, "deleteProperty")? {
                Some((trap, handler, target)) => {
                    let k = self.heap.key_value(key);
                    let r = self.call_value(trap, handler, &[target, k])?;
                    Ok(self.truthy(r))
                }
                None => self.delete(Value::obj(self.proxy_target(i)), key),
            },
            _ => Ok(true),
        }
    }

    /// Every name and symbol an object itself has: array indexes first and
    /// in order, then names, then symbols.
    pub(crate) fn own_keys(&mut self, i: u32) -> Got<Vec<Atom>> {
        let mut first: Vec<Atom> = Vec::new();
        let o = self.heap.obj(i);
        match &o.kind {
            Kind::Array(e) => {
                let there = |(n, v): (usize, &Value)| (*v != Value::HOLE).then_some(n as u32);
                let list: Vec<u32> = e.iter().enumerate().filter_map(there).collect();
                self.spend(list.len())?;
                first = list.into_iter().map(|n| self.heap.index_atom(n)).collect();
            }
            Kind::Boxed(p) if p.is_str() => {
                let n = self.heap.str_len(p.as_str().expect("string"));
                first = (0..n as u32).map(|n| self.heap.index_atom(n)).collect();
            }
            Kind::View(v) => {
                let n = self.view_len(v);
                first = (0..n as u32).map(|n| self.heap.index_atom(n)).collect();
            }
            Kind::List(_) => {
                let n = self.list_items(i).len();
                first = (0..n as u32).map(|n| self.heap.index_atom(n)).collect();
            }
            Kind::Node(node, view) => {
                let (node, view) = (*node, *view);
                first = self.node_keys(node, view)?;
            }
            Kind::Closure { func, .. } => {
                let (method, gen_) = (func.method, func.kind.is_generator());
                first.extend([A_LENGTH, A_NAME]);
                if !method || gen_ {
                    self.own_prop(i, A_PROTOTYPE)?;
                }
            }
            Kind::Native(_) | Kind::Held(..) => first.extend([A_LENGTH, A_NAME]),
            Kind::Proxy { .. } => {
                let Some((trap, handler, target)) = self.trap(i, "ownKeys")? else {
                    return self.own_keys(self.proxy_target(i));
                };
                let list = self.call_value(trap, handler, &[target])?;
                let mut out = Vec::new();
                for v in self.list_of(list)? {
                    out.push(self.key_atom(v)?);
                }
                return Ok(out);
            }
            _ => {}
        }
        let array = matches!(self.heap.obj(i).kind, Kind::Array(_));
        let text = matches!(self.heap.obj(i).kind, Kind::Boxed(p) if p.is_str());
        let mut keys = self.heap.keys(self.heap.obj(i));
        keys.retain(|&k| !self.heap.is_private(k) && !first.contains(&k));
        let index = |k: Atom| self.heap.index_of(k);
        if keys.iter().any(|&k| index(k).is_some()) {
            keys.sort_by_key(|&k| index(k).map_or(u64::MAX, u64::from));
        }
        if array || text {
            keys.insert(0, A_LENGTH);
        }
        first.extend(keys.iter().copied().filter(|&k| self.heap.is_name(k)));
        first.extend(keys.iter().copied().filter(|&k| !self.heap.is_name(k)));
        Ok(first)
    }

    /// The names `Object.keys` gives: those that show and are no symbols.
    pub(crate) fn shown_keys(&mut self, i: u32) -> Got<Vec<Atom>> {
        let mut out = Vec::new();
        for k in self.own_keys(i)? {
            if self.heap.is_name(k)
                && let Some(p) = self.own_prop_flags(i, k)?
                && p & SHOWN != 0
            {
                out.push(k);
            }
        }
        Ok(out)
    }

    fn own_prop_flags(&mut self, i: u32, k: Atom) -> Got<Option<u8>> {
        if let Some((_, f)) = self.heap.find_with(self.heap.obj(i), k) {
            return Ok(Some(f));
        }
        Ok(self.own_prop(i, k)?.map(|p| p.flags))
    }

    /// The names `for (k in obj)` goes through, prototypes included.
    pub(crate) fn all_keys(&mut self, v: Value) -> Got<Vec<Atom>> {
        let v = if v.is_nullish() { return Ok(Vec::new()) } else { self.object_of(v)? };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut at = v.as_obj();
        while let Some(i) = at {
            for k in self.own_keys(i)? {
                if !self.heap.is_name(k) {
                    continue;
                }
                let shown = self.own_prop_flags(i, k)?.is_some_and(|f| f & SHOWN != 0);
                if seen.insert(k) && shown {
                    out.push(k);
                }
            }
            at = self.proto_of(i)?.as_obj();
        }
        Ok(out)
    }

    /// The prototype of object `i`.
    pub(crate) fn proto_of(&mut self, i: u32) -> Got {
        match self.heap.obj(i).kind {
            Kind::Proxy { .. } => match self.trap(i, "getPrototypeOf")? {
                Some((trap, handler, target)) => self.call_value(trap, handler, &[target]),
                None => self.proto_of(self.proxy_target(i)),
            },
            _ => Ok(self.heap.obj(i).proto),
        }
    }

    /// Turns any value but null and undefined into an object.
    pub(crate) fn object_of(&mut self, v: Value) -> Got {
        if v.is_obj() {
            return Ok(v);
        }
        if v.is_nullish() {
            let what = self.describe(v);
            let what = format!("Cannot convert {what} to object");
            return Err(self.error(ErrKind::Type, &what));
        }
        let home = self.home_of(v, A_NAME)?;
        Ok(self.heap.new_obj(Value::obj(home), Kind::Boxed(v)))
    }

    /// Everything in something like an array.
    pub(crate) fn list_of(&mut self, v: Value) -> Got<Vec<Value>> {
        let Some(i) = v.as_obj() else {
            if v.is_nullish() {
                return Ok(Vec::new());
            }
            return Err(self.error(ErrKind::Type, "expected something like an array"));
        };
        if let Kind::Array(e) = &self.heap.obj(i).kind {
            let plain = |&v: &Value| if v == Value::HOLE { Value::UNDEFINED } else { v };
            return Ok(e.iter().map(plain).collect());
        }
        let n = self.get_named(v, A_LENGTH)?;
        let n = self.to_number(n)?.max(0.0) as usize;
        self.spend(n)?;
        (0..n.min(1 << 26)).map(|k| self.get_elem(v, Value::num(k as f64))).collect()
    }

    // ----- keys -----

    /// Turns a value into a property key: an array index or a name.
    pub(crate) fn key_of(&mut self, k: Value) -> Got<Result<u32, Atom>> {
        if k.is_num() {
            let n = k.as_num();
            if n >= 0.0
                && n < u32::MAX as f64
                && n == n.trunc()
                && !(n == 0.0 && n.is_sign_negative())
            {
                return Ok(Ok(n as u32));
            }
        }
        let k = if k.is_obj() { self.to_primitive(k, true)? } else { k };
        if let Some(a) = k.as_sym() {
            return Ok(Err(a));
        }
        if k.is_name()
            && let Some(&a) = self.heap.names.get(&k.as_str().expect("a string"))
        {
            return Ok(self.heap.index_of(a).ok_or(a));
        }
        let s = self.to_string_value(k)?;
        let text = self.heap.flat(s.as_str().expect("string"));
        if let Some(n) = convert::array_index(&text) {
            return Ok(Ok(n));
        }
        Ok(Err(self.heap.atom16(&text)))
    }

    /// The same, always as a name.
    pub(crate) fn key_atom(&mut self, k: Value) -> Got<Atom> {
        Ok(match self.key_of(k)? {
            Ok(n) => self.heap.index_atom(n),
            Err(a) => a,
        })
    }

    /// `v[k]`
    #[inline(never)]
    pub(crate) fn get_elem(&mut self, v: Value, k: Value) -> Got {
        if let Some(x) = self.array_get(v, k) {
            return Ok(x);
        }
        if v.is_nullish() {
            let what = self.describe(v);
            let k = self.describe_key(k);
            let what = format!("Cannot read properties of {what} (reading '{k}')");
            return Err(self.error(ErrKind::Type, &what));
        }
        match self.key_of(k)? {
            Ok(n) => {
                if let Some(i) = v.as_obj() {
                    match &self.heap.obj(i).kind {
                        Kind::Array(e) if e.get(n as usize).is_some_and(|&x| x != Value::HOLE) => {
                            return Ok(e[n as usize]);
                        }
                        Kind::List(_) => {
                            let node = self.list_items(i).get(n as usize).copied();
                            return Ok(node.map_or(Value::UNDEFINED, |n| self.node_value(n)));
                        }
                        Kind::View(view) => {
                            let view = *view;
                            let x = self.view_get(&view, n as usize);
                            return Ok(x.unwrap_or(Value::UNDEFINED));
                        }
                        _ => {}
                    }
                }
                if let Some(s) = v.as_str() {
                    let text = self.heap.flat(s);
                    if let Some(&u) = text.get(n as usize) {
                        return Ok(self.heap.string(&[u]));
                    }
                }
                let a = self.heap.index_atom(n);
                self.get_named(v, a)
            }
            Err(a) => {
                let Some(i) = v.as_obj() else { return self.get_named(v, a) };
                match self.stub(i, a) {
                    Some((v, false)) => return Ok(v),
                    Some((getter, true)) => return self.run_getter(getter, v),
                    None => {}
                }
                let got = self.get_named(v, a)?;
                self.note_stub(i, a);
                Ok(got)
            }
        }
    }

    fn describe_key(&mut self, k: Value) -> String {
        match k.as_sym() {
            Some(a) => self.heap.atom_text(a),
            None if k.is_obj() => "an object".into(),
            None => self.to_rust_string(k).unwrap_or_default(),
        }
    }

    /// `v[k] = val`
    #[inline(never)]
    pub(crate) fn set_elem(&mut self, v: Value, k: Value, val: Value) -> Got<()> {
        if v.is_nullish() {
            let what = self.describe(v);
            let k = self.describe_key(k);
            let what = format!("Cannot set properties of {what} (setting '{k}')");
            return Err(self.error(ErrKind::Type, &what));
        }
        match self.key_of(k)? {
            Ok(n) => {
                let (bytes, limit) = (self.heap.bytes, self.opts.memory_limit);
                if let Some(i) = v.as_obj() {
                    let o = self.heap.obj_mut(i);
                    let (frozen, closed) = (o.frozen, o.closed);
                    if let Kind::View(view) = &o.kind {
                        let view = *view;
                        return self.view_set(&view, n as usize, val);
                    }
                    if let Kind::Array(e) = &mut o.kind {
                        let n = n as usize;
                        if frozen || (closed && n >= e.len()) {
                            return Ok(());
                        }
                        if n < e.len() {
                            e[n] = val;
                            return Ok(());
                        }
                        // Elements are stored densely, so a far index fills the
                        // gap with holes. The gap counts against the memory limit.
                        if n < e.len() + (1 << 24) {
                            let grow = (n + 1 - e.len()) * 8;
                            if bytes + grow <= limit {
                                e.resize(n, Value::HOLE);
                                e.push(val);
                                self.heap.bytes += grow;
                                self.heap.sync(i);
                                return Ok(());
                            }
                        }
                        let a = self.heap.index_atom(n as u32);
                        self.heap.add_prop(i, a, val);
                        return Ok(());
                    }
                }
                let a = self.heap.index_atom(n);
                self.set_named(v, a, val)
            }
            // A typed array has only the places it has.
            Err(_)
                if k.is_num()
                    && matches!(v.as_obj().map(|i| &self.heap.obj(i).kind), Some(Kind::View(w)) if w.item != crate::bytes::Item::Data) =>
            {
                Ok(())
            }
            Err(a) => self.set_named(v, a, val),
        }
    }

    pub(crate) fn set_length(&mut self, i: u32, val: Value) -> Got<()> {
        let n = self.to_number(val)?;
        let room = self.opts.memory_limit - self.heap.bytes.min(self.opts.memory_limit);
        let Kind::Array(e) = &self.heap.obj(i).kind else { return Ok(()) };
        let more = (n - e.len() as f64).max(0.0) * 8.0;
        if n != n.trunc() || !(0.0..4294967296.0).contains(&n) || more > room as f64 {
            return Err(self.error(ErrKind::Range, "Invalid array length"));
        }
        if let Kind::Array(e) = &mut self.heap.obj_mut(i).kind {
            e.resize(n as usize, Value::HOLE);
        }
        self.heap.sync(i);
        self.heap.bytes += more as usize;
        Ok(())
    }

    /// `k in obj`
    #[inline(never)]
    pub(crate) fn has_property(&mut self, obj: Value, k: Value) -> Got {
        let Some(mut i) = obj.as_obj() else {
            return Err(self.error(ErrKind::Type, "the right side of 'in' must be an object"));
        };
        if self.array_get(obj, k).is_some() {
            return Ok(Value::TRUE);
        }
        let key = self.key_atom(k)?;
        loop {
            if let Kind::Proxy { .. } = self.heap.obj(i).kind {
                return self.proxy_has(i, key).map(Value::bool);
            }
            if self.own_prop(i, key)?.is_some() {
                return Ok(Value::TRUE);
            }
            match self.heap.obj(i).proto.as_obj() {
                Some(p) => i = p,
                None => return Ok(Value::FALSE),
            }
        }
    }

    // ----- proxies -----

    pub(crate) fn proxy_target(&self, i: u32) -> u32 {
        match self.heap.obj(i).kind {
            Kind::Proxy { target, .. } => target.as_obj().expect("a target"),
            _ => i,
        }
    }

    /// A proxy's trap: the function, the handler and the target. `None` if
    /// the handler does not have it.
    pub(crate) fn trap(&mut self, i: u32, name: &str) -> Got<Option<(Value, Value, Value)>> {
        let Kind::Proxy { target, handler } = self.heap.obj(i).kind else { return Ok(None) };
        if handler == Value::NULL {
            let what = format!("Cannot perform '{name}' on a proxy that has been revoked");
            return Err(self.error(ErrKind::Type, &what));
        }
        let key = self.heap.atom(name);
        let trap = self.get_named(handler, key)?;
        Ok((!trap.is_nullish()).then_some((trap, handler, target)))
    }

    fn proxy_get(&mut self, i: u32, key: Atom, receiver: Value) -> Got {
        match self.trap(i, "get")? {
            Some((trap, handler, target)) => {
                let k = self.heap.key_value(key);
                self.call_value(trap, handler, &[target, k, receiver])
            }
            None => self.get_from(self.proxy_target(i), key, receiver),
        }
    }

    fn proxy_set(&mut self, i: u32, key: Atom, val: Value, receiver: Value) -> Got<bool> {
        match self.trap(i, "set")? {
            Some((trap, handler, target)) => {
                let k = self.heap.key_value(key);
                let r = self.call_value(trap, handler, &[target, k, val, receiver])?;
                Ok(self.truthy(r))
            }
            None => {
                let t = self.proxy_target(i);
                let receiver = if receiver == Value::obj(i) { Value::obj(t) } else { receiver };
                self.set_on(t, key, val, receiver)
            }
        }
    }

    pub(crate) fn proxy_has(&mut self, i: u32, key: Atom) -> Got<bool> {
        let k = self.heap.key_value(key);
        let r = match self.trap(i, "has")? {
            Some((trap, handler, target)) => self.call_value(trap, handler, &[target, k])?,
            None => self.has_property(Value::obj(self.proxy_target(i)), k)?,
        };
        Ok(self.truthy(r))
    }

    fn proxy_define(&mut self, i: u32, key: Atom, p: Prop) -> Got<bool> {
        match self.trap(i, "defineProperty")? {
            Some((trap, handler, target)) => {
                let k = self.heap.key_value(key);
                let d = self.descriptor(p);
                let r = self.call_value(trap, handler, &[target, k, d])?;
                Ok(self.truthy(r))
            }
            None => self.define(self.proxy_target(i), key, p.value, p.flags),
        }
    }

    // ----- descriptors -----

    /// `{ value, writable, enumerable, configurable }`
    pub(crate) fn descriptor(&mut self, p: Prop) -> Value {
        let d = self.new_object();
        let i = d.as_obj().expect("object");
        if p.flags & ACCESSOR != 0 {
            let (get, set) = self.accessor(p.value);
            self.heap.add_prop(i, A_GET, get);
            self.heap.add_prop(i, A_SET, set);
        } else {
            self.heap.add_prop(i, A_VALUE, p.value);
            self.heap.add_prop(i, A_WRITABLE, Value::bool(p.flags & WRITE != 0));
        }
        self.heap.add_prop(i, A_ENUMERABLE, Value::bool(p.flags & SHOWN != 0));
        self.heap.add_prop(i, A_CONFIGURABLE, Value::bool(p.flags & CONFIG != 0));
        d
    }

    /// Reads one a script wrote.
    pub(crate) fn read_descriptor(&mut self, d: Value) -> Got<Descriptor> {
        let Some(i) = d.as_obj() else {
            let what = self.describe(d);
            let what = format!("Property description must be an object: {what}");
            return Err(self.error(ErrKind::Type, &what));
        };
        let mut out = Descriptor::default();
        for (key, flag) in [(A_WRITABLE, WRITE), (A_ENUMERABLE, SHOWN), (A_CONFIGURABLE, CONFIG)] {
            if self.find_prop(i, key)?.is_some() {
                let v = self.get_named(d, key)?;
                out.given |= flag;
                if self.truthy(v) {
                    out.flags |= flag;
                }
            }
        }
        let read = |vm: &mut Engine, key| {
            Ok(match vm.find_prop(i, key)? {
                Some(_) => Some(vm.get_named(d, key)?),
                None => None,
            })
        };
        (out.value, out.get, out.set) =
            (read(self, A_VALUE)?, read(self, A_GET)?, read(self, A_SET)?);
        for f in [out.get, out.set].into_iter().flatten() {
            if f != Value::UNDEFINED && !self.is_callable(f) {
                return Err(self.error(ErrKind::Type, "a getter or setter must be a function"));
            }
        }
        if (out.get.is_some() || out.set.is_some())
            && (out.value.is_some() || out.given & WRITE != 0)
        {
            let what = "a property cannot have both a value and a getter or setter";
            return Err(self.error(ErrKind::Type, what));
        }
        Ok(out)
    }

    /// `Object.defineProperty`, without the error when it is refused.
    pub(crate) fn define_by(&mut self, i: u32, key: Atom, d: &Descriptor) -> Got<bool> {
        let old = self.own_prop(i, key)?;
        // What is not said stays as it was.
        let keep = old.map_or(0, |p| p.flags & !d.given);
        let flags = (d.flags | keep) & PLAIN;
        if d.get.is_some() || d.set.is_some() {
            return self.define_accessor(i, key, d.get, d.set, flags);
        }
        match old {
            Some(p) if p.flags & ACCESSOR != 0 && d.value.is_none() && d.given & WRITE == 0 => {
                self.define(i, key, p.value, (flags & !WRITE) | ACCESSOR)
            }
            Some(p) if p.flags & ACCESSOR != 0 => {
                let flags = flags & !WRITE | d.flags & WRITE;
                self.define(i, key, d.value.unwrap_or(Value::UNDEFINED), flags)
            }
            old => {
                let v = d.value.or(old.map(|p| p.value)).unwrap_or(Value::UNDEFINED);
                self.define(i, key, v, flags)
            }
        }
    }

    /// Whether two values are the same to `Object.is`.
    pub(crate) fn same_value(&mut self, a: Value, b: Value) -> bool {
        if a.is_num() && b.is_num() {
            return a == b;
        }
        self.strict_equals(a, b)
    }
}

/// A property description as a script gives it.
#[derive(Default)]
pub(crate) struct Descriptor {
    pub value: Option<Value>,
    pub get: Option<Value>,
    pub set: Option<Value>,
    pub flags: u8,
    /// Which of the flags it says anything about.
    pub given: u8,
}

impl Descriptor {
    fn finish(self) -> Prop {
        Prop { value: self.value.unwrap_or(Value::UNDEFINED), flags: self.flags }
    }
}
