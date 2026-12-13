// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's style stage. It reads CSS and works out the style of every
//! element in a Tiny DOM page.
//!
//! The parts, in the order the work flows:
//!
//! - `tokens`: splits CSS text into tokens. This is the only place the
//!   `cssparser` crate is used.
//! - `props`: the property table, written by `build.rs` from
//!   `properties.txt`. Adding a property is one row there.
//! - `values`, `color` and `grid`: reading values, and working out
//!   computed ones.
//! - `sheet` and `shorthand`: rules, declarations and `@media`.
//! - `selector` and `bloom`: matching selectors right to left, with a
//!   Bloom filter of ancestors to skip most rules at once.
//! - `cascade`: picking the winning declaration for each property.
//! - `style`: computed styles, inheritance and initial values.
//! - `styler`: styling a page level by level on prism-core beams, with
//!   style sharing and restyling only what changed.

mod bloom;
mod cascade;
mod color;
mod grid;
mod hasher;
mod props;
mod selector;
mod sheet;
mod shorthand;
mod style;
mod styler;
mod tokens;
mod values;

pub use color::Color;
pub use grid::{Breadth, Grid, Line, Repeat, Size, Track};
pub use props::{COUNT, Prop, kw};
pub use sheet::{Declarations, Sheet};
pub use style::ComputedStyle;
pub use styler::{Report, Styler};
pub use values::{Family, SAFE, UNSAFE, Unit, Value, Wide};
