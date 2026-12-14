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

use crate::engine::{Engine, St};
use crate::heap::Kind;
use crate::trail::Event;
use crate::value::{Value, color, num_color};

/// Shapes remembered per slot. More than this and the slot is "megamorphic":
/// it has seen too many shapes for a fast path to help.
pub const MAX_SHAPES: usize = 4;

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

impl Engine {
    /// The color of one value.
    #[inline]
    pub(crate) fn color(&self, v: Value) -> u8 {
        if v.is_num() {
            num_color(v.as_num())
        } else {
            self.other_color(v)
        }
    }

    fn other_color(&self, v: Value) -> u8 {
        if v.is_str() {
            color::STRING
        } else if v.is_bool() {
            color::BOOLEAN
        } else if let Some(i) = v.as_obj() {
            match self.heap.obj(i).kind {
                Kind::Array(_) => color::ARRAY,
                Kind::Closure { .. } | Kind::Native(_) => color::FUNCTION,
                _ => color::OBJECT,
            }
        } else {
            color::NULLISH
        }
    }

    /// Records the color of a one-value instruction. The common case,
    /// nothing new, is one load and one compare.
    #[inline]
    pub(crate) fn note1(&mut self, st: &St, slot: usize, v: Value) {
        if self.feedback_on {
            let c = self.color(v);
            let seen = st.func.colors[slot].get();
            if seen[0] & c != c {
                self.new_colors(st, slot, [c, 0]);
            }
        }
    }

    /// Records the colors of a two-value instruction.
    #[inline]
    pub(crate) fn note2(&mut self, st: &St, slot: usize, a: Value, b: Value) {
        if self.feedback_on {
            let (ca, cb) = (self.color(a), self.color(b));
            let seen = st.func.colors[slot].get();
            if seen[0] & ca != ca || seen[1] & cb != cb {
                self.new_colors(st, slot, [ca, cb]);
            }
        }
    }

    /// [`Engine::note2`] for two numbers, the most common case.
    #[inline]
    pub(crate) fn note_nums(&mut self, st: &St, slot: usize, a: f64, b: f64) {
        let (ca, cb) = (num_color(a), num_color(b));
        let seen = st.func.colors[slot].get();
        if seen[0] & ca != ca || seen[1] & cb != cb {
            self.new_colors(st, slot, [ca, cb]);
        }
    }

    /// A slot gained colors: store them and tell the Light Trail.
    #[cold]
    fn new_colors(&mut self, st: &St, slot: usize, add: [u8; 2]) {
        let cell = &st.func.colors[slot];
        let old = cell.get();
        let new = [old[0] | add[0], old[1] | add[1]];
        cell.set(new);
        if self.trail.on() {
            let func = st.func.id;
            for side in 0..2 {
                if new[side] != old[side] {
                    let slot = (slot * 2 + side) as u32;
                    let colors = new[side];
                    self.trail.push(Event::Colors { func, slot, colors });
                }
            }
        }
    }

    /// Records the color, and for objects the shape, of a property access.
    #[inline]
    pub(crate) fn note_shape(&mut self, st: &St, slot: usize, o: Value) {
        if !self.feedback_on {
            return;
        }
        self.note1(st, slot, o);
        if let Some(i) = o.as_obj() {
            let shape = self.heap.obj(i).shape;
            if st.func.last_shape[slot].replace(shape) == shape {
                return;
            }
            let seen = self.shapes.entry((st.func.id, slot as u16)).or_default();
            if !seen.contains(&shape) && seen.len() < MAX_SHAPES {
                seen.push(shape);
            }
        }
    }

    /// What feedback slot `slot` of function `func` has seen.
    pub fn slot_feedback(&self, func: u32, slot: usize) -> SlotFeedback {
        let [first, second] = self.funcs[func as usize].colors[slot].get();
        let shapes = self
            .shapes
            .get(&(func, slot as u16))
            .cloned()
            .unwrap_or_default();
        SlotFeedback {
            first,
            second,
            shapes,
        }
    }
}
