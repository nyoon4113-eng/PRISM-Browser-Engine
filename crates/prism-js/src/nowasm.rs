// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! In place of `wasm.rs` in an engine without WebAssembly: scripts find
//! none.

use crate::engine::{Engine, Throw};
use crate::value::Value;

#[derive(Default)]
pub(crate) struct Wasm;

impl Wasm {
    pub fn values(&self) -> impl Iterator<Item = Value> + '_ {
        std::iter::empty()
    }
}

pub(crate) fn wasm(_: &mut Engine, _: Value, _: &[Value]) -> Result<Value, Throw> {
    Ok(Value::NULL)
}

pub(crate) use wasm as called;
