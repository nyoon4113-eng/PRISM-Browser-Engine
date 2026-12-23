// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Built-in functions, all in one table: `console.log`, `Math`, a few
//! string and array methods, number parsing, the error types and the
//! methods of DOM nodes (see [`crate::node`]).

use crate::convert;
use crate::engine::{Engine, ErrKind, Throw};
use crate::events;
use crate::heap::*;
use crate::host::{DOCUMENT, Layout};
use crate::node;
use crate::value::Value;

type NativeFn = fn(&mut Engine, Value, &[Value]) -> Result<Value, Throw>;

/// Where a built-in function is installed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    Global,
    Console,
    Math,
    StringProto,
    NumberProto,
    BooleanProto,
    ArrayProto,
    ObjectProto,
    FunctionProto,
    ErrorProto,
    NodeProto,
    /// `el.classList`
    ClassesProto,
    /// `el.style`
    StyleProto,
    EventProto,
    Document,
}

/// One built-in function.
pub(crate) struct Native {
    pub owner: Owner,
    pub name: &'static str,
    /// The function's `length`: how many arguments it expects.
    pub len: u8,
    pub f: NativeFn,
}

pub(crate) const ERROR_NAMES: [&str; 5] =
    ["Error", "TypeError", "RangeError", "ReferenceError", "SyntaxError"];

macro_rules! natives {
    ($($owner:ident $name:literal $len:literal $f:expr;)*) => {
        /// Every built-in function. Index `n` is `Kind::Native(n)`.
        pub(crate) const NATIVES: &[Native] = &[$(Native { owner: Owner::$owner, name: $name, len: $len, f: $f }),*];
    };
}

natives! {
    Global "Error" 1 |vm, _, a| error_ctor(vm, ErrKind::Error, a);
    Global "TypeError" 1 |vm, _, a| error_ctor(vm, ErrKind::Type, a);
    Global "RangeError" 1 |vm, _, a| error_ctor(vm, ErrKind::Range, a);
    Global "ReferenceError" 1 |vm, _, a| error_ctor(vm, ErrKind::Reference, a);
    Global "SyntaxError" 1 |vm, _, a| error_ctor(vm, ErrKind::Syntax, a);
    Global "parseInt" 2 |vm, _, a| {
        let s = flat_string(vm, arg(a, 0))?;
        let radix = convert::to_i32(vm.to_number(arg(a, 1))?);
        Ok(Value::num(convert::parse_int(&s, radix)))
    };
    Global "parseFloat" 1 |vm, _, a| Ok(Value::num(convert::parse_float(&flat_string(vm, arg(a, 0))?)));
    Global "Number" 1 |vm, this, a| {
        let new = std::mem::take(&mut vm.constructing);
        let n = Value::num(if a.is_empty() { 0.0 } else { vm.to_number(a[0])? });
        Ok(boxed(vm, new, this, n))
    };
    Global "String" 1 |vm, this, a| {
        let new = std::mem::take(&mut vm.constructing);
        let s = if a.is_empty() { vm.str_value("") } else { vm.to_string_value(a[0])? };
        Ok(boxed(vm, new, this, s))
    };
    Global "Boolean" 1 |vm, this, a| {
        let new = std::mem::take(&mut vm.constructing);
        let b = Value::bool(vm.truthy(arg(a, 0)));
        Ok(boxed(vm, new, this, b))
    };
    Global "Array" 1 |vm, _, a| match a {
        [n] if n.is_num() => {
            let len = n.as_num();
            if len != len.trunc() || !(0.0..=1e7).contains(&len) {
                return Err(vm.error(ErrKind::Range, "Invalid array length"));
            }
            Ok(vm.new_array(vec![Value::HOLE; len as usize]))
        }
        _ => Ok(vm.new_array(a.to_vec())),
    };
    Global "Object" 1 |vm, _, a| match arg(a, 0) {
        v if v.is_obj() => Ok(v),
        v if v.is_nullish() => Ok(vm.new_object()),
        _ => Err(vm.error(ErrKind::Type, "Object() of a primitive is not supported yet")),
    };
    Global "Function" 1 |vm, _, _| Err(vm.error(ErrKind::Type, "Function() from source text is not supported"));
    Global "isNaN" 1 |vm, _, a| Ok(Value::bool(vm.to_number(arg(a, 0))?.is_nan()));
    Global "isFinite" 1 |vm, _, a| Ok(Value::bool(vm.to_number(arg(a, 0))?.is_finite()));
    Console "log" 0 |vm, _, a| {
        let mut parts = Vec::with_capacity(a.len());
        for &v in a {
            parts.push(if v.is_str() { vm.to_rust_string(v)? } else { inspect(vm, v, 0, &mut Vec::new()) });
        }
        let line = parts.join(" ");
        vm.spend(line.len())?;
        vm.print(&line);
        Ok(Value::UNDEFINED)
    };
    Math "abs" 1 |vm, _, a| math(vm, a, f64::abs);
    Math "floor" 1 |vm, _, a| math(vm, a, f64::floor);
    Math "ceil" 1 |vm, _, a| math(vm, a, f64::ceil);
    Math "sqrt" 1 |vm, _, a| math(vm, a, f64::sqrt);
    Math "round" 1 |vm, _, a| math(vm, a, |x| {
        let r = x.floor();
        if !x.is_finite() || r == x { x } else if (-0.5..0.0).contains(&x) { -0.0 } else if x - r >= 0.5 { r + 1.0 } else { r }
    });
    Math "min" 2 |vm, _, a| min_max(vm, a, true);
    Math "max" 2 |vm, _, a| min_max(vm, a, false);
    Math "random" 0 |vm, _, _| {
        // xorshift64*: fast, and the same every run for the same seed.
        let mut x = vm.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        vm.rng = x;
        Ok(Value::num((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64))
    };
    StringProto "charAt" 1 |vm, this, a| {
        let s = this_string(vm, this)?;
        let i = integer(vm.to_number(arg(a, 0))?);
        Ok(match s.get(i as usize) { Some(&c) if i >= 0.0 => vm.heap.string(&[c]), _ => vm.str_value("") })
    };
    StringProto "charCodeAt" 1 |vm, this, a| {
        let s = this_string(vm, this)?;
        let i = integer(vm.to_number(arg(a, 0))?);
        Ok(Value::num(match s.get(i as usize) { Some(&c) if i >= 0.0 => c as f64, _ => f64::NAN }))
    };
    StringProto "indexOf" 1 |vm, this, a| {
        let s = this_string(vm, this)?;
        let find = flat_string(vm, arg(a, 0))?;
        vm.spend(s.len() * find.len().max(1))?;
        let from = integer(vm.to_number(arg(a, 1))?).clamp(0.0, s.len() as f64) as usize;
        let hit = match *find {
            [] => Some(from),
            [c] => (from..s.len()).find(|&i| s[i] == c),
            [c, d, ..] => {
                // Test 16 places at a time for the first two units (the
                // compiler turns this into vector code), and compare the
                // whole text only inside a block where they match.
                let (mut i, mut hit) = (from, None);
                while hit.is_none() && i + 1 < s.len() {
                    let end = (i + 16).min(s.len() - 1);
                    let pairs = s[i..end].iter().zip(&s[i + 1..=end]);
                    if pairs.fold(false, |m, (&x, &y)| m | (x == c) & (y == d)) {
                        hit = (i..end).find(|&k| s[k..].starts_with(&find));
                    }
                    i = end;
                }
                hit
            }
        };
        Ok(Value::num(hit.map_or(-1.0, |i| i as f64)))
    };
    StringProto "slice" 2 |vm, this, a| {
        let s = this_string(vm, this)?;
        let (start, end) = slice_range(vm, a, s.len())?;
        Ok(vm.heap.string(&s[start..end.max(start)]))
    };
    StringProto "toString" 0 |vm, this, _| unbox(vm, this, Value::is_str, "String");
    StringProto "valueOf" 0 |vm, this, _| unbox(vm, this, Value::is_str, "String");
    NumberProto "toString" 0 |vm, this, _| {
        let n = unbox(vm, this, Value::is_num, "Number")?;
        vm.to_string_value(n)
    };
    NumberProto "valueOf" 0 |vm, this, _| unbox(vm, this, Value::is_num, "Number");
    BooleanProto "toString" 0 |vm, this, _| {
        let b = unbox(vm, this, Value::is_bool, "Boolean")?;
        vm.to_string_value(b)
    };
    BooleanProto "valueOf" 0 |vm, this, _| unbox(vm, this, Value::is_bool, "Boolean");
    ArrayProto "push" 1 |vm, this, a| {
        let Some(i) = real_array(vm, this) else {
            let mut len = length_of(vm, this)?;
            if len + a.len() as f64 > 9007199254740991.0 {
                return Err(vm.error(ErrKind::Type, "push would make the length too long"));
            }
            for &v in a {
                vm.set_elem(this, Value::num(len), v)?;
                len += 1.0;
            }
            vm.set_named(this, A_LENGTH, Value::num(len))?;
            return Ok(Value::num(len));
        };
        vm.heap.bytes += a.len() * 8;
        let Kind::Array(e) = &mut vm.heap.obj_mut(i).kind else { unreachable!() };
        e.extend_from_slice(a);
        let n = e.len();
        vm.heap.sync(i);
        Ok(Value::num(n as f64))
    };
    ArrayProto "pop" 0 |vm, this, _| {
        let i = this_array(vm, this)?;
        let Kind::Array(e) = &mut vm.heap.obj_mut(i).kind else { unreachable!() };
        let v = e.pop().filter(|&v| v != Value::HOLE).unwrap_or(Value::UNDEFINED);
        vm.heap.sync(i);
        Ok(v)
    };
    ArrayProto "indexOf" 1 |vm, this, a| {
        let Some(i) = real_array(vm, this) else {
            // Something array-like: look at each index it has, in order.
            let len = length_of(vm, this)?;
            if len == 0.0 {
                return Ok(Value::num(-1.0));
            }
            let mut k = clamp_index(vm.to_number(arg(a, 1))?, len);
            while k < len {
                vm.spend(64)?;
                let key = Value::num(k);
                if !this.is_obj() || vm.has_property(this, key)? == Value::TRUE {
                    let v = vm.get_elem(this, key)?;
                    if vm.strict_equals(v, arg(a, 0)) {
                        return Ok(key);
                    }
                }
                k += 1.0;
            }
            return Ok(Value::num(-1.0));
        };
        let len = elements(vm, i).len();
        if len == 0 {
            return Ok(Value::num(-1.0));
        }
        let from = clamp_index(vm.to_number(arg(a, 1))?, len as f64) as usize;
        vm.spend(len - from.min(len))?;
        for k in from..len {
            let v = elements(vm, i)[k];
            if v != Value::HOLE && vm.strict_equals(v, arg(a, 0)) {
                return Ok(Value::num(k as f64));
            }
        }
        Ok(Value::num(-1.0))
    };
    ArrayProto "join" 1 |vm, this, a| {
        let sep = if arg(a, 0) == Value::UNDEFINED { vec![b',' as u16] } else { flat_string(vm, a[0])?.to_vec() };
        join(vm, this, &sep)
    };
    ArrayProto "toString" 0 |vm, this, _| join(vm, this, &[b',' as u16]);
    ObjectProto "toString" 0 |vm, this, _| {
        let tag = if this == Value::UNDEFINED {
            "Undefined"
        } else if this == Value::NULL {
            "Null"
        } else if let Some(i) = this.as_obj() {
            match vm.heap.obj(i).kind {
                Kind::Array(_) => "Array",
                Kind::Boxed(p) if p.is_str() => "String",
                Kind::Boxed(p) if p.is_num() => "Number",
                Kind::Boxed(_) => "Boolean",
                Kind::Closure { .. } | Kind::Native(_) => "Function",
                _ if is_error(vm, this) => "Error",
                _ => "Object",
            }
        } else if this.is_str() {
            "String"
        } else if this.is_num() {
            "Number"
        } else {
            "Boolean"
        };
        Ok(vm.str_value(&format!("[object {tag}]")))
    };
    ObjectProto "hasOwnProperty" 1 |vm, this, a| {
        let Some(i) = this.as_obj() else { return Ok(Value::FALSE) };
        let key = vm.to_rust_string(arg(a, 0))?;
        if let (Kind::Array(e), Some(n)) = (&vm.heap.obj(i).kind, convert::array_index(&key.encode_utf16().collect::<Vec<_>>())) {
            return Ok(Value::bool(e.get(n as usize).is_some_and(|&v| v != Value::HOLE)));
        }
        let atom = vm.heap.atom(&key);
        Ok(Value::bool(vm.heap.find(vm.heap.obj(i), atom).is_some()))
    };
    ObjectProto "valueOf" 0 |_, this, _| Ok(this);
    FunctionProto "call" 1 |vm, this, a| {
        let (this_arg, rest) = a.split_first().map_or((Value::UNDEFINED, &[][..]), |(t, r)| (*t, r));
        vm.call_value(this, this_arg, rest)
    };
    FunctionProto "toString" 0 |vm, this, _| {
        let name = vm.get_named(this, A_NAME)?;
        let name = vm.to_rust_string(name)?;
        Ok(vm.str_value(&format!("function {name}() {{ [code] }}")))
    };
    ErrorProto "toString" 0 |vm, this, _| {
        let name = vm.get_named(this, A_NAME)?;
        let msg = vm.get_named(this, A_MESSAGE)?;
        let name = if name == Value::UNDEFINED { "Error".into() } else { vm.to_rust_string(name)? };
        let msg = if msg == Value::UNDEFINED { String::new() } else { vm.to_rust_string(msg)? };
        let text = match (name.is_empty(), msg.is_empty()) {
            (_, true) => name,
            (true, false) => msg,
            _ => format!("{name}: {msg}"),
        };
        Ok(vm.str_value(&text))
    };
    NodeProto "getBoundingClientRect" 0 |vm, this, _| {
        let node = match this.as_obj().map(|i| &vm.heap.obj(i).kind) {
            Some(Kind::Node(n, node::View::Itself)) => *n,
            _ => return Err(vm.error(ErrKind::Type, "getBoundingClientRect needs a DOM node")),
        };
        let r = vm.layout_rect(node, Layout::BoundingRect);
        let o = vm.new_object();
        let fields = [("x", r.x), ("y", r.y), ("width", r.width), ("height", r.height), ("top", r.y), ("left", r.x), ("right", r.x + r.width), ("bottom", r.y + r.height)];
        for (k, v) in fields {
            let a = vm.heap.atom(k);
            vm.heap.add_prop(o.as_obj().expect("object"), a, Value::num(v));
        }
        Ok(o)
    };
    NodeProto "getAttribute" 1 node::get_attribute;
    NodeProto "setAttribute" 2 node::set_attribute;
    NodeProto "removeAttribute" 1 node::remove_attribute;
    NodeProto "hasAttribute" 1 node::has_attribute;
    NodeProto "toggleAttribute" 1 node::toggle_attribute;
    NodeProto "querySelector" 1 node::query_selector;
    NodeProto "querySelectorAll" 1 node::query_selector_all;
    NodeProto "getElementsByClassName" 1 node::by_class;
    NodeProto "getElementsByTagName" 1 node::by_tag;
    NodeProto "matches" 1 node::matches;
    NodeProto "closest" 1 node::closest;
    NodeProto "contains" 1 node::contains;
    NodeProto "hasChildNodes" 0 node::has_child_nodes;
    NodeProto "appendChild" 1 node::append_child;
    NodeProto "insertBefore" 2 node::insert_before;
    NodeProto "removeChild" 1 node::remove_child;
    NodeProto "replaceChild" 2 node::replace_child;
    NodeProto "remove" 0 node::remove;
    NodeProto "append" 0 node::append;
    NodeProto "prepend" 0 node::prepend;
    NodeProto "before" 0 node::before;
    NodeProto "after" 0 node::after;
    NodeProto "replaceWith" 0 node::replace_with;
    NodeProto "replaceChildren" 0 node::replace_children;
    NodeProto "cloneNode" 0 node::clone_node;
    NodeProto "insertAdjacentHTML" 2 node::insert_adjacent_html;
    NodeProto "insertAdjacentElement" 2 node::insert_adjacent_element;
    ClassesProto "add" 0 node::class_add;
    ClassesProto "remove" 0 node::class_remove;
    ClassesProto "toggle" 1 node::class_toggle;
    ClassesProto "replace" 2 node::class_replace;
    ClassesProto "contains" 1 node::class_contains;
    ClassesProto "item" 1 node::class_item;
    ClassesProto "toString" 0 node::class_text;
    StyleProto "getPropertyValue" 1 node::style_get;
    StyleProto "setProperty" 2 node::style_set;
    StyleProto "removeProperty" 1 node::style_remove;
    Document "getElementById" 1 node::by_id;
    Document "createElement" 1 node::create_element;
    Document "createTextNode" 1 node::create_text_node;
    Document "createComment" 1 node::create_comment;
    Document "createDocumentFragment" 0 node::create_fragment;
    Global "getComputedStyle" 1 node::computed_style;
    Global "Event" 1 events::new_event;
    Global "CustomEvent" 1 events::new_event;
    Global "addEventListener" 2 events::add_listener;
    Global "removeEventListener" 2 events::remove_listener;
    Global "dispatchEvent" 1 events::dispatch_event;
    Global "setTimeout" 1 events::set_timeout;
    Global "setInterval" 1 events::set_interval;
    Global "clearTimeout" 0 events::clear_timer;
    Global "clearInterval" 0 events::clear_timer;
    Global "requestAnimationFrame" 1 events::next_frame;
    Global "cancelAnimationFrame" 1 events::clear_timer;
    NodeProto "addEventListener" 2 events::add_listener;
    NodeProto "removeEventListener" 2 events::remove_listener;
    NodeProto "dispatchEvent" 1 events::dispatch_event;
    NodeProto "click" 0 events::click;
    EventProto "preventDefault" 0 events::prevent_default;
    EventProto "stopPropagation" 0 events::stop;
    EventProto "stopImmediatePropagation" 0 events::stop_now;
}

fn arg(a: &[Value], i: usize) -> Value {
    a.get(i).copied().unwrap_or(Value::UNDEFINED)
}

fn flat_string(vm: &mut Engine, v: Value) -> Result<std::rc::Rc<[u16]>, Throw> {
    let s = vm.to_string_value(v)?;
    Ok(vm.heap.flat(s.as_str().expect("string")))
}

/// For `new Number(x)` and friends: wraps the primitive in `this`.
/// Called without `new`, they just return the primitive.
fn boxed(vm: &mut Engine, new: bool, this: Value, prim: Value) -> Value {
    match this.as_obj() {
        Some(i) if new => {
            vm.heap.obj_mut(i).kind = Kind::Boxed(prim);
            this
        }
        _ => prim,
    }
}

/// `this` as a primitive of one type, unwrapping a wrapper object.
fn unbox(vm: &mut Engine, this: Value, is: fn(Value) -> bool, ty: &str) -> Result<Value, Throw> {
    let inner = match this.as_obj().map(|i| &vm.heap.obj(i).kind) {
        Some(&Kind::Boxed(p)) => p,
        _ => this,
    };
    if is(inner) {
        Ok(inner)
    } else {
        Err(vm.error(
            ErrKind::Type,
            &format!("{ty}.prototype.valueOf requires that 'this' be a {ty}"),
        ))
    }
}

fn this_string(vm: &mut Engine, this: Value) -> Result<std::rc::Rc<[u16]>, Throw> {
    if this.is_nullish() {
        return Err(vm.error(ErrKind::Type, "a string method was called on null or undefined"));
    }
    flat_string(vm, this)
}

/// `this` when it is a real array. Methods treat anything else as
/// array-like, through its `length` and index properties.
fn real_array(vm: &Engine, this: Value) -> Option<u32> {
    this.as_obj().filter(|&i| matches!(vm.heap.obj(i).kind, Kind::Array(_)))
}

/// ToLength of `o.length`: a whole number from 0 to 2^53 - 1.
fn length_of(vm: &mut Engine, o: Value) -> Result<f64, Throw> {
    if o.is_nullish() {
        return Err(vm.error(ErrKind::Type, "an array method was called on null or undefined"));
    }
    let n = vm.get_named(o, A_LENGTH)?;
    let n = vm.to_number(n)?;
    Ok(if n > 0.0 { n.trunc().min(9007199254740991.0) } else { 0.0 })
}

fn this_array(vm: &mut Engine, this: Value) -> Result<u32, Throw> {
    match this.as_obj() {
        Some(i) if matches!(vm.heap.obj(i).kind, Kind::Array(_)) => Ok(i),
        _ => Err(
            vm.error(ErrKind::Type, "an array method was called on something that is not an array")
        ),
    }
}

fn elements(vm: &Engine, i: u32) -> &[Value] {
    match &vm.heap.obj(i).kind {
        Kind::Array(e) => e,
        _ => &[],
    }
}

/// Turns a relative index (negative counts from the end) into 0..=len.
/// ToIntegerOrInfinity: NaN becomes 0, the rest drop their fraction.
fn integer(n: f64) -> f64 {
    if n.is_nan() { 0.0 } else { n.trunc() }
}

fn clamp_index(n: f64, len: f64) -> f64 {
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    if n < 0.0 { (len + n).max(0.0) } else { n.min(len) }
}

fn slice_range(vm: &mut Engine, a: &[Value], len: usize) -> Result<(usize, usize), Throw> {
    let n = len as f64;
    let start = clamp_index(vm.to_number(arg(a, 0))?, n) as usize;
    let end = if arg(a, 1) == Value::UNDEFINED {
        len
    } else {
        clamp_index(vm.to_number(a[1])?, n) as usize
    };
    Ok((start, end))
}

fn math(vm: &mut Engine, a: &[Value], f: fn(f64) -> f64) -> Result<Value, Throw> {
    Ok(Value::num(f(vm.to_number(arg(a, 0))?)))
}

fn min_max(vm: &mut Engine, a: &[Value], min: bool) -> Result<Value, Throw> {
    let mut r = if min { f64::INFINITY } else { f64::NEG_INFINITY };
    for &v in a {
        let n = vm.to_number(v)?;
        // NaN wins; and -0 counts as less than +0.
        let better = if min {
            n < r || (n == r && n.is_sign_negative())
        } else {
            n > r || (n == r && r.is_sign_negative())
        };
        if n.is_nan() || (better && !r.is_nan()) {
            r = n;
        }
    }
    Ok(Value::num(r))
}

fn join(vm: &mut Engine, this: Value, sep: &[u16]) -> Result<Value, Throw> {
    let Some(i) = real_array(vm, this) else {
        // Something array-like: join each index up to its length.
        let len = length_of(vm, this)?;
        let mut out: Vec<u16> = Vec::new();
        let mut k = 0.0;
        while k < len {
            vm.spend(64)?;
            if k > 0.0 {
                out.extend_from_slice(sep);
            }
            let v = vm.get_elem(this, Value::num(k))?;
            if !v.is_nullish() {
                out.extend_from_slice(&flat_string(vm, v)?);
            }
            k += 1.0;
        }
        return Ok(vm.heap.string(&out));
    };
    if vm.joining.contains(&i) {
        return Ok(vm.str_value(""));
    }
    vm.joining.push(i);
    let r = join_elements(vm, i, sep);
    vm.joining.pop();
    r
}

fn join_elements(vm: &mut Engine, i: u32, sep: &[u16]) -> Result<Value, Throw> {
    let mut out: Vec<u16> = Vec::new();
    let len = elements(vm, i).len();
    vm.spend(len)?;
    for k in 0..len {
        if k > 0 {
            out.extend_from_slice(sep);
        }
        let v = elements(vm, i).get(k).copied().unwrap_or(Value::UNDEFINED);
        if !v.is_nullish() && v != Value::HOLE {
            let s = flat_string(vm, v)?;
            out.extend_from_slice(&s);
        }
    }
    Ok(vm.heap.string(&out))
}

fn error_ctor(vm: &mut Engine, kind: ErrKind, a: &[Value]) -> Result<Value, Throw> {
    let msg = if arg(a, 0) == Value::UNDEFINED { String::new() } else { vm.to_rust_string(a[0])? };
    Ok(vm.make_error(kind, &msg))
}

fn is_error(vm: &Engine, v: Value) -> bool {
    let mut cur = v;
    while let Some(i) = cur.as_obj() {
        cur = vm.heap.obj(i).proto;
        if cur == vm.intr.errors[0] {
            return true;
        }
    }
    false
}

fn quote(s: &str) -> String {
    if s.contains('\'') && !s.contains('"') {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\'', "\\'"))
    }
}

fn is_identifier(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_alphabetic() || f == '_' || f == '$')
        && c.all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
}

/// Formats a value for `console.log`, like Node does (on one line).
pub(crate) fn inspect(vm: &mut Engine, v: Value, depth: usize, seen: &mut Vec<u32>) -> String {
    if v.is_num() && v.as_num() == 0.0 && v.as_num().is_sign_negative() {
        return "-0".into();
    }
    if v.is_str() {
        let s = vm.to_rust_string(v).unwrap_or_default();
        return if depth == 0 { s } else { quote(&s) };
    }
    let Some(i) = v.as_obj() else {
        return vm.to_rust_string(v).unwrap_or_default();
    };
    if seen.contains(&i) {
        return "[Circular]".into();
    }
    let is_array = matches!(vm.heap.obj(i).kind, Kind::Array(_));
    // Functions print as a label, followed by their own properties if any.
    let label = match &vm.heap.obj(i).kind {
        Kind::Closure { func, .. } if func.name.is_empty() => Some("[Function (anonymous)]".into()),
        Kind::Closure { func, .. } => Some(format!("[Function: {}]", func.name)),
        Kind::Native(n) => Some(format!("[Function: {}]", NATIVES[*n as usize].name)),
        _ => None,
    };
    match &vm.heap.obj(i).kind {
        Kind::Node(n, _) => return format!("[Node {n}]"),
        &Kind::Boxed(p) => {
            let name = ["Number", "String", "Boolean"]
                [usize::from(p.is_str()) + 2 * usize::from(p.is_bool())];
            return format!("[{name}: {}]", inspect(vm, p, depth + 1, seen));
        }
        _ => {}
    }
    if is_error(vm, v) {
        let stack = vm.get_named(v, A_STACK).unwrap_or(Value::UNDEFINED);
        if stack.is_str() {
            let s = vm.to_rust_string(stack).unwrap_or_default();
            return if depth == 0 { s } else { format!("[{s}]") };
        }
    }
    if depth > 2 {
        return label.unwrap_or_else(|| if is_array { "[Array]" } else { "[Object]" }.into());
    }
    seen.push(i);
    let mut parts = Vec::new();
    if is_array {
        let mut holes = 0;
        let len = elements(vm, i).len();
        for k in 0..=len {
            let e = elements(vm, i).get(k).copied();
            if e == Some(Value::HOLE) {
                holes += 1;
                continue;
            }
            if holes > 0 {
                parts.push(format!("<{holes} empty item{}>", if holes > 1 { "s" } else { "" }));
                holes = 0;
            }
            if let Some(e) = e {
                parts.push(inspect(vm, e, depth + 1, seen));
            }
        }
    }
    // Like JavaScript, keys that look like array indexes come first, in order.
    let mut keys = vm.heap.keys(vm.heap.obj(i));
    keys.retain(|&k| label.is_none() || k != A_PROTOTYPE);
    keys.sort_by_key(|&k| convert::array_index(&vm.heap.atoms[k as usize].0).unwrap_or(u32::MAX));
    for k in keys {
        let off = vm.heap.find(vm.heap.obj(i), k).expect("own key");
        let val = vm.heap.obj(i).slots[off];
        let name = vm.heap.atom_text(k);
        let name = if is_identifier(&name) { name } else { quote(&name) };
        parts.push(format!("{name}: {}", inspect(vm, val, depth + 1, seen)));
    }
    seen.pop();
    let body = match (is_array, parts.is_empty()) {
        (true, true) => "[]".into(),
        (false, true) => "{}".into(),
        (true, false) => format!("[ {} ]", parts.join(", ")),
        (false, false) => format!("{{ {} }}", parts.join(", ")),
    };
    if let Some(l) = label {
        return if parts.is_empty() { l } else { format!("{l} {body}") };
    }
    // Like Node, objects made by `new Point()` print as `Point { ... }`.
    let proto = vm.heap.obj(i).proto;
    if is_array || proto == vm.intr.object || proto.is_nullish() {
        return body;
    }
    let ctor = vm.get_named(proto, A_CONSTRUCTOR).unwrap_or(Value::UNDEFINED);
    let name = vm.get_named(ctor, A_NAME).unwrap_or(Value::UNDEFINED);
    match vm.to_rust_string(name) {
        Ok(n) if name.is_str() && !n.is_empty() => format!("{n} {body}"),
        _ => body,
    }
}

/// Creates the built-in objects and puts every native in its place.
pub(crate) fn install(vm: &mut Engine) {
    let console = vm.new_object();
    let math = vm.new_object();
    let document = vm.node_value(DOCUMENT);
    let mut ctors = Vec::new();
    for (n, native) in NATIVES.iter().enumerate() {
        let f = vm.heap.new_obj(vm.intr.function, Kind::Native(n as u16));
        let i = &vm.intr;
        let owner = match native.owner {
            Owner::Global => vm.global,
            Owner::Console => console,
            Owner::Math => math,
            Owner::StringProto => i.string,
            Owner::NumberProto => i.number,
            Owner::BooleanProto => i.boolean,
            Owner::ArrayProto => i.array,
            Owner::ObjectProto => i.object,
            Owner::FunctionProto => i.function,
            Owner::ErrorProto => i.errors[0],
            Owner::NodeProto => i.node,
            Owner::ClassesProto => i.classes,
            Owner::StyleProto => i.style,
            Owner::EventProto => i.event,
            Owner::Document => document,
        };
        let a = vm.heap.atom(native.name);
        vm.heap.add_prop(owner.as_obj().expect("object"), a, f);
        if native.owner == Owner::Global {
            ctors.push((native.name, f));
        }
    }
    // Constructors get their `prototype`, which points back with `constructor`.
    let i = &vm.intr;
    let mut protos: Vec<(&str, Value)> = vec![
        ("Object", i.object),
        ("Function", i.function),
        ("String", i.string),
        ("Number", i.number),
        ("Boolean", i.boolean),
        ("Array", i.array),
        ("Event", i.event),
    ];
    protos.extend(ERROR_NAMES.iter().zip(i.errors).map(|(n, p)| (*n, p)));
    for (name, proto) in protos {
        let ctor = ctors.iter().find(|(n, _)| *n == name).expect("constructor").1;
        let (c, p) = (ctor.as_obj().expect("object"), proto.as_obj().expect("object"));
        vm.heap.add_prop(c, A_PROTOTYPE, proto);
        vm.heap.add_prop(p, A_CONSTRUCTOR, ctor);
        if ERROR_NAMES.contains(&name) {
            let (n, empty) = (vm.str_value(name), vm.str_value(""));
            vm.heap.add_prop(p, A_NAME, n);
            vm.heap.add_prop(p, A_MESSAGE, empty);
        }
    }
    let custom = ctors.iter().find(|(n, _)| *n == "CustomEvent").expect("CustomEvent").1;
    let event = vm.intr.event;
    vm.heap.add_prop(custom.as_obj().expect("object"), A_PROTOTYPE, event);
    let number = ctors.iter().find(|(n, _)| *n == "Number").expect("Number").1;
    let consts = [
        (math, "PI", std::f64::consts::PI),
        (math, "E", std::f64::consts::E),
        (number, "NaN", f64::NAN),
        (number, "POSITIVE_INFINITY", f64::INFINITY),
        (number, "NEGATIVE_INFINITY", f64::NEG_INFINITY),
        (number, "MAX_VALUE", f64::MAX),
        (number, "MIN_VALUE", 5e-324),
        (number, "EPSILON", f64::EPSILON),
        (number, "MAX_SAFE_INTEGER", 9007199254740991.0),
        (number, "MIN_SAFE_INTEGER", -9007199254740991.0),
    ];
    for (owner, k, v) in consts {
        let a = vm.heap.atom(k);
        vm.heap.add_prop(owner.as_obj().expect("object"), a, Value::num(v));
    }
    let globals = [
        ("console", console),
        ("Math", math),
        ("document", document),
        ("globalThis", vm.global),
        ("window", vm.global),
        ("self", vm.global),
    ];
    for (k, v) in globals {
        let a = vm.heap.atom(k);
        vm.heap.add_prop(vm.global.as_obj().expect("global"), a, v);
    }
}
