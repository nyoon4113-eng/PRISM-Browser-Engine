// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Rainbow typing: which type "colors" each instruction has seen.
//!
//! Every instruction that can see different types (math, comparisons,
//! property access, calls) owns a feedback slot. A slot is two bytes:
//! the color set of its first value and of its second value. Property
//! access also remembers up to [`MAX_SHAPES`] object shapes per slot.
//! Ray blocks will later compile one version per color pattern.
//!
//! The same slots hold inline caches. Objects of one shape keep a
//! property at the same place, and properties are never deleted, so a
//! property instruction remembers the last shape it found its property on
//! and where. The next object with that shape needs one compare, not a
//! search. Caches only make lookups faster; they never change a result.

use crate::compiler::Func;
use crate::engine::Engine;
use crate::heap::{ACCESSOR, Atom, DICT_SHAPE, Kind, WRITE};
use crate::heap::{NOWHERE, ONE_MARK, STRING_MARK};
use crate::trail::Event;
use crate::value::{Value, color, num_color};
use std::cell::Cell;

/// Shapes remembered per slot. More than this and the slot is "megamorphic":
/// it has seen too many shapes for a fast path to help.
pub const MAX_SHAPES: usize = 4;

/// An empty inline cache. No real shape has this id.
pub const NO_SHAPE: u32 = DICT_SHAPE - 1;

/// One feedback slot, as Glow keeps it. Glow fills it while it runs.
#[derive(Debug)]
pub struct Slot {
    /// The color sets seen (first value, second value).
    pub colors: Cell<[u8; 2]>,
    /// The shape a property access saw last, so the usual case (the same
    /// shape again) skips the shape list.
    pub last_shape: Cell<u32>,
    /// The inline cache: a shape, and where objects of that shape keep the
    /// instruction's property.
    pub ic: Cell<(u32, u32)>,
    /// The same for a property that such an object has from another.
    pub far: Cell<Far>,
    /// For one that sets a property: what became of the last object that
    /// had it not.
    pub added: Cell<Added>,
}

/// Where objects of one shape, kind and prototype find a property that they
/// have not themselves: in slot `off` of the object `holder`. It holds
/// while nothing changed above any object (see `Heap::turns`). With the
/// mark `ONE_MARK` it is for the object `up` alone, and with `STRING_MARK`
/// for strings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Far {
    pub shape: u32,
    pub up: u32,
    pub mark: u32,
    pub holder: u32,
    pub off: u32,
    pub turns: u32,
    /// What is there gives the property, when it is called.
    pub getter: bool,
    /// How often it was filled in: an instruction that sees many kinds of
    /// object does without.
    pub times: u32,
}

/// In place of an object that holds a property: none of them does.
pub(crate) const NOBODY: u32 = u32::MAX - 1;

const NO_FAR: Far =
    Far { shape: NO_SHAPE, up: 0, mark: 0, holder: 0, off: 0, turns: 0, getter: false, times: 0 };

/// What adding a property made of objects of one shape, kind and prototype:
/// objects of another shape. Nothing above them has a say in it while
/// `Heap::turns` stays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Added {
    shape: u32,
    up: u32,
    mark: u32,
    next: u32,
    turns: u32,
}

const NO_ADDED: Added = Added { shape: NO_SHAPE, up: 0, mark: 0, next: 0, turns: 0 };
const MOST_TIMES: u32 = 64;

/// A property found before: objects of this shape, kind and prototype have
/// `key` in slot `off` of `holder`, or of their own if that is `NOWHERE`
/// (then kind and prototype do not count, and it holds forever).
#[derive(Clone, Copy)]
pub(crate) struct Stub {
    shape: u32,
    key: Atom,
    off: u32,
    holder: u32,
    up: u32,
    mark: u32,
    turns: u32,
    getter: bool,
}

const STUBS: usize = 2048;

pub(crate) fn no_stubs() -> Box<[Stub]> {
    let (shape, key, holder) = (NO_SHAPE, 0, NOWHERE);
    vec![Stub { shape, key, off: 0, holder, up: 0, mark: 0, turns: 0, getter: false }; STUBS].into()
}

fn stub_place(shape: u32, up: u32, key: Atom) -> usize {
    let h = (shape ^ up.rotate_left(7)).wrapping_mul(0x9e37_79b1) ^ key.wrapping_mul(0x85eb_ca77);
    (h >> 16) as usize % STUBS
}

impl Default for Slot {
    fn default() -> Slot {
        Slot {
            colors: Cell::new([0; 2]),
            last_shape: Cell::new(u32::MAX),
            ic: Cell::new((NO_SHAPE, 0)),
            far: Cell::new(NO_FAR),
            added: Cell::new(NO_ADDED),
        }
    }
}

/// What one feedback slot has seen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotFeedback {
    /// Colors of the first value (bits from [`color`]).
    pub first: u8,
    /// Colors of the second value, for instructions with two.
    pub second: u8,
    /// Object shape ids seen by property access.
    pub shapes: Vec<u32>,
}

/// The slot of instructions that got none of their own. Different ones share
/// it, so no inline cache is kept in it.
pub(crate) const NO_SLOT: usize = u16::MAX as usize;

impl Engine {
    /// The color of one value.
    #[inline]
    pub(crate) fn color(&self, v: Value) -> u8 {
        if v.is_num() { num_color(v.as_num()) } else { self.other_color(v) }
    }

    fn other_color(&self, v: Value) -> u8 {
        if v.is_str() {
            color::STRING
        } else if v.is_bool() {
            color::BOOLEAN
        } else if let Some(i) = v.as_obj() {
            kind_color(&self.heap.obj(i).kind)
        } else {
            color::NULLISH
        }
    }

    /// Records the color of a one-value instruction. The common case,
    /// nothing new, is one load and one compare.
    #[inline(always)]
    pub(crate) fn note1(&mut self, f: &Func, slot: usize, v: Value) {
        if self.feedback_on {
            let c = self.color(v);
            let seen = f.slots[slot].colors.get();
            if seen[0] & c != c {
                self.new_colors(f, slot, [c, 0]);
            }
        }
    }

    /// Records the colors of a two-value instruction.
    #[inline(always)]
    pub(crate) fn note2(&mut self, f: &Func, slot: usize, a: Value, b: Value) {
        if self.feedback_on {
            let (ca, cb) = (self.color(a), self.color(b));
            let seen = f.slots[slot].colors.get();
            if seen[0] & ca != ca || seen[1] & cb != cb {
                self.new_colors(f, slot, [ca, cb]);
            }
        }
    }

    /// [`Engine::note2`] for two numbers, the most common case.
    #[inline]
    pub(crate) fn note_nums(&mut self, f: &Func, slot: usize, a: f64, b: f64) {
        let c = [num_color(a), num_color(b)];
        // Both sides in one compare.
        let (seen, new) = (u16::from_ne_bytes(f.slots[slot].colors.get()), u16::from_ne_bytes(c));
        if seen & new != new {
            self.new_colors(f, slot, c);
        }
    }

    /// A slot gained colors: store them and tell the Light Trail.
    #[cold]
    fn new_colors(&mut self, f: &Func, slot: usize, add: [u8; 2]) {
        let cell = &f.slots[slot].colors;
        let old = cell.get();
        let new = [old[0] | add[0], old[1] | add[1]];
        cell.set(new);
        if self.trail.on() {
            let func = self.script_id(f);
            for side in 0..2 {
                if new[side] != old[side] {
                    let slot = (slot * 2 + side) as u32;
                    let colors = new[side];
                    self.trail.push(Event::Colors { func, slot, colors });
                }
            }
        }
    }

    /// A property access on `o` at slot `slot`. Records its color, and for
    /// objects its shape, then checks the inline cache: on a hit, returns
    /// the object and where it keeps the property. The usual case reads
    /// the object once.
    #[inline(always)]
    pub(crate) fn prop_site(&mut self, f: &Func, slot: usize, o: Value) -> Option<(u32, usize)> {
        let Some(i) = o.as_obj() else {
            self.note1(f, slot, o);
            return None;
        };
        let obj = self.heap.obj(i);
        let shape = obj.shape;
        if self.feedback_on {
            let c = kind_color(&obj.kind);
            if f.slots[slot].colors.get()[0] & c != c || f.slots[slot].last_shape.get() != shape {
                self.new_shape(f, slot, c, shape);
            }
        }
        let (cached, off) = f.slots[slot].ic.get();
        (shape == cached).then_some((i, off as usize))
    }

    /// A property access saw a new color or a shape other than the last one.
    #[cold]
    fn new_shape(&mut self, f: &Func, slot: usize, c: u8, shape: u32) {
        if f.slots[slot].colors.get()[0] & c != c {
            self.new_colors(f, slot, [c, 0]);
        }
        if f.slots[slot].last_shape.replace(shape) != shape {
            let seen = self.shapes.entry((f.id, slot as u16)).or_default();
            if !seen.contains(&shape) && seen.len() < MAX_SHAPES {
                seen.push(shape);
            }
        }
    }

    /// What feedback slot `slot` of function `func` has seen.
    pub fn slot_feedback(&self, func: u32, slot: usize) -> SlotFeedback {
        let func = func + self.library_end;
        let [first, second] = self.funcs[func as usize].slots[slot].colors.get();
        let shapes = self.shapes.get(&(func, slot as u16)).cloned().unwrap_or_default();
        SlotFeedback { first, second, shapes }
    }

    /// The value of object `i`'s property `key`, if a lookup like it was done
    /// before, and whether it is a function that gives it.
    #[inline]
    pub(crate) fn stub(&self, i: u32, key: Atom) -> Option<(Value, bool)> {
        let at = self.heap.fast(i);
        let s = &self.stubs[stub_place(at.shape, at.up, key)];
        if s.shape != at.shape || s.key != key {
            return None;
        }
        if s.holder == NOWHERE {
            return Some((self.heap.obj(i).slots[s.off as usize], false));
        }
        if (s.up, s.mark, s.turns) != (at.up, at.mark, self.heap.turns) {
            return None;
        }
        Some(match s.holder {
            NOBODY => (Value::UNDEFINED, false),
            h => (self.heap.obj(h).slots[s.off as usize], s.getter),
        })
    }

    /// The same for an own property that can be written: where it is.
    #[inline]
    pub(crate) fn stub_own(&self, i: u32, key: Atom) -> Option<usize> {
        let at = self.heap.fast(i);
        let s = &self.stubs[stub_place(at.shape, at.up, key)];
        (s.shape == at.shape && s.key == key && s.holder == NOWHERE).then_some(s.off as usize)
    }

    /// Notes where object `i` has the property `key`, if others like it have
    /// it there too, or that none has it.
    pub(crate) fn note_stub(&mut self, i: u32, key: Atom) {
        let first = *self.heap.fast(i);
        if first.shape == DICT_SHAPE || self.heap.index_of(key).is_some() {
            return;
        }
        let (mut at, mut holder, mut getter) = (i, NOWHERE, false);
        let mut way = Vec::new();
        let off = loop {
            let o = self.heap.obj(at);
            if let Some((off, flags)) = self.heap.find_with(o, key) {
                getter = flags & ACCESSOR != 0;
                if at == i && flags & (ACCESSOR | WRITE) != WRITE {
                    return;
                }
                if at != i {
                    holder = at;
                }
                break off as u32;
            }
            let fast = *self.heap.fast(at);
            // Some functions have a `prototype`, made when it is asked for,
            // and others that look the same have none.
            if key == crate::heap::A_PROTOTYPE {
                return;
            }
            if fast.mark == 0 || way.len() > 16 || !matches!(self.own_prop(at, key), Ok(None)) {
                return;
            }
            if fast.up == NOWHERE {
                if Value::obj(i) == self.global {
                    return;
                }
                holder = NOBODY;
                break 0;
            }
            at = fast.up;
            way.push(at);
        };
        let (up, mark) = (first.up, first.mark);
        way.iter().for_each(|&w| self.heap.obj_mut(w).above = true);
        let turns = self.heap.turns;
        let place = stub_place(first.shape, first.up, key);
        self.stubs[place] = Stub { shape: first.shape, key, off, holder, up, mark, turns, getter };
    }

    /// The property that `o` has from another object, if the instruction's
    /// cache knows it, and whether it is a function that gives it.
    #[inline(always)]
    pub(crate) fn far(&self, f: &Func, slot: usize, o: Value) -> Option<(Value, bool)> {
        let far = f.slots[slot].far.get();
        let same = match o.as_obj() {
            Some(i) => {
                let at = self.heap.fast(i);
                match far.mark {
                    ONE_MARK => far.up == i,
                    _ => far.shape == at.shape && (far.up, far.mark) == (at.up, at.mark),
                }
            }
            None => far.mark == STRING_MARK && o.is_str(),
        };
        if !same || far.turns != self.heap.turns {
            return None;
        }
        if far.holder == NOBODY {
            return Some((Value::UNDEFINED, false));
        }
        Some((self.heap.obj(far.holder).slots[far.off as usize], far.getter))
    }

    /// `o.name = v` for an object that has no such property, as the last
    /// one here. False if it is not like that one.
    #[inline]
    pub(crate) fn add_known(&mut self, f: &Func, slot: usize, o: Value, v: Value) -> bool {
        let Some(i) = o.as_obj() else { return false };
        let (added, at) = (f.slots[slot].added.get(), self.heap.fast(i));
        if added.shape != at.shape
            || (added.up, added.mark, added.turns) != (at.up, at.mark, self.heap.turns)
            || self.heap.obj(i).closed
        {
            return false;
        }
        self.heap.add_as(i, added.next, v);
        true
    }

    /// The object `o` got the property `key` by this instruction, if it is not
    /// of the shape `shape` any more, which it was before.
    pub(crate) fn note_added(&mut self, f: &Func, slot: usize, o: Value, shape: u32, key: Atom) {
        let Some(i) = o.as_obj().filter(|_| slot != NO_SLOT && shape != DICT_SHAPE) else {
            return;
        };
        let at = *self.heap.fast(i);
        let unlike = key == crate::heap::A_PROTOTYPE;
        if at.shape == shape || at.shape == DICT_SHAPE || at.mark == 0 || unlike {
            return;
        }
        // Not if a function that sets it did something else.
        let one = |s: u32| &self.heap.shapes[s as usize].keys;
        if !matches!(one(at.shape).split_last(), Some((&k, rest)) if k == key && *rest == **one(shape))
        {
            return;
        }
        // From now on, a change above it counts.
        let (mut up, mut way) = (at.up, Vec::new());
        while up != NOWHERE {
            if self.heap.fast(up).mark == 0 || way.len() > 16 {
                return;
            }
            way.push(up);
            up = self.heap.fast(up).up;
        }
        way.iter().for_each(|&w| self.heap.obj_mut(w).above = true);
        let (up, mark, next, turns) = (at.up, at.mark, at.shape, self.heap.turns);
        f.slots[slot].added.set(Added { shape, up, mark, next, turns });
    }

    /// Fills that cache, after a full lookup, if `o` has the property from
    /// an object above it and none on the way could have another.
    #[cold]
    fn far_fill(&mut self, f: &Func, slot: usize, o: Value, key: Atom) {
        let was = f.slots[slot].far.get();
        let unlike = key == crate::heap::A_PROTOTYPE || self.heap.index_of(key).is_some();
        if was.times >= MOST_TIMES || unlike {
            return;
        }
        f.slots[slot].far.set(Far { times: was.times + 1, ..was });
        // Whom it is for, and where to look first.
        let (shape, up, mark, first) = match o.as_obj() {
            Some(i) => {
                let at = *self.heap.fast(i);
                match at.shape {
                    // A dictionary is like no other object.
                    DICT_SHAPE => (at.shape, i, ONE_MARK, i),
                    _ => (at.shape, at.up, at.mark, i),
                }
            }
            None if o.is_str() && key != crate::heap::A_LENGTH => {
                (NO_SHAPE - 1, 0, STRING_MARK, self.intr.string.as_obj().expect("object"))
            }
            None => return,
        };
        let (mut at, mut way) = (first, Vec::new());
        let o_is_global = o == self.global;
        loop {
            let fast = *self.heap.fast(at);
            if fast.mark == 0 && mark != STRING_MARK || way.len() > 16 {
                return;
            }
            if at != first || mark == ONE_MARK || mark == STRING_MARK {
                way.push(at);
            }
            let o = self.heap.obj(at);
            if let Some((off, flags)) = self.heap.find_with(o, key) {
                if way.is_empty() {
                    return;
                }
                way.iter().for_each(|&w| self.heap.obj_mut(w).above = true);
                let far = Far {
                    shape,
                    up,
                    mark,
                    holder: at,
                    off: off as u32,
                    turns: self.heap.turns,
                    getter: flags & ACCESSOR != 0,
                    times: was.times + 1,
                };
                return f.slots[slot].far.set(far);
            }
            // One that its kind gives it, and others not.
            if !matches!(self.own_prop(at, key), Ok(None)) {
                return;
            }
            if fast.up == NOWHERE {
                // Nobody has it. (The page's elements are the window's too.)
                if o_is_global || way.is_empty() {
                    return;
                }
                way.iter().for_each(|&w| self.heap.obj_mut(w).above = true);
                let (turns, times) = (self.heap.turns, was.times + 1);
                let (holder, off, getter) = (NOBODY, 0, false);
                let far = Far { shape, up, mark, holder, off, turns, getter, times };
                return f.slots[slot].far.set(far);
            }
            at = fast.up;
        }
    }

    /// Fills the inline cache after a full lookup found an own property.
    /// One with a getter, or that cannot be written, never gets in.
    pub(crate) fn ic_fill(&mut self, f: &Func, slot: usize, o: Value, key: Atom) {
        if slot == NO_SLOT {
            return;
        }
        if let Some(i) = o.as_obj() {
            let obj = self.heap.obj(i);
            if let (Some((off, flags)), false) =
                (self.heap.find_with(obj, key), obj.shape == DICT_SHAPE)
                && flags & (ACCESSOR | WRITE) == WRITE
            {
                f.slots[slot].ic.set((obj.shape, off as u32));
                let far = f.slots[slot].far.get();
                if far.times < MOST_TIMES {
                    return f.slots[slot].far.set(Far { times: far.times + 1, ..far });
                }
                return self.note_stub(i, key);
            }
        }
        self.far_fill(f, slot, o, key);
        // It sees many kinds of object: what is found goes where all look.
        if f.slots[slot].far.get().times > 8
            && let Some(i) = o.as_obj()
        {
            self.note_stub(i, key);
        }
    }

    /// Where the global object keeps name `k` of the current function, or
    /// `None` when it has no such own property (yet).
    #[inline(always)]
    pub(crate) fn global_slot(&self, f: &Func, k: usize) -> Option<usize> {
        let cached = f.globals[k].get();
        if cached != u32::MAX {
            return Some(cached as usize);
        }
        if self.shared.contains_key(&f.atoms[k]) {
            return None;
        }
        let g = self.heap.obj(self.global.as_obj().expect("global"));
        let (off, flags) = self.heap.find_with(g, f.atoms[k])?;
        if flags & (ACCESSOR | WRITE) != WRITE {
            return None;
        }
        f.globals[k].set(off as u32);
        Some(off)
    }
}

/// The color of an object, by its kind.
fn kind_color(kind: &Kind) -> u8 {
    match kind {
        Kind::Array(_) => color::ARRAY,
        Kind::Closure { .. } | Kind::Native(_) | Kind::Held(..) | Kind::Bound(_) => color::FUNCTION,
        _ => color::OBJECT,
    }
}
