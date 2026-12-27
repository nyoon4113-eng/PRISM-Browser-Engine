// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Built-in functions, all in one table (and more of them in JavaScript, in
//! `lib/core.js`): `console.log`, `Math`, a few
//! string and array methods, number parsing, the error types and the
//! methods of DOM nodes (see [`crate::node`]).

use crate::convert;
use crate::engine::{Engine, ErrKind, Throw};
use crate::events;
use crate::heap::*;
use crate::host::{DOCUMENT, Layout};
use crate::node;
use crate::value::Value;
use crate::wasm;
use crate::{big, bytes, collections, date, json, object, pack, page, regex, text};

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
    ObjectOf,
    ArrayOf,
    StringOf,
    PromiseOf,
    Reflect,
    Json,
    PromiseProto,
    RegexProto,
    GeneratorProto,
    /// The object `lib/core.js` is given: parts it builds others from.
    Lib,
}

/// One built-in function.
pub(crate) struct Native {
    pub owner: Owner,
    pub name: &'static str,
    /// The function's `length`: how many arguments it expects.
    pub len: u8,
    pub f: NativeFn,
}

impl Native {
    /// Whether `new` works on it.
    pub fn constructs(&self) -> bool {
        self.owner == Owner::Global
            && self.name.as_bytes()[0].is_ascii_uppercase()
            && !matches!(self.name, "Symbol" | "BigInt")
    }
}

/// How many functions at the start of the table only call another, which
/// `Engine::call_list` does itself.
pub(crate) const CALLS: u16 = 6;

/// The number of a function of the library's object.
pub(crate) fn native_id(name: &str) -> u16 {
    NATIVES.iter().position(|n| n.name == name).expect("a built-in") as u16
}

fn call_only(vm: &mut Engine, _: Value, _: &[Value]) -> Result<Value, Throw> {
    Err(vm.error(ErrKind::Type, "this built-in cannot be called this way"))
}

pub(crate) const ERROR_NAMES: [&str; 7] =
    ["Error", "TypeError", "RangeError", "ReferenceError", "SyntaxError", "URIError", "EvalError"];

macro_rules! natives {
    ($($owner:ident $name:literal $len:literal $f:expr;)*) => {
        /// Every built-in function. Index `n` is `Kind::Native(n)`.
        pub(crate) const NATIVES: &[Native] = &[$(Native { owner: Owner::$owner, name: $name, len: $len, f: $f }),*];
    };
}

natives! {
    // These stay first and in this order: see `CALLS`.
    FunctionProto "call" 1 call_only;
    FunctionProto "apply" 2 call_only;
    Reflect "apply" 3 call_only;
    GeneratorProto "next" 1 call_only;
    GeneratorProto "return" 1 call_only;
    GeneratorProto "throw" 1 call_only;
    FunctionProto "bind" 1 object::bind;
    Lib "%resolve" 1 object::settle_kept;
    Lib "%reject" 1 object::settle_broken;
    Global "Error" 1 |vm, _, a| error_ctor(vm, ErrKind::Error, a);
    Global "TypeError" 1 |vm, _, a| error_ctor(vm, ErrKind::Type, a);
    Global "RangeError" 1 |vm, _, a| error_ctor(vm, ErrKind::Range, a);
    Global "ReferenceError" 1 |vm, _, a| error_ctor(vm, ErrKind::Reference, a);
    Global "SyntaxError" 1 |vm, _, a| error_ctor(vm, ErrKind::Syntax, a);
    Global "URIError" 1 |vm, _, a| error_ctor(vm, ErrKind::Uri, a);
    Global "EvalError" 1 |vm, _, a| error_ctor(vm, ErrKind::Eval, a);
    Global "Symbol" 0 object::symbol;
    Global "BigInt" 1 big::make;
    Global "Promise" 1 object::promise;
    Global "Proxy" 2 object::proxy;
    Global "ArrayBuffer" 1 bytes::new_buffer;
    Global "Map" 0 |vm, _, a| new_table(vm, a, false, false);
    Global "Set" 0 |vm, _, a| new_table(vm, a, false, true);
    Global "WeakMap" 0 |vm, _, a| new_table(vm, a, true, false);
    Global "WeakSet" 0 |vm, _, a| new_table(vm, a, true, true);
    Global "eval" 1 object::eval;
    Global "queueMicrotask" 1 object::queue;
    ObjectOf "keys" 1 object::keys;
    ObjectOf "values" 1 object::values;
    ObjectOf "entries" 1 object::entries;
    ObjectOf "assign" 2 object::assign;
    ObjectOf "create" 2 object::create;
    ObjectOf "defineProperty" 3 object::define_property;
    ObjectOf "defineProperties" 2 object::define_all;
    ObjectOf "getOwnPropertyDescriptor" 2 object::describe;
    ObjectOf "getOwnPropertyNames" 1 object::names;
    ObjectOf "getOwnPropertySymbols" 1 object::symbols;
    ObjectOf "getPrototypeOf" 1 object::get_proto;
    ObjectOf "setPrototypeOf" 2 object::set_proto;
    ObjectOf "preventExtensions" 1 object::prevent;
    ObjectOf "seal" 1 object::seal;
    ObjectOf "freeze" 1 object::freeze;
    ObjectOf "isExtensible" 1 object::is_extensible;
    ObjectOf "isSealed" 1 object::is_sealed;
    ObjectOf "isFrozen" 1 object::is_frozen;
    ObjectOf "is" 2 object::is;
    ObjectOf "hasOwn" 2 object::has_own;
    ObjectProto "propertyIsEnumerable" 1 object::is_shown;
    ObjectProto "isPrototypeOf" 1 object::is_proto_of;
    ObjectProto "__defineGetter__" 2 object::old_getter;
    ObjectProto "__defineSetter__" 2 object::old_setter;
    Reflect "get" 2 object::reflect_get;
    Reflect "set" 3 object::reflect_set;
    Reflect "has" 2 object::reflect_has;
    Reflect "deleteProperty" 2 object::reflect_delete;
    Reflect "construct" 2 object::reflect_construct;
    Reflect "ownKeys" 1 object::own_keys;
    Reflect "defineProperty" 3 object::reflect_define;
    Reflect "getOwnPropertyDescriptor" 2 object::describe;
    Reflect "getPrototypeOf" 1 object::get_proto;
    Reflect "setPrototypeOf" 2 object::reflect_set_proto;
    Reflect "isExtensible" 1 object::is_extensible;
    Reflect "preventExtensions" 1 |vm, this, a| object::prevent(vm, this, a).map(|_| Value::TRUE);
    PromiseProto "then" 2 object::then;
    PromiseOf "resolve" 1 object::promise_of;
    PromiseOf "reject" 1 object::broken;
    ArrayOf "isArray" 1 object::array_is;
    ArrayProto "slice" 2 object::array_slice;
    ArrayProto "splice" 2 object::array_splice;
    ArrayProto "shift" 0 object::array_shift;
    ArrayProto "unshift" 1 object::array_unshift;
    ArrayProto "reverse" 0 object::array_reverse;
    ArrayProto "concat" 1 object::array_concat;
    ArrayProto "includes" 1 object::array_includes;
    ArrayProto "lastIndexOf" 1 object::array_last_index;
    ArrayProto "fill" 1 object::array_fill;
    StringOf "fromCharCode" 1 text::from_codes;
    StringOf "fromCodePoint" 1 text::from_points;
    StringProto "at" 1 text::at;
    StringProto "codePointAt" 1 text::code_point_at;
    StringProto "substring" 2 text::substring;
    StringProto "substr" 2 text::substr;
    StringProto "toLowerCase" 0 text::lower;
    StringProto "toUpperCase" 0 text::upper;
    StringProto "toLocaleLowerCase" 0 text::lower;
    StringProto "toLocaleUpperCase" 0 text::upper;
    StringProto "trim" 0 text::trim;
    StringProto "trimStart" 0 text::trim_start;
    StringProto "trimEnd" 0 text::trim_end;
    StringProto "trimLeft" 0 text::trim_start;
    StringProto "trimRight" 0 text::trim_end;
    StringProto "padStart" 1 text::pad_start;
    StringProto "padEnd" 1 text::pad_end;
    StringProto "repeat" 1 text::repeat;
    StringProto "startsWith" 1 text::starts_with;
    StringProto "endsWith" 1 text::ends_with;
    StringProto "includes" 1 text::includes;
    StringProto "lastIndexOf" 1 text::last_index_of;
    StringProto "concat" 1 text::concat;
    StringProto "localeCompare" 1 text::compare;
    RegexProto "exec" 1 regex::exec;
    RegexProto "test" 1 regex::test;
    Json "stringify" 3 json::stringify;
    Lib "library" 1 object::set_library;
    Lib "parse" 1 json::parse;
    Lib "revoke" 1 object::revoke;
    Lib "species" 1 object::species;
    Lib "wait" 3 object::wait;
    Lib "classOf" 1 object::class_of;
    Lib "hide" 1 object::hide;
    Lib "sortPlain" 1 object::sort_plain;
    Lib "symbolOf" 1 object::symbol_of;
    Lib "unbox" 1 object::unbox;
    Lib "symbolWords" 1 object::symbol_words;
    Lib "knownSymbol" 1 object::known_symbol;
    Lib "plainInstance" 2 |vm, _, a| vm.plain_instance_of(arg(a, 1), arg(a, 0));
    Lib "mapGet" 1 |vm, this, a| collections::get(vm, this, a);
    Lib "mapHas" 1 |vm, this, a| collections::has(vm, this, a);
    Lib "mapSet" 2 |vm, this, a| collections::put(vm, this, a);
    Lib "mapDelete" 1 |vm, this, a| collections::delete(vm, this, a);
    Lib "mapClear" 0 |vm, this, a| collections::clear(vm, this, a);
    Lib "mapSize" 0 |vm, this, a| collections::size(vm, this, a);
    Lib "mapAfter" 3 collections::after;
    Lib "regex" 2 |vm, _, a| {
        let (body, flags) = (vm.to_rust_string(arg(a, 0))?, vm.to_rust_string(arg(a, 1))?);
        vm.new_regex(&body, &flags)
    };
    Lib "regexSource" 1 |vm, _, a| { let s = vm.regex_of(arg(a, 0))?.source.clone(); Ok(vm.str_value(&s)) };
    Lib "regexFlags" 1 |vm, _, a| { let s = vm.regex_of(arg(a, 0))?.flags.clone(); Ok(vm.str_value(&s)) };
    Lib "regexAll" 4 regex::all;
    Lib "regexWidth" 1 regex::width;
    Lib "regexLast" 0 regex::last;
    Lib "split" 3 text::split;
    Lib "places" 3 text::places;
    Lib "encode" 2 text::encode;
    Lib "decode" 2 text::decode;
    Lib "toUtf8" 1 text::to_utf8;
    Lib "fromUtf8" 1 text::from_utf8;
    Lib "digits" 3 text::digits;
    Lib "bigText" 2 big::text;
    Lib "bigFit" 3 big::fit;
    Lib "view" 4 bytes::new_view;
    Lib "viewAbout" 1 bytes::about;
    Lib "viewCopy" 5 bytes::copy;
    Lib "viewData" 5 bytes::data;
    Lib "bufferSize" 1 |vm, _, a| Ok(Value::num(vm.bytes(arg(a, 0)).len() as f64));
    Lib "bufferSlice" 3 |vm, _, a| {
        let (x, y) = (vm.to_number(arg(a, 1))? as usize, vm.to_number(arg(a, 2))? as usize);
        let part = vm.bytes(arg(a, 0)).get(x..y).unwrap_or(&[]).to_vec();
        Ok(vm.new_bytes(part))
    };
    Lib "on" 2 page::on;
    Lib "ask" 3 page::ask;
    Lib "send" 2 page::send;
    Lib "sendNow" 2 page::send_now;
    Lib "soon" 1 events::soon;
    Lib "work" 3 page::work;
    Lib "wasm" 5 wasm::wasm;
    Lib "wasmCalled" 0 wasm::called;
    Lib "detach" 1 bytes::detach;
    Lib "draw" 3 page::draw;
    Lib "gl" 2 page::gl;
    Lib "pack" 1 pack::pack;
    Lib "unpack" 1 pack::unpack;
    Lib "toKey" 1 pack::to_key;
    Lib "fromKey" 1 pack::from_key;
    Lib "id" 1 page::id;
    Lib "node" 1 page::node;
    Lib "isNode" 1 page::is_node;
    Lib "report" 1 page::report;
    Lib "run" 1 page::run;
    Lib "compile" 2 page::compile;
    Lib "module" 1 page::module;
    Lib "nodeProto" 2 page::node_proto;
    Lib "listProtos" 2 page::list_protos;
    Lib "live" 3 page::live;
    Lib "watch" 1 page::watch;
    Lib "rows" 0 page::rows;
    Lib "nodeGet" 0 page::node_get;
    Lib "nodeSet" 1 page::node_set;
    Lib "now" 0 date::now_value;
    Lib "date" 1 date::make;
    Lib "time" 2 date::time;
    Lib "dateFields" 2 date::fields;
    Lib "dateFrom" 8 date::from_fields;
    Lib "stack" 0 |vm, _, _| {
        let lines: Vec<String> = vm.stack().into_iter().map(|(n, l)| format!("    at {n} (line {l})")).collect();
        Ok(vm.str_value(&lines.join("\n")))
    };
    Global "parseInt" 2 |vm, _, a| {
        let s = flat_string(vm, arg(a, 0))?;
        let radix = convert::to_i32(vm.to_number(arg(a, 1))?);
        Ok(Value::num(convert::parse_int(&s, radix)))
    };
    Global "parseFloat" 1 |vm, _, a| Ok(Value::num(convert::parse_float(&flat_string(vm, arg(a, 0))?)));
    Global "Number" 1 |vm, this, a| {
        let new = std::mem::take(&mut vm.constructing);
        let n = match a.first() {
            None => Value::num(0.0),
            Some(&v) => {
                let v = vm.to_primitive(v, false)?;
                big::number(vm, v)?
            }
        };
        Ok(boxed(vm, new, this, n))
    };
    Global "String" 1 |vm, this, a| {
        let new = std::mem::take(&mut vm.constructing);
        let s = match a.first() {
            None => vm.str_value(""),
            Some(v) if v.as_sym().is_some() && !new => { let s = vm.describe(*v); vm.str_value(&s) }
            Some(&v) => vm.to_string_value(v)?,
        };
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
        v => vm.object_of(v),
    };
    Global "Function" 1 object::function;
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
    Math "sin" 1 |vm, _, a| math(vm, a, f64::sin);
    Math "cos" 1 |vm, _, a| math(vm, a, f64::cos);
    Math "tan" 1 |vm, _, a| math(vm, a, f64::tan);
    Math "asin" 1 |vm, _, a| math(vm, a, f64::asin);
    Math "acos" 1 |vm, _, a| math(vm, a, f64::acos);
    Math "atan" 1 |vm, _, a| math(vm, a, f64::atan);
    Math "sinh" 1 |vm, _, a| math(vm, a, f64::sinh);
    Math "cosh" 1 |vm, _, a| math(vm, a, f64::cosh);
    Math "tanh" 1 |vm, _, a| math(vm, a, f64::tanh);
    Math "asinh" 1 |vm, _, a| math(vm, a, |x| if x == 0.0 || x.is_infinite() { x } else { x.asinh() });
    Math "acosh" 1 |vm, _, a| math(vm, a, f64::acosh);
    Math "atanh" 1 |vm, _, a| math(vm, a, f64::atanh);
    Math "exp" 1 |vm, _, a| math(vm, a, f64::exp);
    Math "expm1" 1 |vm, _, a| math(vm, a, f64::exp_m1);
    Math "log" 1 |vm, _, a| math(vm, a, f64::ln);
    Math "log1p" 1 |vm, _, a| math(vm, a, f64::ln_1p);
    Math "log2" 1 |vm, _, a| math(vm, a, f64::log2);
    Math "log10" 1 |vm, _, a| math(vm, a, f64::log10);
    Math "cbrt" 1 |vm, _, a| math(vm, a, f64::cbrt);
    Math "trunc" 1 |vm, _, a| math(vm, a, f64::trunc);
    Math "sign" 1 |vm, _, a| math(vm, a, |x| if x == 0.0 || x.is_nan() { x } else { x.signum() });
    Math "fround" 1 |vm, _, a| math(vm, a, |x| f64::from(x as f32));
    Math "clz32" 1 |vm, _, a| math(vm, a, |x| f64::from((convert::to_i32(x) as u32).leading_zeros()));
    Math "atan2" 2 |vm, _, a| { let (y, x) = (vm.to_number(arg(a, 0))?, vm.to_number(arg(a, 1))?); Ok(Value::num(y.atan2(x))) };
    Math "pow" 2 |vm, _, a| { let (x, y) = (vm.to_number(arg(a, 0))?, vm.to_number(arg(a, 1))?); Ok(Value::num(convert::pow(x, y))) };
    Math "imul" 2 |vm, _, a| {
        let (x, y) = (convert::to_i32(vm.to_number(arg(a, 0))?), convert::to_i32(vm.to_number(arg(a, 1))?));
        Ok(Value::num(f64::from(x.wrapping_mul(y))))
    };
    Math "hypot" 2 |vm, _, a| {
        let mut sum = 0.0f64;
        for &v in a { sum = sum.hypot(vm.to_number(v)?); }
        Ok(Value::num(sum))
    };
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
        Ok(vm.heap.piece(&s, start, end.max(start)))
    };
    StringProto "toString" 0 |vm, this, _| unbox(vm, this, Value::is_str, "String");
    StringProto "valueOf" 0 |vm, this, _| unbox(vm, this, Value::is_str, "String");
    NumberProto "toString" 1 |vm, this, a| {
        let n = unbox(vm, this, Value::is_num, "Number")?;
        match arg(a, 0) {
            Value::UNDEFINED => vm.to_string_value(n),
            r => { let r = vm.to_number(r)?; text::radix(vm, n.as_num(), r) }
        }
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
        if vm.heap.obj(i).frozen || vm.heap.obj(i).closed {
            return Err(vm.error(ErrKind::Type, "Cannot add to an array that is fixed"));
        }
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
            let Some(&v) = elements(vm, i).get(k) else { break };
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
        let tag = if this.is_nullish() { Value::UNDEFINED } else { vm.get_named(this, S_TO_STRING_TAG)? };
        let tag = if tag.is_str() {
            &vm.to_rust_string(tag)?
        } else if this == Value::UNDEFINED {
            "Undefined"
        } else if this == Value::NULL {
            "Null"
        } else if let Some(i) = this.as_obj() {
            match vm.heap.obj(i).kind {
                Kind::Array(_) if vm.heap.obj(i).arguments => "Arguments",
                Kind::Array(_) => "Array",
                Kind::Date(_) => "Date",
                Kind::Regex(_) => "RegExp",
                Kind::Boxed(p) if p.is_str() => "String",
                Kind::Boxed(p) if p.is_num() => "Number",
                Kind::Boxed(p) if p.is_bool() => "Boolean",
                _ if vm.is_callable(this) => "Function",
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
        object::has_own(vm, this, &[this, arg(a, 0)])
    };
    ObjectProto "valueOf" 0 |vm, this, _| vm.object_of(this);
    FunctionProto "toString" 0 |vm, this, _| {
        let Some(i) = this.as_obj().filter(|_| vm.is_callable(this)) else {
            return Err(vm.error(ErrKind::Type, "Function.prototype.toString requires that 'this' be a Function"));
        };
        let written = match &vm.heap.obj(i).kind {
            Kind::Closure { func, .. } => func.text.as_ref().map(|t| (t.get(), func.clone())),
            _ => None,
        };
        let text = match written {
            Some((text, f)) => {
                let star = if f.kind.is_generator() { "*" } else { "" };
                let wait = if matches!(f.kind, crate::ast::FnKind::Async | crate::ast::FnKind::AsyncGenerator) { "async " } else { "" };
                match () {
                    _ if f.arrow => text,
                    _ if f.class => format!("class {text}"),
                    _ if f.method && f.kind == crate::ast::FnKind::Plain => format!("{}{text}", f.name),
                    _ => format!("{wait}function{star} {}{text}", f.name),
                }
            }
            None => {
                let name = vm.get_named(this, A_NAME)?;
                let name = if name.is_str() { vm.to_rust_string(name)? } else { String::new() };
                format!("function {name}() {{ [native code] }}")
            }
        };
        Ok(vm.str_value(&text))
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

fn new_table(vm: &mut Engine, a: &[Value], weak: bool, set: bool) -> Result<Value, Throw> {
    if !std::mem::take(&mut vm.constructing) {
        return Err(vm.error(ErrKind::Type, "Constructor requires 'new'"));
    }
    let t = collections::make(vm, weak, set);
    if arg(a, 0).is_nullish() {
        return Ok(t);
    }
    vm.temp.push(t);
    let it = vm.get_iter(a[0], 0)?;
    vm.temp.push(it);
    let put = |vm: &mut Engine| {
        while let Some(v) = vm.iter_next(it)? {
            vm.spend(64)?;
            vm.temp.push(v);
            let pair = match set {
                true => [v, v],
                false if v.is_obj() => {
                    [vm.get_elem(v, Value::num(0.0))?, vm.get_elem(v, Value::num(1.0))?]
                }
                false => {
                    let what = format!("Iterator value {} is not an entry object", vm.describe(v));
                    return Err(vm.error(ErrKind::Type, &what));
                }
            };
            collections::put(vm, t, &pair)?;
            vm.temp.pop();
        }
        Ok(())
    };
    let all = put(vm);
    if matches!(all, Err(Throw::Value(_))) {
        vm.iter_close(it, true)?;
    }
    let at = vm.temp.iter().rposition(|&v| v == t).expect("held");
    vm.temp.truncate(at);
    all.map(|()| t)
}

/// Runs the part of the built-ins that is written in JavaScript.
pub(crate) fn load_library(vm: &mut Engine) {
    load_source(vm, "N", include_str!("lib/core.js"), vm.library);
    let walk = vm.get_from(vm.intr.array.as_obj().expect("object"), S_ITERATOR, Value::UNDEFINED);
    let arguments = vm.intr.arguments.as_obj().expect("object");
    vm.heap.add_with(arguments, S_ITERATOR, walk.unwrap_or(Value::UNDEFINED), PLAIN & !SHOWN);
}

/// Runs a file of the library, as a function that is given `given` as
/// `name`.
pub(crate) fn load_source(vm: &mut Engine, name: &str, source: &str, given: Value) {
    let (feedback, rng) = (vm.feedback_wanted, vm.rng);
    // The limits are for scripts.
    let opts = vm.opts.clone();
    vm.opts.max_depth = opts.max_depth.max(crate::engine::LEAST_DEPTH);
    vm.opts.memory_limit = usize::MAX;
    vm.fuel = u64::MAX;
    let trail =
        std::mem::replace(&mut vm.trail, crate::trail::Trail::new(crate::trail::TrailLevel::Off));
    let full = std::mem::replace(&mut vm.trail_full, false);
    let made =
        vm.made_from(name, source, true).and_then(|f| vm.call_value(f, Value::UNDEFINED, &[given]));
    if let Err(e) = vm.finish(made) {
        panic!("the library failed: {e}");
    }
    (vm.feedback_wanted, vm.rng, vm.trail, vm.trail_full) = (feedback, rng, trail, full);
    vm.library_end = vm.funcs.len() as u32;
    vm.opts = opts;
    vm.fuel = vm.opts.fuel;
}

pub(crate) fn arg(a: &[Value], i: usize) -> Value {
    a.get(i).copied().unwrap_or(Value::UNDEFINED)
}

pub(crate) fn flat_string(vm: &mut Engine, v: Value) -> Result<Units, Throw> {
    let s = vm.to_string_value(v)?;
    Ok(vm.heap.flat(s.as_str().expect("string")))
}

/// For `new Number(x)` and friends: wraps the primitive in `this`.
/// Called without `new`, they just return the primitive.
fn boxed(vm: &mut Engine, new: bool, this: Value, prim: Value) -> Value {
    match this.as_obj() {
        Some(i) if new => {
            vm.heap.obj_mut(i).kind = Kind::Boxed(prim);
            vm.heap.sync(i);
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

pub(crate) fn this_string(vm: &mut Engine, this: Value) -> Result<Units, Throw> {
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
pub(crate) fn integer(n: f64) -> f64 {
    if n.is_nan() { 0.0 } else { n.trunc() }
}

pub(crate) fn clamp_index(n: f64, len: f64) -> f64 {
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    let len = if len.is_nan() { 0.0 } else { len };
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
    let e = vm.make_error(kind, &msg);
    if let Some(i) = arg(a, 1).as_obj()
        && vm.find_prop(i, A_CAUSE)?.is_some()
    {
        let cause = vm.get_named(a[1], A_CAUSE)?;
        vm.heap.add_with(e.as_obj().expect("object"), A_CAUSE, cause, HIDDEN);
    }
    Ok(e)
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
    if v.as_big().is_some() {
        return format!("{}n", vm.to_rust_string(v).unwrap_or_default());
    }
    let Some(i) = v.as_obj() else {
        return vm.describe(v);
    };
    if seen.contains(&i) {
        return "[Circular]".into();
    }
    let is_array = matches!(vm.heap.obj(i).kind, Kind::Array(_));
    // Functions print as a label, followed by their own properties if any.
    let label = match &vm.heap.obj(i).kind {
        Kind::Closure { func, .. } if func.name.is_empty() => Some("[Function (anonymous)]".into()),
        Kind::Closure { func, .. } => Some(format!("[Function: {}]", func.name)),
        Kind::Native(n) | Kind::Held(n, _) => {
            Some(format!("[Function: {}]", NATIVES[*n as usize].name))
        }
        Kind::Regex(r) => Some(format!("/{}/{}", r.source, r.flags)),
        Kind::Table(t) => {
            let list: Vec<_> = t.entries.iter().flatten().copied().collect();
            let (set, name) = (t.set, if t.set { "Set" } else { "Map" });
            if depth > 2 {
                return format!("[{name}]");
            }
            seen.push(i);
            let mut parts = Vec::new();
            for &(k, v) in &list {
                let k = inspect(vm, k, depth + 1, seen);
                parts.push(if set {
                    k
                } else {
                    format!("{k} => {}", inspect(vm, v, depth + 1, seen))
                });
            }
            seen.pop();
            let body =
                if parts.is_empty() { "{}".into() } else { format!("{{ {} }}", parts.join(", ")) };
            return format!("{name}({}) {body}", list.len());
        }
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
        let (_, flags) = vm.heap.find_with(vm.heap.obj(i), k).expect("own key");
        if flags & SHOWN == 0 || vm.heap.is_private(k) {
            continue;
        }
        let name = vm.heap.atom_text(k);
        let name = match vm.heap.is_name(k) {
            false => format!("[Symbol({name})]"),
            true if is_identifier(&name) => name,
            true => quote(&name),
        };
        if flags & ACCESSOR != 0 {
            parts.push(format!("{name}: [Getter/Setter]"));
            continue;
        }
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
    let (reflect, json) = (vm.new_object(), vm.new_object());
    vm.library = vm.new_object();
    let mut ctors: Vec<(&str, Value)> = Vec::new();
    // Constructors first, as others belong to them.
    for (n, native) in NATIVES.iter().enumerate().filter(|(_, n)| n.owner == Owner::Global) {
        ctors.push((native.name, vm.heap.new_obj(vm.intr.function, Kind::Native(n as u16))));
    }
    let ctor = |name: &str| ctors.iter().find(|(n, _)| *n == name).expect("constructor").1;
    for (n, native) in NATIVES.iter().enumerate() {
        let f = match native.owner {
            Owner::Global => ctor(native.name),
            _ => vm.heap.new_obj(vm.intr.function, Kind::Native(n as u16)),
        };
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
            Owner::ObjectOf => ctor("Object"),
            Owner::ArrayOf => ctor("Array"),
            Owner::StringOf => ctor("String"),
            Owner::PromiseOf => ctor("Promise"),
            Owner::Reflect => reflect,
            Owner::Json => json,
            Owner::PromiseProto => i.promise,
            Owner::RegexProto => i.regex,
            Owner::GeneratorProto => i.generators[0],
            Owner::Lib => vm.library,
        };
        let a = vm.heap.atom(native.name);
        vm.heap.add_with(owner.as_obj().expect("object"), a, f, HIDDEN);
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
        ("Symbol", i.symbol),
        ("BigInt", i.bigint),
        ("Promise", i.promise),
        ("ArrayBuffer", i.buffer),
        ("Map", i.tables[0]),
        ("Set", i.tables[1]),
        ("WeakMap", i.tables[2]),
        ("WeakSet", i.tables[3]),
    ];
    protos.extend(ERROR_NAMES.iter().zip(i.errors).map(|(n, p)| (*n, p)));
    for (name, proto) in protos {
        let ctor = ctor(name);
        let (c, p) = (ctor.as_obj().expect("object"), proto.as_obj().expect("object"));
        vm.heap.add_with(c, A_PROTOTYPE, proto, 0);
        vm.heap.add_with(p, A_CONSTRUCTOR, ctor, HIDDEN);
        if ERROR_NAMES.contains(&name) {
            let (n, empty) = (vm.str_value(name), vm.str_value(""));
            vm.heap.add_with(p, A_NAME, n, HIDDEN);
            vm.heap.add_with(p, A_MESSAGE, empty, HIDDEN);
        }
    }
    let empty = vm.str_value("");
    for (p, v) in [
        (vm.intr.number, Value::num(0.0)),
        (vm.intr.boolean, Value::FALSE),
        (vm.intr.string, empty),
    ] {
        let i = p.as_obj().expect("object");
        vm.heap.obj_mut(i).kind = Kind::Boxed(v);
        vm.heap.sync(i);
    }
    let custom = ctor("CustomEvent");
    // `(function f() {}).__proto__` can be called: it does nothing.
    for name in &ERROR_NAMES[1..7] {
        let p = ctor("Error");
        vm.heap.set_proto(ctor(name).as_obj().expect("object"), p);
    }
    let event = vm.intr.event;
    vm.heap.add_with(custom.as_obj().expect("object"), A_PROTOTYPE, event, 0);
    let number = ctor("Number");
    let consts = [
        (math, "PI", std::f64::consts::PI),
        (math, "E", std::f64::consts::E),
        (math, "LN2", std::f64::consts::LN_2),
        (math, "LN10", std::f64::consts::LN_10),
        (math, "LOG2E", std::f64::consts::LOG2_E),
        (math, "LOG10E", std::f64::consts::LOG10_E),
        (math, "SQRT2", std::f64::consts::SQRT_2),
        (math, "SQRT1_2", std::f64::consts::FRAC_1_SQRT_2),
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
        vm.heap.add_with(owner.as_obj().expect("object"), a, Value::num(v), 0);
    }
    let globals = [
        ("console", console),
        ("Math", math),
        ("Reflect", reflect),
        ("JSON", json),
        ("document", document),
        ("globalThis", vm.global),
        ("window", vm.global),
        ("self", vm.global),
    ];
    for (k, v) in globals {
        let a = vm.heap.atom(k);
        vm.heap.add_with(vm.global.as_obj().expect("global"), a, v, HIDDEN);
    }
}
