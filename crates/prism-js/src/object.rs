// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The functions of `Object`, `Reflect`, `Proxy`, `Promise`, `Symbol` and
//! `Array` that are not in the library.

use crate::builtins::{arg, clamp_index, flat_string, integer};
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::pause::{Settled, Waiter};
use crate::value::Value;

type Got<T = Value> = Result<T, Throw>;

fn object_arg(vm: &mut Engine, v: Value, what: &str) -> Got<u32> {
    match v.as_obj() {
        Some(i) => Ok(i),
        None => Err(vm.error(ErrKind::Type, &format!("{what} called on non-object"))),
    }
}

/// `Object.keys`, `values` and `entries`, by `what` 0, 1 and 2.
fn list_own(vm: &mut Engine, v: Value, what: u8) -> Got {
    let o = vm.object_of(v)?;
    let i = o.as_obj().expect("object");
    vm.temp.push(o);
    let mut run = || {
        let out = vm.new_array(Vec::new());
        vm.temp.push(out);
        for k in vm.shown_keys(i)? {
            let key = vm.heap.atom_value(k);
            let v = match what {
                0 => key,
                1 => vm.get_from(i, k, o)?,
                _ => {
                    let v = vm.get_from(i, k, o)?;
                    vm.new_array(vec![key, v])
                }
            };
            vm.literal_push(out, v);
        }
        Ok(out)
    };
    let held = run();
    vm.temp.truncate(vm.temp.iter().rposition(|&t| t == o).unwrap_or(0));
    held
}

pub(crate) fn keys(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    list_own(vm, arg(a, 0), 0)
}
pub(crate) fn values(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    list_own(vm, arg(a, 0), 1)
}
pub(crate) fn entries(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    list_own(vm, arg(a, 0), 2)
}

pub(crate) fn assign(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let to = vm.object_of(arg(a, 0))?;
    for &from in a.get(1..).unwrap_or(&[]) {
        if from.is_nullish() {
            continue;
        }
        let from = vm.object_of(from)?;
        let i = from.as_obj().expect("object");
        for k in vm.own_keys(i)? {
            let Some(p) = vm.own_prop(i, k)?.filter(|p| p.flags & SHOWN != 0) else { continue };
            let v = if p.flags & ACCESSOR != 0 { vm.get_from(i, k, from)? } else { p.value };
            if !vm.set_on(to.as_obj().expect("object"), k, v, to)? {
                let what =
                    format!("Cannot assign to read only property '{}'", vm.heap.atom_text(k));
                return Err(vm.error(ErrKind::Type, &what));
            }
        }
    }
    Ok(to)
}

pub(crate) fn create(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let proto = arg(a, 0);
    if !proto.is_obj() && proto != Value::NULL {
        return Err(vm.error(ErrKind::Type, "Object prototype may only be an Object or null"));
    }
    let o = vm.heap.new_obj(proto, Kind::Plain);
    if arg(a, 1) == Value::UNDEFINED {
        return Ok(o);
    }
    vm.temp.push(o);
    let r = define_all(vm, Value::UNDEFINED, &[o, a[1]]);
    vm.temp.pop();
    r
}

pub(crate) fn define_all(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let i = object_arg(vm, arg(a, 0), "Object.defineProperties")?;
    let from = vm.object_of(arg(a, 1))?;
    let j = from.as_obj().expect("object");
    let mut all = Vec::new();
    for k in vm.own_keys(j)? {
        if vm.own_prop(j, k)?.is_some_and(|p| p.flags & SHOWN != 0) {
            let d = vm.get_from(j, k, from)?;
            all.push((k, vm.read_descriptor(d)?));
        }
    }
    for (k, d) in all {
        define_or_fail(vm, i, k, &d)?;
    }
    Ok(arg(a, 0))
}

fn define_or_fail(vm: &mut Engine, i: u32, k: Atom, d: &crate::props::Descriptor) -> Got<()> {
    if vm.define_by(i, k, d)? {
        if k == S_ITERATOR && Value::obj(i) == vm.intr.array {
            vm.arrays_usual = false;
        }
        return Ok(());
    }
    let closed = vm.own_prop(i, k)?.is_none();
    let name = vm.heap.atom_text(k);
    let what = match closed {
        true => format!("Cannot define property {name}, object is not extensible"),
        false => format!("Cannot redefine property: {name}"),
    };
    Err(vm.error(ErrKind::Type, &what))
}

pub(crate) fn define_property(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let i = object_arg(vm, arg(a, 0), "Object.defineProperty")?;
    let k = vm.key_atom(arg(a, 1))?;
    let d = vm.read_descriptor(arg(a, 2))?;
    define_or_fail(vm, i, k, &d)?;
    Ok(a[0])
}

pub(crate) fn reflect_define(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let i = object_arg(vm, arg(a, 0), "Reflect.defineProperty")?;
    let k = vm.key_atom(arg(a, 1))?;
    let d = vm.read_descriptor(arg(a, 2))?;
    vm.define_by(i, k, &d).map(Value::bool)
}

pub(crate) fn describe(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let o = vm.object_of(arg(a, 0))?;
    let k = vm.key_atom(arg(a, 1))?;
    Ok(match vm.own_prop(o.as_obj().expect("object"), k)? {
        Some(p) => vm.descriptor(p),
        None => Value::UNDEFINED,
    })
}

/// Every own key: `Reflect.ownKeys`, or with 1 the names and with 2 the
/// symbols alone.
fn key_list(vm: &mut Engine, v: Value, what: u8) -> Got {
    let o = vm.object_of(v)?;
    let mut keys = vm.own_keys(o.as_obj().expect("object"))?;
    keys.retain(|&k| what == 0 || vm.heap.is_name(k) == (what == 1));
    let list = keys.into_iter().map(|k| vm.heap.key_value(k)).collect();
    Ok(vm.new_array(list))
}

pub(crate) fn names(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    key_list(vm, arg(a, 0), 1)
}
pub(crate) fn symbols(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    key_list(vm, arg(a, 0), 2)
}
pub(crate) fn own_keys(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    object_arg(vm, arg(a, 0), "Reflect.ownKeys")?;
    key_list(vm, a[0], 0)
}

pub(crate) fn get_proto(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let o = vm.object_of(arg(a, 0))?;
    vm.proto_of(o.as_obj().expect("object"))
}

/// Sets a prototype. False if that is not allowed or would make a circle.
pub(crate) fn set_proto_of(vm: &mut Engine, i: u32, p: Value) -> Got<bool> {
    if let Kind::Proxy { .. } = vm.heap.obj(i).kind {
        return match vm.trap(i, "setPrototypeOf")? {
            Some((trap, handler, target)) => {
                let r = vm.call_value(trap, handler, &[target, p])?;
                Ok(vm.truthy(r))
            }
            None => set_proto_of(vm, vm.proxy_target(i), p),
        };
    }
    if vm.heap.obj(i).proto == p {
        return Ok(true);
    }
    let mut up = p;
    while let Some(j) = up.as_obj() {
        if i == j {
            return Ok(false);
        }
        up = vm.heap.obj(j).proto;
    }
    if vm.heap.obj(i).closed {
        return Ok(false);
    }
    vm.heap.set_proto(i, p);
    Ok(true)
}

pub(crate) fn set_proto(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let p = arg(a, 1);
    if arg(a, 0).is_nullish() || (!p.is_obj() && p != Value::NULL) {
        return Err(vm.error(ErrKind::Type, "Object prototype may only be an Object or null"));
    }
    if let Some(i) = a[0].as_obj()
        && !set_proto_of(vm, i, p)?
    {
        return Err(vm.error(ErrKind::Type, "Cyclic __proto__ value or object is not extensible"));
    }
    Ok(a[0])
}

pub(crate) fn reflect_set_proto(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let i = object_arg(vm, arg(a, 0), "Reflect.setPrototypeOf")?;
    set_proto_of(vm, i, arg(a, 1)).map(Value::bool)
}

/// `Object.preventExtensions` (0), `seal` (1) and `freeze` (2).
fn close(vm: &mut Engine, v: Value, level: u8) -> Got {
    let Some(i) = v.as_obj() else { return Ok(v) };
    if let Kind::Proxy { .. } = vm.heap.obj(i).kind {
        if let Some((trap, handler, target)) = vm.trap(i, "preventExtensions")? {
            vm.call_value(trap, handler, &[target])?;
            return Ok(v);
        }
        close(vm, Value::obj(vm.proxy_target(i)), level)?;
        return Ok(v);
    }
    vm.heap.obj_mut(i).closed = true;
    if level > 0 {
        vm.own_prop(i, A_PROTOTYPE)?;
        vm.heap.reflag(i, |_, f| match level {
            1 => f & !CONFIG,
            _ if f & ACCESSOR != 0 => f & !CONFIG,
            _ => f & !(CONFIG | WRITE),
        });
    }
    if level == 2 && matches!(vm.heap.obj(i).kind, Kind::Array(_)) {
        vm.heap.obj_mut(i).frozen = true;
        vm.heap.sync(i);
    }
    Ok(v)
}

pub(crate) fn prevent(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    close(vm, arg(a, 0), 0)
}
pub(crate) fn seal(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    close(vm, arg(a, 0), 1)
}
pub(crate) fn freeze(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    close(vm, arg(a, 0), 2)
}

fn is_closed(vm: &mut Engine, v: Value, mask: u8) -> Got<bool> {
    let Some(i) = v.as_obj() else { return Ok(true) };
    let i = vm.proxy_target(i);
    if !vm.heap.obj(i).closed {
        return Ok(false);
    }
    for k in vm.own_keys(i)? {
        let Some(p) = vm.own_prop(i, k)? else { continue };
        let mask = if p.flags & ACCESSOR != 0 { mask & !WRITE } else { mask };
        if p.flags & mask != 0
            && !matches!(vm.heap.obj(i).kind, Kind::Closure { .. } | Kind::Native(_))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn is_extensible(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let Some(i) = arg(a, 0).as_obj() else { return Ok(Value::FALSE) };
    let i = vm.proxy_target(i);
    Ok(Value::bool(!vm.heap.obj(i).closed))
}
pub(crate) fn is_sealed(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    is_closed(vm, arg(a, 0), CONFIG).map(Value::bool)
}
pub(crate) fn is_frozen(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    is_closed(vm, arg(a, 0), CONFIG | WRITE).map(Value::bool)
}

pub(crate) fn is(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    Ok(Value::bool(vm.same_value(arg(a, 0), arg(a, 1))))
}

pub(crate) fn has_own(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let o = vm.object_of(arg(a, 0))?;
    let k = vm.key_atom(arg(a, 1))?;
    Ok(Value::bool(vm.own_prop(o.as_obj().expect("object"), k)?.is_some()))
}

/// `obj.propertyIsEnumerable(key)`
pub(crate) fn is_shown(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let o = vm.object_of(this)?;
    let k = vm.key_atom(arg(a, 0))?;
    let p = vm.own_prop(o.as_obj().expect("object"), k)?;
    Ok(Value::bool(p.is_some_and(|p| p.flags & SHOWN != 0)))
}

pub(crate) fn is_proto_of(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let mut at = arg(a, 0);
    while let Some(i) = at.as_obj() {
        at = vm.proto_of(i)?;
        if at == this {
            return Ok(Value::TRUE);
        }
    }
    Ok(Value::FALSE)
}

/// `obj.__defineGetter__` and `__defineSetter__`.
pub(crate) fn old_getter(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let k = vm.key_atom(arg(a, 0))?;
    let i = object_arg(vm, this, "__defineGetter__")?;
    vm.define_accessor(i, k, Some(arg(a, 1)), None, PLAIN)?;
    Ok(Value::UNDEFINED)
}
pub(crate) fn old_setter(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let k = vm.key_atom(arg(a, 0))?;
    let i = object_arg(vm, this, "__defineSetter__")?;
    vm.define_accessor(i, k, None, Some(arg(a, 1)), PLAIN)?;
    Ok(Value::UNDEFINED)
}

// ----- Reflect and Proxy -----

pub(crate) fn reflect_get(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let i = object_arg(vm, arg(a, 0), "Reflect.get")?;
    let k = vm.key_atom(arg(a, 1))?;
    vm.get_from(i, k, a.get(2).copied().unwrap_or(a[0]))
}
pub(crate) fn reflect_set(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let i = object_arg(vm, arg(a, 0), "Reflect.set")?;
    let k = vm.key_atom(arg(a, 1))?;
    vm.set_on(i, k, arg(a, 2), a.get(3).copied().unwrap_or(a[0])).map(Value::bool)
}
pub(crate) fn reflect_has(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    vm.has_property(arg(a, 0), arg(a, 1))
}
pub(crate) fn reflect_delete(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    object_arg(vm, arg(a, 0), "Reflect.deleteProperty")?;
    let k = vm.key_atom(arg(a, 1))?;
    vm.delete(a[0], k).map(Value::bool)
}
pub(crate) fn reflect_construct(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let args = vm.list_of(arg(a, 1))?;
    let new = a.get(2).copied().unwrap_or(arg(a, 0));
    if !vm.is_constructor(arg(a, 0)) || !vm.is_constructor(new) {
        return Err(vm.error(ErrKind::Type, "the target is not a constructor"));
    }
    vm.construct(a[0], &args, new)
}

/// `new Proxy(target, handler)`
pub(crate) fn proxy(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let (target, handler) = (arg(a, 0), arg(a, 1));
    if !target.is_obj() || !handler.is_obj() {
        let what = "Cannot create proxy with a non-object as target or handler";
        return Err(vm.error(ErrKind::Type, what));
    }
    Ok(vm.heap.new_obj(Value::NULL, Kind::Proxy { target, handler }))
}

/// For `Proxy.revocable`: ends a proxy.
pub(crate) fn revoke(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if let Some(i) = arg(a, 0).as_obj()
        && let Kind::Proxy { handler, .. } = &mut vm.heap.obj_mut(i).kind
    {
        *handler = Value::NULL;
    }
    Ok(Value::UNDEFINED)
}

/// `f.bind(this, ...args)`
pub(crate) fn bind(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    if !vm.is_callable(this) {
        return Err(vm.error(ErrKind::Type, "Bind must be called on a function"));
    }
    let i = this.as_obj().expect("a function");
    let rest = a.get(1..).unwrap_or(&[]).to_vec();
    let len = vm.get_from(i, A_LENGTH, this)?;
    let len = if len.is_num() { (len.as_num() - rest.len() as f64).max(0.0) } else { 0.0 };
    let name = vm.get_from(i, A_NAME, this)?;
    let name = if name.is_str() { vm.to_rust_string(name)? } else { String::new() };
    let proto = vm.heap.obj(i).proto;
    let f = vm.heap.new_obj(proto, Kind::Bound(Box::new((this, arg(a, 0), rest))));
    let j = f.as_obj().expect("object");
    let name = vm.str_value(&format!("bound {name}"));
    vm.heap.add_with(j, A_LENGTH, Value::num(len), CONFIG);
    vm.heap.add_with(j, A_NAME, name, CONFIG);
    Ok(f)
}

// ----- symbols -----

/// `Symbol(words)`
pub(crate) fn symbol(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let words = match arg(a, 0) {
        Value::UNDEFINED => String::new(),
        v => vm.to_rust_string(v)?,
    };
    let s = Value::sym(vm.heap.symbol(&words));
    Ok(s)
}

/// For the library: a symbol out of `this` of its methods.
pub(crate) fn symbol_of(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let v = match arg(a, 0).as_obj().map(|i| &vm.heap.obj(i).kind) {
        Some(Kind::Boxed(v)) => *v,
        _ => arg(a, 0),
    };
    match v.as_sym() {
        Some(_) => Ok(v),
        None => Err(vm.error(ErrKind::Type, "this is not a symbol")),
    }
}

/// For the library: the primitive in a `new Number(1)` or the like.
pub(crate) fn unbox(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    Ok(match arg(a, 0).as_obj().map(|i| &vm.heap.obj(i).kind) {
        Some(Kind::Boxed(v)) => *v,
        _ => arg(a, 0),
    })
}

/// For the library: a symbol's words.
pub(crate) fn symbol_words(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let text = arg(a, 0).as_sym().map(|s| vm.heap.atom_text(s)).unwrap_or_default();
    Ok(vm.str_value(&text))
}

/// For the library: the language's own symbol of that name.
pub(crate) fn known_symbol(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let name = vm.to_rust_string(arg(a, 0))?;
    let n = SYMBOLS.iter().position(|s| *s == name).unwrap_or(0) as u32;
    Ok(Value::sym(S_ITERATOR + n))
}

// ----- promises -----

/// `new Promise(run)`
pub(crate) fn promise(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if !std::mem::take(&mut vm.constructing) {
        return Err(vm.error(ErrKind::Type, "Promise constructor cannot be invoked without 'new'"));
    }
    let run = arg(a, 0);
    if !vm.is_callable(run) {
        let what = format!("Promise resolver {} is not a function", vm.describe(run));
        return Err(vm.error(ErrKind::Type, &what));
    }
    let p = vm.new_promise();
    vm.temp.push(p);
    let [kept, broken] = vm.settlers(p);
    vm.temp.extend([kept, broken]);
    let r = vm.call_value(run, Value::UNDEFINED, &[kept, broken]);
    let r = match r {
        Err(Throw::Value(e)) => vm.call_value(broken, Value::UNDEFINED, &[e]),
        r => r,
    };
    let n = vm.temp.len() - 3;
    vm.temp.truncate(n);
    r.map(|_| p)
}

pub(crate) fn settle_kept(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if let Some(p) = vm.take_settler() {
        vm.resolve(p, arg(a, 0));
    }
    Ok(Value::UNDEFINED)
}
pub(crate) fn settle_broken(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if let Some(p) = vm.take_settler() {
        vm.settle(p, Settled::Broken, arg(a, 0));
    }
    Ok(Value::UNDEFINED)
}

/// `promise.then(kept, broken)`
pub(crate) fn then(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    if vm.promise_mut(this).is_none() {
        return Err(
            vm.error(ErrKind::Type, "Promise.prototype.then called on incompatible receiver")
        );
    }
    // `class P extends Promise`: what it gives is a `P` too.
    if let Some(c) = vm.species(this, vm.intr.promise)?
        && let Some(f) = vm.has_hook("then")
    {
        return vm.call_value(f, Value::UNDEFINED, &[this, c, arg(a, 0), arg(a, 1)]);
    }
    let child = vm.new_promise();
    vm.wait_for(this, Waiter::Then { kept: arg(a, 0), broken: arg(a, 1), child });
    Ok(child)
}

/// For the library: `then` with functions that end a child themselves.
pub(crate) fn wait(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if vm.promise_mut(arg(a, 0)).is_some() {
        let child = vm.new_promise();
        vm.wait_for(arg(a, 0), Waiter::Then { kept: arg(a, 1), broken: arg(a, 2), child });
    }
    Ok(Value::UNDEFINED)
}

impl Engine {
    /// What makes the object a method of `o` gives, if that is not the usual
    /// class, whose prototype is `usual`.
    fn species(&mut self, o: Value, usual: Value) -> Result<Option<Value>, Throw> {
        let own = self.get_named(usual, A_CONSTRUCTOR)?;
        let c = self.get_named(o, A_CONSTRUCTOR)?;
        if c == own || c == Value::UNDEFINED {
            return Ok(None);
        }
        let Some(i) = c.as_obj() else {
            let what = "the constructor property is not an object";
            return Err(self.error(ErrKind::Type, what));
        };
        let s = self.get_from(i, S_ITERATOR + 5, c)?;
        Ok(Some(s).filter(|&s| !s.is_nullish() && s != own))
    }

    /// The array a method of `o` gives, made as `o` wants.
    fn array_like(&mut self, o: Value, list: Vec<Value>) -> Got {
        let c = match is_array(self, o) {
            true => self.species(o, self.intr.array)?,
            false => None,
        };
        let made = self.new_array(list);
        let Some(c) = c else { return Ok(made) };
        self.temp.push(made);
        let list = self.list_of(made)?;
        let out = self.construct(c, &[Value::num(list.len() as f64)], c);
        self.temp.pop();
        let out = out?;
        self.temp.push(out);
        let put = |(i, v): (u32, Value)| self.set_elem(out, Value::num(i.into()), v);
        let done = (0..).zip(list).try_for_each(put);
        self.temp.pop();
        done.map(|()| out)
    }
}

/// For the library: see [`Engine::species`], for arrays.
pub(crate) fn species(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if !is_array(vm, arg(a, 0)) {
        return Ok(Value::UNDEFINED);
    }
    let c = vm.species(arg(a, 0), vm.intr.array)?;
    Ok(c.unwrap_or(Value::UNDEFINED))
}

/// `Promise.resolve(v)`
pub(crate) fn promise_of(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    Ok(vm.promise_of(arg(a, 0)))
}

/// `Promise.reject(e)`
pub(crate) fn broken(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let p = vm.new_promise();
    vm.settle(p, Settled::Broken, arg(a, 0));
    Ok(p)
}

/// `queueMicrotask(f)`
pub(crate) fn queue(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if !vm.is_callable(arg(a, 0)) {
        return Err(vm.error(ErrKind::Type, "queueMicrotask needs a function"));
    }
    vm.jobs.push_back(crate::pause::Job::Call(a[0]));
    Ok(Value::UNDEFINED)
}

// ----- arrays -----

/// `this` as a list, and the array it is in if it is one.
fn list_and_array(vm: &mut Engine, this: Value) -> Got<(Vec<Value>, Option<u32>)> {
    let o = vm.object_of(this)?;
    let i = o.as_obj().expect("object");
    if let Kind::Array(e) = &mut vm.heap.obj_mut(i).kind {
        let list = std::mem::take(e);
        vm.heap.sync(i);
        return Ok((list, Some(i)));
    }
    Ok((vm.list_of(o)?, None))
}

/// Puts a changed list back where it came from.
fn put_back(vm: &mut Engine, this: Value, list: Vec<Value>, array: Option<u32>) -> Got<()> {
    if let Some(i) = array {
        if let Kind::Array(e) = &mut vm.heap.obj_mut(i).kind {
            *e = list;
        }
        vm.heap.sync(i);
        return Ok(());
    }
    let n = list.len();
    for (k, v) in list.into_iter().enumerate() {
        vm.set_elem(this, Value::num(k as f64), v)?;
    }
    vm.set_named(this, A_LENGTH, Value::num(n as f64))
}

fn check_frozen(vm: &mut Engine, this: Value) -> Got<()> {
    if this.as_obj().is_some_and(|i| vm.heap.obj(i).frozen) {
        return Err(vm.error(ErrKind::Type, "Cannot change a frozen array"));
    }
    Ok(())
}

pub(crate) fn array_slice(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let o = vm.object_of(this)?;
    let len = vm.get_named(o, A_LENGTH)?;
    let len = vm.to_number(len)?.max(0.0);
    let start = clamp_index(vm.to_number(arg(a, 0))?, len) as usize;
    let end = match arg(a, 1) {
        Value::UNDEFINED => len as usize,
        v => clamp_index(vm.to_number(v)?, len) as usize,
    };
    let list = match &vm.heap.obj(o.as_obj().expect("object")).kind {
        Kind::Array(e) => e.get(start..end.min(e.len())).unwrap_or(&[]).to_vec(),
        _ => {
            let list = vm.list_of(o)?;
            list.get(start..end.min(list.len())).unwrap_or(&[]).to_vec()
        }
    };
    vm.spend(list.len())?;
    vm.array_like(o, list)
}

pub(crate) fn array_splice(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    check_frozen(vm, this)?;
    let len = vm.get_named(this, A_LENGTH)?;
    let len = vm.to_number(len)?;
    let start = clamp_index(vm.to_number(arg(a, 0))?, len) as usize;
    let count = match a.len() {
        0 => 0.0,
        1 => len - start as f64,
        _ => integer(vm.to_number(a[1])?).min(len - start as f64).max(0.0),
    };
    let (mut list, array) = list_and_array(vm, this)?;
    let new = a.get(2..).unwrap_or(&[]);
    let start = start.min(list.len());
    let end = (start + count as usize).min(list.len());
    let gone = list.splice(start..end, new.iter().copied()).collect();
    vm.heap.bytes += new.len() * 8;
    put_back(vm, this, list, array)?;
    vm.spend((len as usize - start) / 4)?;
    vm.array_like(this, gone)
}

pub(crate) fn array_shift(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    check_frozen(vm, this)?;
    let (mut list, array) = list_and_array(vm, this)?;
    let first = if list.is_empty() { Value::UNDEFINED } else { list.remove(0) };
    put_back(vm, this, list, array)?;
    Ok(if first == Value::HOLE { Value::UNDEFINED } else { first })
}

pub(crate) fn array_unshift(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    check_frozen(vm, this)?;
    let (mut list, array) = list_and_array(vm, this)?;
    list.splice(0..0, a.iter().copied());
    let n = list.len();
    vm.heap.bytes += a.len() * 8;
    put_back(vm, this, list, array)?;
    Ok(Value::num(n as f64))
}

pub(crate) fn array_reverse(vm: &mut Engine, this: Value, _: &[Value]) -> Got {
    check_frozen(vm, this)?;
    let (mut list, array) = list_and_array(vm, this)?;
    list.reverse();
    put_back(vm, this, list, array)?;
    Ok(this)
}

pub(crate) fn array_concat(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let mut out = Vec::new();
    let first = vm.object_of(this)?;
    for &v in std::iter::once(&first).chain(a) {
        let spreads = match v.as_obj() {
            None => false,
            Some(i) => {
                let flag = vm.get_from(i, S_ITERATOR + 6, v)?;
                match flag {
                    Value::UNDEFINED => is_array(vm, v),
                    f => vm.truthy(f),
                }
            }
        };
        match v.as_obj().map(|i| &vm.heap.obj(i).kind) {
            Some(Kind::Array(e)) if spreads => out.extend_from_slice(e),
            _ if spreads => out.extend(vm.list_of(v)?),
            _ => out.push(v),
        }
    }
    vm.spend(out.len())?;
    vm.array_like(first, out)
}

pub(crate) fn array_includes(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let find = arg(a, 0);
    let list = match this.as_obj().map(|i| &vm.heap.obj(i).kind) {
        Some(Kind::Array(e)) => e.clone(),
        _ => vm.list_of(this)?,
    };
    let from = clamp_index(vm.to_number(arg(a, 1))?, list.len() as f64) as usize;
    vm.spend(list.len())?;
    let nan = find.is_num() && find.as_num().is_nan();
    for &v in &list[from..] {
        let v = if v == Value::HOLE { Value::UNDEFINED } else { v };
        if vm.strict_equals(v, find) || (nan && v == find) {
            return Ok(Value::TRUE);
        }
    }
    Ok(Value::FALSE)
}

pub(crate) fn array_last_index(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    let this = vm.object_of(this)?;
    let list = vm.list_of(this)?;
    let len = list.len() as f64;
    let from = match a.get(1) {
        Some(&v) => {
            let n = integer(vm.to_number(v)?);
            if n < 0.0 { len + n } else { n.min(len - 1.0) }
        }
        None => len - 1.0,
    };
    if from < 0.0 || list.is_empty() {
        return Ok(Value::num(-1.0));
    }
    let at = (0..=from as usize).rev().find(|&i| vm.strict_equals(list[i], arg(a, 0)));
    Ok(Value::num(at.map_or(-1.0, |i| i as f64)))
}

pub(crate) fn array_fill(vm: &mut Engine, this: Value, a: &[Value]) -> Got {
    check_frozen(vm, this)?;
    let len = vm.get_named(this, A_LENGTH)?;
    let len = vm.to_number(len)?;
    let start = clamp_index(vm.to_number(arg(a, 1))?, len) as usize;
    let end = match arg(a, 2) {
        Value::UNDEFINED => len as usize,
        v => clamp_index(vm.to_number(v)?, len) as usize,
    };
    let (mut list, array) = list_and_array(vm, this)?;
    if let Some(part) = list.get_mut(start..end) {
        part.fill(arg(a, 0));
    }
    put_back(vm, this, list, array)?;
    Ok(this)
}

fn is_array(vm: &Engine, v: Value) -> bool {
    match v.as_obj().map(|i| vm.heap.obj(i)) {
        Some(Obj { kind: Kind::Array(_), arguments, .. }) => !arguments,
        Some(Obj { kind: Kind::Proxy { target, .. }, .. }) => is_array(vm, *target),
        _ => false,
    }
}

/// `Array.isArray(v)`
pub(crate) fn array_is(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    Ok(Value::bool(is_array(vm, arg(a, 0))))
}

/// For the library: sorts an array by its values as text, as `sort()`
/// without a function does.
pub(crate) fn sort_plain(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let list = vm.list_of(arg(a, 0))?;
    vm.spend(list.len() * 16)?;
    let mut keyed = Vec::with_capacity(list.len());
    let mut last = Vec::new();
    for v in list {
        match v {
            Value::UNDEFINED => last.push(v),
            v => keyed.push((flat_string(vm, v)?, v)),
        }
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    let list = keyed.into_iter().map(|k| k.1).chain(last).collect();
    Ok(vm.new_array(list))
}

// ----- more for the library -----

/// What kind of object something is, as `Object.prototype.toString` has it.
pub(crate) fn class_of(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let Some(i) = arg(a, 0).as_obj() else { return Ok(Value::UNDEFINED) };
    let name = match &vm.heap.obj(i).kind {
        Kind::Array(_) if vm.heap.obj(i).arguments => "Arguments",
        Kind::Array(_) => "Array",
        Kind::Regex(_) => "RegExp",
        Kind::Date(_) => "Date",
        Kind::Table(t) => match (t.weak, t.set) {
            (false, false) => "Map",
            (false, true) => "Set",
            (true, false) => "WeakMap",
            (true, true) => "WeakSet",
        },
        Kind::Promise(_) => "Promise",
        Kind::Bytes(_) => "ArrayBuffer",
        Kind::View(_) => "View",
        Kind::Proxy { .. } => "Proxy",
        Kind::Node(..) => "Node",
        Kind::List(_) => "List",
        Kind::Boxed(_) => "Boxed",
        _ if vm.is_callable(a[0]) => "Function",
        _ => "Object",
    };
    Ok(vm.str_value(name))
}

/// Hides properties from `for-in`: `(object, ...names)`, or all of them.
pub(crate) fn hide(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let i = object_arg(vm, arg(a, 0), "hide")?;
    vm.heap.reflag(i, |_, f| f & !SHOWN);
    Ok(a[0])
}

/// Changes an array into the `arguments` object it stands for.
pub(crate) fn set_library(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    vm.library = arg(a, 0);
    Ok(Value::UNDEFINED)
}

/// `new Function(...params, body)`
pub(crate) fn function(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let mut texts = Vec::new();
    for &v in a {
        texts.push(vm.to_rust_string(v)?);
    }
    let body = texts.pop().unwrap_or_default();
    vm.function_from(&texts.join(","), &body)
}

impl Engine {
    /// Makes a function from source text, seeing only global names.
    pub(crate) fn function_from(&mut self, params: &str, body: &str) -> Got {
        self.made_from(params, body, false)
    }

    /// The same; `library` is for the engine's own.
    pub(crate) fn made_from(&mut self, params: &str, body: &str, library: bool) -> Got {
        let first = self.funcs.len() as u32;
        let func = crate::ready::function(params, body)
            .and_then(|f| crate::compiler::compile_function(&mut self.heap, &f, first, library));
        let func = match func {
            Ok(f) => f,
            Err(e) => return Err(self.error(ErrKind::Syntax, &e.message)),
        };
        self.register(&func);
        let kind = Kind::Closure { func, env: Value::UNDEFINED, this: Value::UNDEFINED };
        Ok(self.heap.new_obj(self.intr.function, kind))
    }
}

/// `eval(text)`: always as if called from outside every function.
pub(crate) fn eval(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if !arg(a, 0).is_str() {
        return Ok(arg(a, 0));
    }
    let text = vm.to_rust_string(a[0])?;
    let first = vm.funcs.len() as u32;
    let func =
        crate::ready::script(&text).and_then(|s| crate::compiler::compile(&mut vm.heap, &s, first));
    let func = match func {
        Ok(f) => f,
        Err(e) => return Err(vm.error(ErrKind::Syntax, &e.message)),
    };
    vm.register(&func);
    let kind = Kind::Closure { func, env: Value::UNDEFINED, this: Value::UNDEFINED };
    let f = vm.heap.new_obj(vm.intr.function, kind);
    vm.call_value(f, vm.global, &[])
}
