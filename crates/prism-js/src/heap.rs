// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The heap: strings, objects, shapes and property names, plus a simple
//! mark-and-sweep garbage collector.
//!
//! Everything lives in arenas (big vectors) and is found by index, so
//! nothing moves. The collector marks everything it can reach from the
//! roots, then frees the rest and puts their slots on a free list.

use crate::value::Value;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;

/// A small, fast, repeatable hasher (the "Fx" hash used inside rustc).
/// Repeatable hashing keeps every run the same, which Light Trail needs.
#[derive(Default)]
pub(crate) struct Fx(u64);
impl Hasher for Fx {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }
    fn write_u16(&mut self, n: u16) {
        self.write_u64(n as u64)
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n as u64)
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64)
    }
}
pub(crate) type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

/// An interned property name. Two equal names always get the same atom,
/// so comparing names is comparing two numbers.
pub type Atom = u32;

/// Names the engine itself needs, interned first so their atoms are fixed.
pub(crate) const WELL_KNOWN: &[&str] = &[
    "length",
    "prototype",
    "constructor",
    "name",
    "message",
    "stack",
    "toString",
    "valueOf",
    "undefined",
    "NaN",
    "Infinity",
    "value",
    "done",
    "get",
    "set",
    "next",
    "then",
    "index",
    "lastIndex",
    "callee",
    "enumerable",
    "configurable",
    "writable",
    "return",
    "throw",
    "cause",
    "raw",
    "__proto__",
];
/// Symbols the language itself uses, after [`WELL_KNOWN`] in this order.
pub(crate) const SYMBOLS: &[&str] = &[
    "iterator",
    "asyncIterator",
    "hasInstance",
    "toPrimitive",
    "toStringTag",
    "species",
    "isConcatSpreadable",
    "unscopables",
    "match",
    "matchAll",
    "replace",
    "search",
    "split",
];
pub(crate) const A_LENGTH: Atom = 0;
pub(crate) const A_PROTOTYPE: Atom = 1;
pub(crate) const A_CONSTRUCTOR: Atom = 2;
pub(crate) const A_NAME: Atom = 3;
pub(crate) const A_MESSAGE: Atom = 4;
pub(crate) const A_STACK: Atom = 5;
pub(crate) const A_TO_STRING: Atom = 6;
pub(crate) const A_VALUE_OF: Atom = 7;
pub(crate) const A_VALUE: Atom = 11;
pub(crate) const A_DONE: Atom = 12;
pub(crate) const A_GET: Atom = 13;
pub(crate) const A_SET: Atom = 14;
pub(crate) const A_NEXT: Atom = 15;
pub(crate) const A_THEN: Atom = 16;
pub(crate) const A_INDEX: Atom = 17;
pub(crate) const A_LAST_INDEX: Atom = 18;
pub(crate) const A_ENUMERABLE: Atom = 20;
pub(crate) const A_CONFIGURABLE: Atom = 21;
pub(crate) const A_WRITABLE: Atom = 22;
pub(crate) const A_RETURN: Atom = 23;
pub(crate) const A_THROW: Atom = 24;
pub(crate) const A_CAUSE: Atom = 25;
pub(crate) const A_RAW: Atom = 26;
pub(crate) const S_ITERATOR: Atom = 28;
pub(crate) const S_ASYNC_ITERATOR: Atom = 29;
pub(crate) const S_HAS_INSTANCE: Atom = 30;
pub(crate) const S_TO_PRIMITIVE: Atom = 31;
pub(crate) const S_TO_STRING_TAG: Atom = 32;

/// What can be done with a property: its value changed, seen by `for-in`,
/// and deleted or defined anew.
pub(crate) const WRITE: u8 = 1;
pub(crate) const SHOWN: u8 = 2;
pub(crate) const CONFIG: u8 = 4;
/// Its value is a [`Kind::Accessor`].
pub(crate) const ACCESSOR: u8 = 8;
/// A property as `obj.x = 1` makes it, and as methods of classes are.
pub(crate) const PLAIN: u8 = WRITE | SHOWN | CONFIG;
pub(crate) const HIDDEN: u8 = WRITE | CONFIG;

/// What an atom stands for: a name, a symbol, or a class's `#name`.
const NAME: u8 = 0;
const SYMBOL: u8 = 1;
const PRIVATE: u8 = 2;

/// The text of a string, or a part of a longer one that it shares.
#[derive(Clone)]
pub(crate) struct Units {
    all: Rc<[u16]>,
    from: u32,
    to: u32,
}

impl Units {
    /// Whether both are the same text in memory.
    pub fn is(&self, other: &Units) -> bool {
        Rc::ptr_eq(&self.all, &other.all) && (self.from, self.to) == (other.from, other.to)
    }

    /// The bytes it keeps, as far as nobody else does.
    fn weight(&self) -> usize {
        match self.len() < self.all.len() {
            true if Rc::strong_count(&self.all) > 1 => 0,
            _ => self.all.len() * 2,
        }
    }
}

impl std::ops::Deref for Units {
    type Target = [u16];
    #[inline]
    fn deref(&self) -> &[u16] {
        &self.all[self.from as usize..self.to as usize]
    }
}

impl PartialEq for Units {
    fn eq(&self, other: &Units) -> bool {
        self.is(other) || **self == **other
    }
}

impl From<Rc<[u16]>> for Units {
    fn from(all: Rc<[u16]>) -> Units {
        let to = all.len() as u32;
        Units { all, from: 0, to }
    }
}

/// Parts of a string from this long on share its text.
const SHARED: usize = 128;

/// A string's text: either flat UTF-16, or a "rope" that joins two
/// strings without copying them (flattened the first time it is read).
pub(crate) enum Str {
    Flat(Units),
    Rope { left: u32, right: u32, len: u32 },
}

/// What kind of object this is.
pub(crate) enum Kind {
    Plain,
    /// Dense elements; holes are [`Value::HOLE`].
    Array(Vec<Value>),
    /// A JavaScript function: its compiled code, the scope it closes over,
    /// and (for arrow functions) the `this` it captured.
    Closure {
        func: Rc<crate::compiler::Func>,
        env: Value,
        this: Value,
    },
    /// A built-in function, by its index in the native table.
    Native(u16),
    /// A scope that holds captured variables in `slots`.
    Scope {
        parent: Value,
    },
    /// A DOM node, or one view of it (see [`crate::node`]).
    Node(u32, crate::node::View),
    /// A list of nodes (see [`crate::page`]).
    List(Box<crate::page::List>),
    /// A number, string or boolean wrapped in an object (`new Number(1)`).
    Boxed(Value),
    /// The functions behind a property (see [`ACCESSOR`]).
    Accessor {
        get: Value,
        set: Value,
    },
    /// A built-in function that carries a value.
    Held(u16, Value),
    /// `f.bind(this, ...args)`
    Bound(Box<(Value, Value, Vec<Value>)>),
    Proxy {
        target: Value,
        handler: Value,
    },
    Gen(Box<crate::pause::Gen>),
    Promise(Box<crate::pause::Promise>),
    Iter(Box<crate::iter::Iter>),
    /// A `Map` or `Set`, weak or not.
    Table(Box<crate::collections::Table>),
    Regex(Box<crate::regex::Regex>),
    Date(f64),
    /// An `ArrayBuffer`.
    Bytes(Bytes),
    /// A typed array or a `DataView` on one.
    View(crate::bytes::View),
}

/// The bytes of a buffer: its own, or those of something outside the heap,
/// like the memory of a WebAssembly module.
pub(crate) enum Bytes {
    Own(Vec<u8>),
    #[cfg(feature = "wasm")]
    Outside(std::ptr::NonNull<u8>, usize),
}

impl Bytes {
    /// # Safety
    /// They must stay there, and be changed by nobody while one looks at
    /// them, for as long as this lives.
    #[cfg(feature = "wasm")]
    pub unsafe fn outside(at: *mut u8, size: usize) -> Bytes {
        match std::ptr::NonNull::new(at) {
            Some(at) if size > 0 => Bytes::Outside(at, size),
            _ => Bytes::default(),
        }
    }

    /// How many bytes it takes in the heap.
    fn weight(&self) -> usize {
        match self {
            Bytes::Own(b) => b.capacity(),
            #[cfg(feature = "wasm")]
            Bytes::Outside(..) => 0,
        }
    }
}

impl Default for Bytes {
    fn default() -> Bytes {
        Bytes::Own(Vec::new())
    }
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Bytes::Own(b) => b,
            // SAFETY: as `outside` asks.
            #[cfg(feature = "wasm")]
            Bytes::Outside(at, size) => unsafe { std::slice::from_raw_parts(at.as_ptr(), *size) },
        }
    }
}

impl std::ops::DerefMut for Bytes {
    fn deref_mut(&mut self) -> &mut [u8] {
        match self {
            Bytes::Own(b) => b,
            // SAFETY: as `outside` asks.
            #[cfg(feature = "wasm")]
            Bytes::Outside(at, size) => unsafe {
                std::slice::from_raw_parts_mut(at.as_ptr(), *size)
            },
        }
    }
}

/// One object. Named properties live in `slots`, at the offsets their
/// shape gives. Very big objects switch to a dictionary instead.
pub(crate) struct Obj {
    pub proto: Value,
    pub shape: u32,
    pub slots: Vec<Value>,
    pub kind: Kind,
    pub dict: Option<Box<FxMap<Atom, (u32, u8)>>>,
    /// `Object.preventExtensions`: it gets no new properties.
    pub closed: bool,
    /// An array whose elements cannot change (`Object.freeze`), or the
    /// `arguments` of a call.
    pub frozen: bool,
    pub arguments: bool,
    /// Others were found to have properties from it, or through it.
    pub above: bool,
}

impl Obj {
    pub fn new(proto: Value, kind: Kind) -> Obj {
        Obj {
            proto,
            shape: 0,
            slots: Vec::new(),
            kind,
            dict: None,
            closed: false,
            frozen: false,
            arguments: false,
            above: false,
        }
    }
}

/// A hidden class: the list of property names an object has, in order.
/// Objects built the same way share a shape, so a shape id tells you
/// where each property is stored.
pub(crate) struct Shape {
    pub keys: Box<[Atom]>,
    pub flags: Box<[u8]>,
}

/// The shape id given to objects in dictionary mode.
pub(crate) const DICT_SHAPE: u32 = u32::MAX;
/// After this many properties an object becomes a dictionary.
const MAX_SHAPE_KEYS: usize = 64;

/// Each object's shape and where its property values are (and, for an
/// array, where its elements are and how many), in a fixed layout that
/// Ray code reads to check an inline cache or read an element by itself
/// (V8 keeps the same facts at fixed offsets in every object). Kept exact
/// by `sync`, which every change to them calls: `alloc`, `add_prop`,
/// `make_dict`, the collector and the array methods.
#[repr(C, align(32))]
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Fast {
    pub shape: u32,
    /// For an array: how many elements.
    pub len: u32,
    pub slots: *const Value,
    /// For an array: its elements; null for anything else.
    pub elems: *const Value,
    /// The object it is made from, or for a scope the one around it:
    /// `NOWHERE` if there is none.
    pub up: u32,
    /// What kind of object it is (see `mark`).
    pub mark: u32,
}

/// No object has this number.
pub(crate) const NOWHERE: u32 = u32::MAX;

/// A number for each kind of object whose own properties are only those
/// stored and those of its kind, the same for all; 0 for any other.
fn mark(o: &Obj) -> u32 {
    match o.kind {
        Kind::Plain => 1,
        Kind::Array(_) if !o.frozen => ARRAY_MARK,
        Kind::Array(_) => 3,
        Kind::Closure { .. } => 4,
        Kind::Native(_) => 5,
        Kind::Promise(_) => 6,
        Kind::Date(_) => 7,
        Kind::Regex(_) => 8,
        Kind::Bytes(_) => 9,
        Kind::View(_) => 10,
        Kind::Table(_) => 11,
        Kind::Gen(_) => 12,
        Kind::Iter(_) => 13,
        _ => 0,
    }
}

/// In an instruction's cache, for one object only, and for any string.
pub(crate) const ONE_MARK: u32 = 100;
pub(crate) const STRING_MARK: u32 = 101;

/// The `mark` of an array whose elements can be changed.
pub(crate) const ARRAY_MARK: u32 = 2;

const FREED: Fast = Fast {
    shape: DICT_SHAPE,
    len: 0,
    slots: std::ptr::null(),
    elems: std::ptr::null(),
    up: NOWHERE,
    mark: 0,
};

/// The heap.
pub(crate) struct Heap {
    /// Functions are compiled when they are first called.
    pub lazy: bool,
    pub objs: Vec<Option<Obj>>,
    /// One `Fast` per entry of `objs` (a freed object has `DICT_SHAPE`,
    /// which no inline cache holds).
    fast: Vec<Fast>,
    /// Where `fast` starts now (it moves when it grows); Ray code reads it.
    pub fast_ptr: usize,
    /// Counts the changes to objects that others were found to have their
    /// properties from (see [`crate::feedback::Far`]).
    pub turns: u32,
    pub strs: Vec<Option<Str>>,
    free_objs: Vec<u32>,
    free_strs: Vec<u32>,
    pub shapes: Vec<Shape>,
    /// The shape you get by adding a property to a shape.
    next_shape: FxMap<(u32, Atom, u8), u32>,
    atom_map: FxMap<Rc<[u16]>, Atom>,
    pub atoms: Vec<(Rc<[u16]>, Option<u32>)>,
    /// What each atom is, and the array index it reads as (or `u32::MAX`).
    atom_kinds: Vec<(u8, u32)>,
    pub bigs: Vec<num_bigint::BigInt>,
    /// The atoms of small array indexes, made when first needed.
    index_atoms: Vec<Atom>,
    /// Bytes in use, roughly.
    pub bytes: usize,
    /// Bytes used by atoms. Atoms are never freed, so this part of
    /// `bytes` stays after a collection.
    atom_bytes: usize,
    /// Collect once `bytes` passes this.
    pub next_gc: usize,
    pub collections: u64,
    /// The global object, and where it kept what was deleted from it. Code
    /// remembers the places of globals, so one that comes back gets its own.
    pub global: u32,
    /// The atoms of the strings that are names.
    pub names: FxMap<u32, Atom>,
    /// The strings of one letter.
    letters: Box<[Option<Value>; 128]>,
    left: FxMap<Atom, u32>,
}

const OBJ_BYTES: usize = std::mem::size_of::<Obj>() + 16;

impl Heap {
    pub fn new() -> Heap {
        let mut h = Heap {
            lazy: false,
            objs: Vec::new(),
            fast: Vec::new(),
            fast_ptr: 0,
            turns: 0,
            strs: Vec::new(),
            free_objs: Vec::new(),
            free_strs: Vec::new(),
            shapes: vec![Shape { keys: Box::new([]), flags: Box::new([]) }],
            next_shape: FxMap::default(),
            atom_kinds: Vec::new(),
            bigs: Vec::new(),
            index_atoms: Vec::new(),
            atom_map: FxMap::default(),
            atoms: Vec::new(),
            bytes: 0,
            atom_bytes: 0,
            next_gc: 1 << 20,
            collections: 0,
            global: NOWHERE,
            names: FxMap::default(),
            letters: Box::new([None; 128]),
            left: FxMap::default(),
        };
        for w in WELL_KNOWN {
            h.atom(w);
        }
        for s in SYMBOLS {
            h.symbol(&format!("Symbol.{s}"));
        }
        h
    }

    /// Interns a Rust string as an atom.
    pub fn atom(&mut self, s: &str) -> Atom {
        let units: Vec<u16> = s.encode_utf16().collect();
        self.atom16(&units)
    }

    /// Interns UTF-16 text as an atom.
    pub fn atom16(&mut self, s: &[u16]) -> Atom {
        if let Some(&a) = self.atom_map.get(s) {
            return a;
        }
        let rc: Rc<[u16]> = s.into();
        let a = self.atoms.len() as Atom;
        self.atom_bytes += 48 + s.len() * 2;
        self.bytes += 48 + s.len() * 2;
        self.atoms.push((rc.clone(), None));
        self.atom_kinds.push((NAME, crate::convert::array_index(s).unwrap_or(u32::MAX)));
        self.atom_map.insert(rc, a);
        a
    }

    /// Makes a new symbol. Two with the same words are still two.
    pub fn symbol(&mut self, words: &str) -> Atom {
        self.fresh(words, SYMBOL)
    }

    /// Makes the hidden name behind a class's `#name`.
    pub fn private(&mut self, name: &str) -> Atom {
        self.fresh(name, PRIVATE)
    }

    fn fresh(&mut self, words: &str, kind: u8) -> Atom {
        let units: Vec<u16> = words.encode_utf16().collect();
        let a = self.atoms.len() as Atom;
        self.atom_bytes += 48;
        self.bytes += 48;
        self.atoms.push((units.into(), None));
        self.atom_kinds.push((kind, u32::MAX));
        a
    }

    pub fn is_name(&self, a: Atom) -> bool {
        self.atom_kinds[a as usize].0 == NAME
    }
    pub fn is_private(&self, a: Atom) -> bool {
        self.atom_kinds[a as usize].0 == PRIVATE
    }
    /// The array index a name reads as.
    pub fn index_of(&self, a: Atom) -> Option<u32> {
        Some(self.atom_kinds[a as usize].1).filter(|&n| n != u32::MAX)
    }

    /// The name of an array index.
    pub fn index_atom(&mut self, n: u32) -> Atom {
        if let Some(&a) = self.index_atoms.get(n as usize) {
            return a;
        }
        let a = self.atom(&n.to_string());
        if n as usize == self.index_atoms.len() && n < 4096 {
            self.index_atoms.push(a);
        }
        a
    }

    /// A key as scripts see it: a string or a symbol.
    pub fn key_value(&mut self, a: Atom) -> Value {
        if self.is_name(a) { self.atom_value(a) } else { Value::sym(a) }
    }

    /// The text of an atom.
    pub fn atom_text(&self, a: Atom) -> String {
        String::from_utf16_lossy(&self.atoms[a as usize].0)
    }

    /// The string value for an atom. It is made once and never freed.
    pub fn atom_value(&mut self, a: Atom) -> Value {
        let value = |s: u32, name: bool| if name { Value::name(s) } else { Value::str(s) };
        if let Some(s) = self.atoms[a as usize].1 {
            return value(s, self.is_name(a));
        }
        let units = self.atoms[a as usize].0.clone();
        let s = self.alloc_str(Str::Flat(units.into()));
        self.atoms[a as usize].1 = Some(s);
        self.names.insert(s, a);
        value(s, self.is_name(a))
    }

    pub fn alloc_str(&mut self, s: Str) -> u32 {
        self.bytes += 32 + if let Str::Flat(u) = &s { u.weight() } else { 0 };
        if let Some(i) = self.free_strs.pop() {
            self.strs[i as usize] = Some(s);
            i
        } else {
            self.strs.push(Some(s));
            (self.strs.len() - 1) as u32
        }
    }

    /// Makes a new string value from UTF-16 text.
    pub fn string(&mut self, units: &[u16]) -> Value {
        match *units {
            // Those of one letter are made once.
            [c] if c < 128 => match self.letters[usize::from(c)] {
                Some(v) => v,
                None => {
                    let a = self.atom16(units);
                    let v = self.atom_value(a);
                    self.letters[usize::from(c)] = Some(v);
                    v
                }
            },
            _ => Value::str(self.alloc_str(Str::Flat(Rc::<[u16]>::from(units).into()))),
        }
    }

    /// A part of a string's text as a string.
    pub fn piece(&mut self, text: &Units, from: usize, to: usize) -> Value {
        if to - from < SHARED {
            return self.string(&text[from..to]);
        }
        let (from, to) = (text.from + from as u32, text.from + to as u32);
        Value::str(self.alloc_str(Str::Flat(Units { all: text.all.clone(), from, to })))
    }

    /// The number of UTF-16 units in a string.
    pub fn str_len(&self, s: u32) -> usize {
        match self.strs[s as usize].as_ref().expect("live string") {
            Str::Flat(u) => u.len(),
            Str::Rope { len, .. } => *len as usize,
        }
    }

    /// The flat text of a string, flattening a rope first if needed.
    pub fn flat(&mut self, s: u32) -> Units {
        if let Some(Str::Flat(u)) = &self.strs[s as usize] {
            return u.clone();
        }
        // Walk the rope with an explicit stack, so deep ropes cannot
        // overflow the Rust stack.
        let mut out = Vec::with_capacity(self.str_len(s));
        let mut stack = vec![s];
        while let Some(i) = stack.pop() {
            match self.strs[i as usize].as_ref().expect("live string") {
                Str::Flat(u) => out.extend_from_slice(u),
                Str::Rope { left, right, .. } => {
                    stack.push(*right);
                    stack.push(*left);
                }
            }
        }
        self.bytes += out.len() * 2;
        let rc: Units = Rc::<[u16]>::from(out).into();
        self.strs[s as usize] = Some(Str::Flat(rc.clone()));
        rc
    }

    pub fn alloc(&mut self, o: Obj) -> Value {
        self.bytes += OBJ_BYTES + o.slots.len() * 8;
        let i = if let Some(i) = self.free_objs.pop() {
            self.objs[i as usize] = Some(o);
            i
        } else {
            self.objs.push(Some(o));
            (self.objs.len() - 1) as u32
        };
        self.sync(i);
        Value::obj(i)
    }

    /// What object `i`'s entry in the fast table should say.
    fn entry(&self, i: usize) -> Fast {
        let Some(o) = &self.objs[i] else { return FREED };
        let (elems, len) = match &o.kind {
            Kind::Array(e) => (e.as_ptr(), e.len().min(u32::MAX as usize) as u32),
            _ => (std::ptr::null(), 0),
        };
        let up = match &o.kind {
            Kind::Scope { parent } => parent,
            _ => &o.proto,
        };
        let up = up.as_obj().unwrap_or(NOWHERE);
        Fast { shape: o.shape, len, slots: o.slots.as_ptr(), elems, up, mark: mark(o) }
    }

    /// Updates object `i`'s entry in the fast table. Call it after any
    /// change to the object's shape, property values or array elements.
    #[inline]
    pub fn sync(&mut self, i: u32) {
        let f = self.entry(i as usize);
        if self.objs[i as usize].as_ref().is_some_and(|o| o.above) {
            self.turns = self.turns.wrapping_add(1);
        }
        match self.fast.get_mut(i as usize) {
            Some(slot) => *slot = f,
            None => {
                self.fast.push(f);
                self.fast_ptr = self.fast.as_ptr() as usize;
            }
        }
    }

    /// The entry of object `i` in the fast table.
    #[inline(always)]
    pub fn fast(&self, i: u32) -> &Fast {
        &self.fast[i as usize]
    }

    /// Gives object `i` another prototype.
    pub fn set_proto(&mut self, i: u32, proto: Value) {
        self.obj_mut(i).proto = proto;
        self.sync(i);
    }

    /// Makes a new object with the given prototype and kind.
    pub fn new_obj(&mut self, proto: Value, kind: Kind) -> Value {
        self.alloc(Obj::new(proto, kind))
    }

    pub fn obj(&self, i: u32) -> &Obj {
        self.objs[i as usize].as_ref().expect("live object")
    }
    pub fn obj_mut(&mut self, i: u32) -> &mut Obj {
        self.objs[i as usize].as_mut().expect("live object")
    }

    /// Finds an own named property's slot offset.
    #[inline]
    pub fn find(&self, o: &Obj, key: Atom) -> Option<usize> {
        match &o.dict {
            Some(d) => d.get(&key).map(|&(i, _)| i as usize),
            None => self.shapes[o.shape as usize].keys.iter().position(|&k| k == key),
        }
    }

    /// The same, and what can be done with it.
    #[inline]
    pub fn find_with(&self, o: &Obj, key: Atom) -> Option<(usize, u8)> {
        match &o.dict {
            Some(d) => d.get(&key).map(|&(i, f)| (i as usize, f)),
            None => {
                let shape = &self.shapes[o.shape as usize];
                shape.keys.iter().position(|&k| k == key).map(|i| (i, shape.flags[i]))
            }
        }
    }

    /// Adds a new own property (the caller checked that it is missing).
    pub fn add_prop(&mut self, i: u32, key: Atom, v: Value) {
        self.add_with(i, key, v, PLAIN);
    }

    pub fn add_with(&mut self, i: u32, key: Atom, v: Value, flags: u8) {
        self.bytes += 8;
        let (shape, len) = {
            let o = self.obj(i);
            (o.shape, o.slots.len())
        };
        if shape != DICT_SHAPE && len >= MAX_SHAPE_KEYS {
            self.make_dict(i);
        }
        if shape == DICT_SHAPE || len >= MAX_SHAPE_KEYS {
            let back = if i == self.global { self.left.remove(&key) } else { None };
            let o = self.obj_mut(i);
            if let Some(at) = back {
                o.dict.as_mut().expect("dictionary").insert(key, (at, flags));
                o.slots[at as usize] = v;
                return self.sync(i);
            }
            o.dict.as_mut().expect("dictionary").insert(key, (len as u32, flags));
            o.slots.push(v);
            self.sync(i);
            return;
        }
        let next = self.transition(shape, key, flags);
        let o = self.obj_mut(i);
        o.shape = next;
        o.slots.push(v);
        self.sync(i);
    }

    /// Adds the property that makes the object one of shape `next`.
    #[inline]
    pub fn add_as(&mut self, i: u32, next: u32, v: Value) {
        self.bytes += 8;
        let o = self.obj_mut(i);
        o.shape = next;
        o.slots.push(v);
        self.sync(i);
    }

    /// The shape you get by adding `key` to `shape`, made once and shared.
    fn transition(&mut self, shape: u32, key: Atom, flags: u8) -> u32 {
        if let Some(&s) = self.next_shape.get(&(shape, key, flags)) {
            return s;
        }
        let old = &self.shapes[shape as usize];
        let keys = old.keys.iter().copied().chain([key]).collect();
        let all = old.flags.iter().copied().chain([flags]).collect();
        let id = self.shapes.len() as u32;
        self.shapes.push(Shape { keys, flags: all });
        self.next_shape.insert((shape, key, flags), id);
        id
    }

    /// Changes what can be done with own properties: `f` is given each one's
    /// name and flags. The object gets the shape it would have had if it had
    /// been made that way.
    pub fn reflag(&mut self, i: u32, mut f: impl FnMut(Atom, u8) -> u8) {
        if let Some(d) = &mut self.obj_mut(i).dict {
            d.iter_mut().for_each(|(k, v)| v.1 = f(*k, v.1));
            return self.sync(i);
        }
        let old = &self.shapes[self.obj(i).shape as usize];
        let all: Vec<(Atom, u8)> =
            old.keys.iter().zip(&old.flags).map(|(&k, &v)| (k, f(k, v))).collect();
        let shape = all.into_iter().fold(0, |s, (k, v)| self.transition(s, k, v));
        self.obj_mut(i).shape = shape;
        self.sync(i);
    }

    /// Takes an own property away.
    pub fn remove_prop(&mut self, i: u32, key: Atom) {
        let o = self.obj(i);
        let Some(off) = self.find(o, key) else { return };
        // The newest property of a small object: go back to the shape before.
        if o.dict.is_none() && off + 1 == o.slots.len() && i != self.global {
            let old = &self.shapes[o.shape as usize];
            let all: Vec<(Atom, u8)> =
                old.keys.iter().copied().zip(old.flags.iter().copied()).take(off).collect();
            let shape = all.into_iter().fold(0, |s, (k, v)| self.transition(s, k, v));
            let o = self.obj_mut(i);
            o.shape = shape;
            o.slots.pop();
            self.sync(i);
            return;
        }
        self.make_dict(i);
        if i == self.global {
            self.left.insert(key, off as u32);
        }
        let o = self.obj_mut(i);
        o.dict.as_mut().expect("dictionary").remove(&key);
        o.slots[off] = Value::UNDEFINED;
        self.sync(i);
    }

    /// Turns an object into a dictionary, for one with many properties.
    pub fn make_dict(&mut self, i: u32) {
        let o = self.obj(i);
        if o.dict.is_some() {
            return;
        }
        let shape = &self.shapes[o.shape as usize];
        let all = shape.keys.iter().zip(&shape.flags).enumerate();
        let dict = all.map(|(n, (&k, &f))| (k, (n as u32, f))).collect();
        let o = self.obj_mut(i);
        o.dict = Some(Box::new(dict));
        o.shape = DICT_SHAPE;
        self.sync(i);
    }

    /// The own property names of an object, in the order they were added.
    pub fn keys(&self, o: &Obj) -> Vec<Atom> {
        match &o.dict {
            Some(d) => {
                let mut v: Vec<(u32, Atom)> = d.iter().map(|(&k, &(i, _))| (i, k)).collect();
                v.sort_unstable();
                v.into_iter().map(|(_, k)| k).collect()
            }
            None => self.shapes[o.shape as usize].keys.to_vec(),
        }
    }

    /// Marks everything reachable from `roots`, then frees the rest.
    /// Returns how many objects and strings were freed.
    pub fn collect(&mut self, roots: impl Iterator<Item = Value>) -> (usize, usize) {
        // A change that did not call `sync` would let Ray read what is gone.
        #[cfg(debug_assertions)]
        for i in 0..self.objs.len() {
            let same = self.fast[i] == self.entry(i);
            assert!(same, "object {i} changed without `sync`");
        }
        let mut obj_mark = vec![false; self.objs.len()];
        let mut str_mark = vec![false; self.strs.len()];
        for (_, s) in &self.atoms {
            if let Some(s) = s {
                str_mark[*s as usize] = true;
            }
        }
        let mut work: Vec<Value> = roots.collect();
        let mut weak: Vec<u32> = Vec::new();
        loop {
            let Some(v) = work.pop() else {
                // What a weak map keeps for something still in use is in use.
                for &i in &weak {
                    if let Some(Obj { kind: Kind::Table(t), .. }) = &self.objs[i as usize] {
                        for &(k, v) in t.entries.iter().flatten() {
                            let used = |v: Value| match (v.as_obj(), v.as_str()) {
                                (Some(i), _) => obj_mark[i as usize],
                                (_, Some(s)) => str_mark[s as usize],
                                _ => true,
                            };
                            if used(k) && !used(v) {
                                work.push(v);
                            }
                        }
                    }
                }
                if work.is_empty() {
                    break;
                }
                continue;
            };
            if let Some(s) = v.as_str() {
                if !std::mem::replace(&mut str_mark[s as usize], true)
                    && let Some(Str::Rope { left, right, .. }) = &self.strs[s as usize]
                {
                    work.push(Value::str(*left));
                    work.push(Value::str(*right));
                }
            } else if let Some(i) = v.as_obj() {
                if std::mem::replace(&mut obj_mark[i as usize], true) {
                    continue;
                }
                // A temporary register can still hold an old value whose
                // object is gone (see `Func::vars_end`). It is never read,
                // so it is skipped here.
                let Some(o) = self.objs[i as usize].as_ref() else { continue };
                work.push(o.proto);
                work.extend_from_slice(&o.slots);
                match &o.kind {
                    Kind::Array(e) => work.extend_from_slice(e),
                    Kind::Closure { env, this, .. } => work.extend([*env, *this]),
                    Kind::Scope { parent } | Kind::Boxed(parent) => work.push(*parent),
                    Kind::Plain | Kind::Native(_) | Kind::Node(..) | Kind::List(_) => {}
                    Kind::Accessor { get, set } => work.extend([*get, *set]),
                    Kind::Held(_, v) => work.push(*v),
                    Kind::Bound(b) => {
                        work.extend([b.0, b.1]);
                        work.extend_from_slice(&b.2);
                    }
                    Kind::Proxy { target, handler } => work.extend([*target, *handler]),
                    Kind::Gen(g) => g.trace(&mut work),
                    Kind::Promise(p) => p.trace(&mut work),
                    Kind::Iter(it) => work.extend([it.from, it.next]),
                    Kind::Table(t) if t.weak => weak.push(i),
                    Kind::Table(t) => {
                        t.entries.iter().flatten().for_each(|e| work.extend([e.0, e.1]))
                    }
                    Kind::View(v) => work.push(v.buffer),
                    Kind::Regex(_) | Kind::Date(_) | Kind::Bytes(_) => {}
                }
            }
        }
        for i in weak {
            if let Some(Obj { kind: Kind::Table(t), .. }) = &mut self.objs[i as usize] {
                t.retain(|k| k.as_obj().is_none_or(|k| obj_mark[k as usize]));
            }
        }
        let mut freed = (0, 0);
        let mut bytes = self.atom_bytes;
        for (i, slot) in self.objs.iter_mut().enumerate() {
            match slot {
                Some(o) if obj_mark[i] => {
                    let elems = match &o.kind {
                        Kind::Array(e) => e.capacity(),
                        Kind::Bytes(b) => b.weight() / 8,
                        Kind::Table(t) => t.entries.capacity() * 6,
                        _ => 0,
                    };
                    bytes += OBJ_BYTES + (o.slots.capacity() + elems) * 8;
                }
                Some(o) => {
                    if o.above {
                        self.turns = self.turns.wrapping_add(1);
                    }
                    *slot = None;
                    self.free_objs.push(i as u32);
                    self.fast[i] = FREED;
                    freed.0 += 1;
                }
                None => {}
            }
        }
        for (i, slot) in self.strs.iter_mut().enumerate() {
            match slot {
                Some(s) if str_mark[i] => {
                    bytes += 32 + if let Str::Flat(u) = s { u.weight() } else { 0 }
                }
                Some(_) => {
                    *slot = None;
                    self.free_strs.push(i as u32);
                    freed.1 += 1;
                }
                None => {}
            }
        }
        self.bytes = bytes;
        self.next_gc = (bytes * 2).max(4 << 20);
        self.collections += 1;
        freed
    }
}
