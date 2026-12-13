// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's paint stage. It does not draw pixels; it says what to draw:
//!
//! 1. [`DisplayList::build`] walks the laid-out page in CSS painting order
//!    (stacking contexts by z-index, then blocks, floats, lines and
//!    positioned boxes) and lists rectangles, borders and glyph runs, in
//!    page coordinates. Clips (`overflow`), see-through groups (`opacity`)
//!    and `position: fixed` become groups the items sit in.
//! 2. [`Tiles`] cuts the page into 256-pixel squares and fingerprints the
//!    items in each. The GPU stage draws a tile once and keeps it; after a
//!    change only tiles whose fingerprint changed are drawn again, and
//!    scrolling draws only tiles never drawn before.
//!
//! Colors in other color spaces (`lab()`, `oklch()`, `display-p3`) become
//! sRGB here, in [`color`].

pub mod color;
mod list;
mod tiles;

pub use color::Rgba;
pub use list::{DisplayList, Group, Item, ItemKind, PlacedGlyph, intersect};
pub use tiles::{TILE, Tiles};
