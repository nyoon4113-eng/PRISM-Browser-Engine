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
];
pub(crate) const A_LENGTH: Atom = 0;
pub(crate) const A_PROTOTYPE: Atom = 1;
pub(crate) const A_CONSTRUCTOR: Atom = 2;
pub(crate) const A_NAME: Atom = 3;
pub(crate) const A_MESSAGE: Atom = 4;
pub(crate) const A_STACK: Atom = 5;
pub(crate) const A_TO_STRING: Atom = 6;
pub(crate) const A_VALUE_OF: Atom = 7;

/// A string's text: either flat UTF-16, or a "rope" that joins two
/// strings without copying them (flattened the first time it is read).
pub(crate) enum Str {
    Flat(Rc<[u16]>),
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
    /// A number, string or boolean wrapped in an object (`new Number(1)`).
    Boxed(Value),
}

/// One object. Named properties live in `slots`, at the offsets their
/// shape gives. Very big objects switch to a dictionary instead.
pub(crate) struct Obj {
    pub proto: Value,
    pub shape: u32,
    pub slots: Vec<Value>,
    pub kind: Kind,
    pub dict: Option<Box<FxMap<Atom, u32>>>,
}

/// A hidden class: the list of property names an object has, in order.
/// Objects built the same way share a shape, so a shape id tells you
/// where each property is stored.
pub(crate) struct Shape {
    pub keys: Box<[Atom]>,
    next: Vec<(Atom, u32)>,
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
#[derive(Clone, Copy)]
pub(crate) struct Fast {
    pub shape: u32,
    /// For an array: how many elements.
    pub len: u32,
    pub slots: *const Value,
    /// For an array: its elements; null for anything else.
    pub elems: *const Value,
}

const FREED: Fast =
    Fast { shape: DICT_SHAPE, len: 0, slots: std::ptr::null(), elems: std::ptr::null() };

/// The heap.
pub(crate) struct Heap {
    pub objs: Vec<Option<Obj>>,
    /// One `Fast` per entry of `objs` (a freed object has `DICT_SHAPE`,
    /// which no inline cache holds).
    fast: Vec<Fast>,
    /// Where `fast` starts now (it moves when it grows); Ray code reads it.
    pub fast_ptr: usize,
    pub strs: Vec<Option<Str>>,
    free_objs: Vec<u32>,
    free_strs: Vec<u32>,
    pub shapes: Vec<Shape>,
    atom_map: FxMap<Rc<[u16]>, Atom>,
    pub atoms: Vec<(Rc<[u16]>, Option<u32>)>,
    /// Bytes in use, roughly.
    pub bytes: usize,
    /// Bytes used by atoms. Atoms are never freed, so this part of
    /// `bytes` stays after a collection.
    atom_bytes: usize,
    /// Collect once `bytes` passes this.
    pub next_gc: usize,
    pub collections: u64,
}

const OBJ_BYTES: usize = std::mem::size_of::<Obj>() + 16;

impl Heap {
    pub fn new() -> Heap {
        let mut h = Heap {
            objs: Vec::new(),
            fast: Vec::new(),
            fast_ptr: 0,
            strs: Vec::new(),
            free_objs: Vec::new(),
            free_strs: Vec::new(),
            shapes: vec![Shape { keys: Box::new([]), next: Vec::new() }],
            atom_map: FxMap::default(),
            atoms: Vec::new(),
            bytes: 0,
            atom_bytes: 0,
            next_gc: 1 << 20,
            collections: 0,
        };
        for w in WELL_KNOWN {
            h.atom(w);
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
        self.atom_map.insert(rc, a);
        a
    }

    /// The text of an atom.
    pub fn atom_text(&self, a: Atom) -> String {
        String::from_utf16_lossy(&self.atoms[a as usize].0)
    }

    /// The string value for an atom. It is made once and never freed.
    pub fn atom_value(&mut self, a: Atom) -> Value {
        if let Some(s) = self.atoms[a as usize].1 {
            return Value::str(s);
        }
        let units = self.atoms[a as usize].0.clone();
        let s = self.alloc_str(Str::Flat(units));
        self.atoms[a as usize].1 = Some(s);
        Value::str(s)
    }

    pub fn alloc_str(&mut self, s: Str) -> u32 {
        self.bytes += 32 + if let Str::Flat(u) = &s { u.len() * 2 } else { 0 };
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
        Value::str(self.alloc_str(Str::Flat(units.into())))
    }

    /// The number of UTF-16 units in a string.
    pub fn str_len(&self, s: u32) -> usize {
        match self.strs[s as usize].as_ref().expect("live string") {
            Str::Flat(u) => u.len(),
            Str::Rope { len, .. } => *len as usize,
        }
    }

    /// The flat text of a string, flattening a rope first if needed.
    pub fn flat(&mut self, s: u32) -> Rc<[u16]> {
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
        let rc: Rc<[u16]> = out.into();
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

    /// Updates object `i`'s entry in the fast table. Call it after any
    /// change to the object's shape, property values or array elements.
    #[inline]
    pub fn sync(&mut self, i: u32) {
        let f = match &self.objs[i as usize] {
            Some(o) => {
                let (elems, len) = match &o.kind {
                    Kind::Array(e) => (e.as_ptr(), e.len().min(u32::MAX as usize) as u32),
                    _ => (std::ptr::null(), 0),
                };
                Fast { shape: o.shape, len, slots: o.slots.as_ptr(), elems }
            }
            None => FREED,
        };
        match self.fast.get_mut(i as usize) {
            Some(slot) => *slot = f,
            None => {
                self.fast.push(f);
                self.fast_ptr = self.fast.as_ptr() as usize;
            }
        }
    }

    /// Makes a new object with the given prototype and kind.
    pub fn new_obj(&mut self, proto: Value, kind: Kind) -> Value {
        self.alloc(Obj { proto, shape: 0, slots: Vec::new(), kind, dict: None })
    }

    pub fn obj(&self, i: u32) -> &Obj {
        self.objs[i as usize].as_ref().expect("live object")
    }
    pub fn obj_mut(&mut self, i: u32) -> &mut Obj {
        self.objs[i as usize].as_mut().expect("live object")
    }

    /// Finds an own named property's slot offset.
    pub fn find(&self, o: &Obj, key: Atom) -> Option<usize> {
        match &o.dict {
            Some(d) => d.get(&key).map(|&i| i as usize),
            None => self.shapes[o.shape as usize].keys.iter().position(|&k| k == key),
        }
    }

    /// Adds a new own property (the caller checked that it is missing).
    pub fn add_prop(&mut self, i: u32, key: Atom, v: Value) {
        self.bytes += 8;
        let (shape, len) = {
            let o = self.obj(i);
            (o.shape, o.slots.len())
        };
        if shape != DICT_SHAPE && len >= MAX_SHAPE_KEYS {
            let keys = self.shapes[shape as usize].keys.clone();
            let o = self.obj_mut(i);
            o.dict = Some(Box::new(keys.iter().enumerate().map(|(n, &k)| (k, n as u32)).collect()));
            o.shape = DICT_SHAPE;
        }
        if shape == DICT_SHAPE || len >= MAX_SHAPE_KEYS {
            let o = self.obj_mut(i);
            o.dict.as_mut().expect("dictionary").insert(key, len as u32);
            o.slots.push(v);
            self.sync(i);
            return;
        }
        let next = self.transition(shape, key);
        let o = self.obj_mut(i);
        o.shape = next;
        o.slots.push(v);
        self.sync(i);
    }

    /// The shape you get by adding `key` to `shape`, made once and shared.
    fn transition(&mut self, shape: u32, key: Atom) -> u32 {
        if let Some(&(_, s)) = self.shapes[shape as usize].next.iter().find(|(k, _)| *k == key) {
            return s;
        }
        let mut keys = self.shapes[shape as usize].keys.to_vec();
        keys.push(key);
        let id = self.shapes.len() as u32;
        self.shapes.push(Shape { keys: keys.into(), next: Vec::new() });
        self.shapes[shape as usize].next.push((key, id));
        id
    }

    /// Turns an object into a dictionary from the start (used for the
    /// global object, which gets many properties).
    pub fn make_dict(&mut self, i: u32) {
        let o = self.obj_mut(i);
        o.dict = Some(Box::default());
        o.shape = DICT_SHAPE;
        self.sync(i);
    }

    /// The own property names of an object, in the order they were added.
    pub fn keys(&self, o: &Obj) -> Vec<Atom> {
        match &o.dict {
            Some(d) => {
                let mut v: Vec<(u32, Atom)> = d.iter().map(|(&k, &i)| (i, k)).collect();
                v.sort_unstable();
                v.into_iter().map(|(_, k)| k).collect()
            }
            None => self.shapes[o.shape as usize].keys.to_vec(),
        }
    }

    /// Marks everything reachable from `roots`, then frees the rest.
    /// Returns how many objects and strings were freed.
    pub fn collect(&mut self, roots: impl Iterator<Item = Value>) -> (usize, usize) {
        let mut obj_mark = vec![false; self.objs.len()];
        let mut str_mark = vec![false; self.strs.len()];
        for (_, s) in &self.atoms {
            if let Some(s) = s {
                str_mark[*s as usize] = true;
            }
        }
        let mut work: Vec<Value> = roots.collect();
        while let Some(v) = work.pop() {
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
                    Kind::Plain | Kind::Native(_) | Kind::Node(..) => {}
                }
            }
        }
        let mut freed = (0, 0);
        let mut bytes = self.atom_bytes;
        for (i, slot) in self.objs.iter_mut().enumerate() {
            match slot {
                Some(o) if obj_mark[i] => {
                    let elems = if let Kind::Array(e) = &o.kind { e.capacity() } else { 0 };
                    bytes += OBJ_BYTES + (o.slots.capacity() + elems) * 8;
                }
                Some(_) => {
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
                    bytes += 32 + if let Str::Flat(u) = s { u.len() * 2 } else { 0 }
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
        self.next_gc = (bytes * 2).max(1 << 20);
        self.collections += 1;
        freed
    }
}
