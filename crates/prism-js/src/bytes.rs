// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ArrayBuffer`, the typed arrays on one, and `DataView`.

use crate::builtins::arg;
use crate::convert::to_i32;
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::value::Value;

type Got = Result<Value, Throw>;

/// What a typed array's elements are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    I8,
    U8,
    U8Clamped,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
    I64,
    U64,
    /// A `DataView`, which has none of its own.
    Data,
}

const ITEMS: [Item; 12] = {
    use Item::*;
    [I8, U8, U8Clamped, I16, U16, I32, U32, F32, F64, I64, U64, Data]
};

impl Item {
    pub fn at(n: u8) -> Option<Item> {
        ITEMS.get(n as usize).copied()
    }

    pub fn size(self) -> usize {
        match self {
            Item::I8 | Item::U8 | Item::U8Clamped | Item::Data => 1,
            Item::I16 | Item::U16 => 2,
            Item::I32 | Item::U32 | Item::F32 => 4,
            Item::F64 | Item::I64 | Item::U64 => 8,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct View {
    pub buffer: Value,
    pub item: Item,
    pub offset: usize,
    /// How many elements.
    pub len: usize,
}

impl Engine {
    pub(crate) fn bytes(&self, buffer: Value) -> &[u8] {
        match buffer.as_obj().map(|i| &self.heap.obj(i).kind) {
            Some(Kind::Bytes(b)) => b,
            _ => &[],
        }
    }

    pub(crate) fn bytes_mut(&mut self, buffer: Value) -> &mut [u8] {
        match &mut self.heap.obj_mut(buffer.as_obj().expect("a buffer")).kind {
            Kind::Bytes(b) => b,
            _ => unreachable!("not a buffer"),
        }
    }

    pub(crate) fn new_bytes(&mut self, b: Vec<u8>) -> Value {
        self.heap.bytes += b.len();
        self.heap.new_obj(self.intr.buffer, Kind::Bytes(Bytes::Own(b)))
    }

    pub(crate) fn view_len(&self, v: &View) -> usize {
        let room = self.bytes(v.buffer).len().saturating_sub(v.offset) / v.item.size();
        v.len.min(room)
    }

    pub(crate) fn view_get(&mut self, v: &View, n: usize) -> Option<Value> {
        if n >= self.view_len(v) || v.item == Item::Data {
            return None;
        }
        Some(self.load(v.buffer, v.offset + n * v.item.size(), v.item, true))
    }

    fn load(&mut self, buffer: Value, at: usize, item: Item, little: bool) -> Value {
        let mut b = [0u8; 8];
        let n = item.size();
        b[..n].copy_from_slice(&self.bytes(buffer)[at..at + n]);
        if !little {
            b[..n].reverse();
        }
        let four = [b[0], b[1], b[2], b[3]];
        Value::num(match item {
            Item::I8 => f64::from(b[0] as i8),
            Item::U8 | Item::U8Clamped | Item::Data => f64::from(b[0]),
            Item::I16 => f64::from(i16::from_le_bytes([b[0], b[1]])),
            Item::U16 => f64::from(u16::from_le_bytes([b[0], b[1]])),
            Item::I32 => f64::from(i32::from_le_bytes(four)),
            Item::U32 => f64::from(u32::from_le_bytes(four)),
            Item::F32 => f64::from(f32::from_le_bytes(four)),
            Item::F64 => f64::from_le_bytes(b),
            Item::I64 => return self.new_big(i64::from_le_bytes(b).into()),
            Item::U64 => return self.new_big(u64::from_le_bytes(b).into()),
        })
    }

    pub(crate) fn view_set(&mut self, v: &View, n: usize, val: Value) -> Result<(), Throw> {
        let bytes = self.pack(v.item, val)?;
        // Working out the value may have run a script: look again.
        if n < self.view_len(v) {
            let (size, at) = (v.item.size(), v.offset + n * v.item.size());
            self.bytes_mut(v.buffer)[at..at + size].copy_from_slice(&bytes[..size]);
        }
        Ok(())
    }

    fn pack(&mut self, item: Item, v: Value) -> Result<[u8; 8], Throw> {
        let mut b = [0u8; 8];
        if matches!(item, Item::I64 | Item::U64) {
            return Ok(self.big_low_bits(v)?.to_le_bytes());
        }
        let n = self.to_number(v)?;
        let four = match item {
            Item::F64 => return Ok(n.to_le_bytes()),
            Item::F32 => (n as f32).to_le_bytes(),
            Item::U8Clamped => [n.clamp(0.0, 255.0).round_ties_even() as u8, 0, 0, 0],
            _ => to_i32(n).to_le_bytes(),
        };
        b[..4].copy_from_slice(&four);
        Ok(b)
    }

    /// `v[k]` of a typed array at a whole number it has, unless that needs
    /// a big number.
    pub(crate) fn view_at(&self, v: Value, k: Value) -> Option<Value> {
        let (view, at) = self.view_place(v, k)?;
        let b = self.bytes(view.buffer).get(at..at + view.item.size())?;
        Some(Value::num(match (view.item, b) {
            (Item::I8, &[b]) => f64::from(b as i8),
            (Item::U8 | Item::U8Clamped, &[b]) => f64::from(b),
            (Item::I16, &[a, b]) => f64::from(i16::from_le_bytes([a, b])),
            (Item::U16, &[a, b]) => f64::from(u16::from_le_bytes([a, b])),
            (Item::I32, &[a, b, c, d]) => f64::from(i32::from_le_bytes([a, b, c, d])),
            (Item::U32, &[a, b, c, d]) => f64::from(u32::from_le_bytes([a, b, c, d])),
            (Item::F32, &[a, b, c, d]) => f64::from(f32::from_le_bytes([a, b, c, d])),
            (Item::F64, b) => f64::from_le_bytes(b.try_into().ok()?),
            _ => return None,
        }))
    }

    /// `v[k] = n` of a typed array, for a number at a place it has. False if
    /// it is not as simple as that.
    pub(crate) fn view_put(&mut self, v: Value, k: Value, n: Value) -> bool {
        let Some((view, at)) = self.view_place(v, k) else { return false };
        if !n.is_num() || matches!(view.item, Item::Data | Item::I64 | Item::U64) {
            return false;
        }
        let Ok(bytes) = self.pack(view.item, n) else { return false };
        let size = view.item.size();
        self.bytes_mut(view.buffer)[at..at + size].copy_from_slice(&bytes[..size]);
        true
    }

    /// The typed array `v`, and where in its buffer element `k` is, if it
    /// has one.
    #[inline(always)]
    fn view_place(&self, v: Value, k: Value) -> Option<(View, usize)> {
        let Kind::View(view) = &self.heap.obj(v.as_obj()?).kind else { return None };
        let n = k.is_num().then(|| k.as_num())?;
        let i = n as usize;
        (i as f64 == n && i < self.view_len(view))
            .then(|| (*view, view.offset + i * view.item.size()))
    }

    pub(crate) fn view_of(&mut self, v: Value) -> Result<View, Throw> {
        match v.as_obj().map(|i| &self.heap.obj(i).kind) {
            Some(Kind::View(v)) => Ok(*v),
            _ => Err(self.error(ErrKind::Type, "this is not a typed array")),
        }
    }
}

/// `new ArrayBuffer(n)`
pub(crate) fn new_buffer(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let n = vm.to_number(arg(a, 0))?;
    let n = if n.is_nan() { 0.0 } else { n };
    if !(0.0..=(1u64 << 30) as f64).contains(&n) {
        return Err(vm.error(ErrKind::Range, "Array buffer allocation failed"));
    }
    Ok(vm.new_bytes(vec![0; n as usize]))
}

/// For the library: `(buffer, kind, offset, length)`.
pub(crate) fn new_view(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let [kind, offset] = [vm.to_number(arg(a, 1))?, vm.to_number(arg(a, 2))?];
    let item = ITEMS[kind as usize];
    let room = vm.bytes(arg(a, 0)).len();
    let (size, offset) = (item.size(), offset.max(0.0) as usize);
    let len = match arg(a, 3) {
        Value::UNDEFINED => room.saturating_sub(offset) / size,
        v => vm.to_number(v)?.max(0.0) as usize,
    };
    if offset % size != 0 || offset > room || len.saturating_mul(size) > room - offset {
        return Err(vm.error(ErrKind::Range, "Invalid typed array length"));
    }
    let v = View { buffer: arg(a, 0), item, offset, len };
    Ok(vm.heap.new_obj(vm.intr.object, Kind::View(v)))
}

/// For the library: `[buffer, offset, length, kind]` of a view, or nothing.
pub(crate) fn about(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let Some(Kind::View(v)) = arg(a, 0).as_obj().map(|i| &vm.heap.obj(i).kind) else {
        return Ok(Value::UNDEFINED);
    };
    let v = *v;
    let len = vm.view_len(&v);
    let nums = [v.offset, len, v.item as usize].map(|n| Value::num(n as f64));
    Ok(vm.new_array(vec![v.buffer, nums[0], nums[1], nums[2]]))
}

/// For the library: copies `(from, start, end)` to `(to, at)`. Two views
/// of one kind copy their bytes at once.
pub(crate) fn copy(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let to = vm.view_of(arg(a, 0))?;
    let mut n = [0; 3];
    for (i, n) in n.iter_mut().enumerate() {
        *n = vm.to_number(arg(a, i + 1))?.max(0.0) as usize;
    }
    let [at, start, end] = n;
    let from = vm.view_of(arg(a, 4))?;
    let end = end.min(vm.view_len(&from)).max(start);
    let count = (end - start).min(vm.view_len(&to).saturating_sub(at));
    vm.spend(count)?;
    if count == 0 {
        return Ok(Value::UNDEFINED);
    }
    if from.item == to.item {
        let size = from.item.size();
        let s = from.offset + start * size;
        let bytes = vm.bytes(from.buffer)[s..s + count * size].to_vec();
        let d = to.offset + at * size;
        vm.bytes_mut(to.buffer)[d..d + bytes.len()].copy_from_slice(&bytes);
        return Ok(Value::UNDEFINED);
    }
    for k in 0..count {
        let v = vm.view_get(&from, start + k).unwrap_or(Value::UNDEFINED);
        vm.view_set(&to, at + k, v)?;
    }
    Ok(Value::UNDEFINED)
}

/// For the library: takes the bytes out of a buffer that goes elsewhere.
pub(crate) fn detach(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    if let Some(i) = arg(a, 0).as_obj()
        && let Kind::Bytes(b) = &mut vm.heap.obj_mut(i).kind
    {
        *b = Bytes::default();
    }
    Ok(Value::UNDEFINED)
}

/// For the library: `DataView`'s `(view, kind, at, little)`, and a value to
/// write one.
pub(crate) fn data(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let v = vm.view_of(arg(a, 0))?;
    let item = ITEMS[vm.to_number(arg(a, 1))? as usize];
    let at = vm.to_number(arg(a, 2))?;
    let little = vm.truthy(arg(a, 3));
    let at = if at.is_nan() { 0.0 } else { at };
    let at = at.trunc();
    if at < 0.0 || (at as usize).saturating_add(item.size()) > vm.view_len(&v) {
        return Err(vm.error(ErrKind::Range, "Offset is outside the bounds of the DataView"));
    }
    let at = v.offset + at as usize;
    let Some(&val) = a.get(4) else {
        return Ok(vm.load(v.buffer, at, item, little));
    };
    let mut bytes = vm.pack(item, val)?;
    let n = item.size();
    if !little {
        bytes[..n].reverse();
    }
    vm.bytes_mut(v.buffer)[at..at + n].copy_from_slice(&bytes[..n]);
    Ok(Value::UNDEFINED)
}
