// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's paint stage. It does not draw pixels; it says what to draw:
//!
//! 1. [`DisplayList::build`] walks the laid-out page in CSS painting order
//!    (stacking contexts by z-index, then blocks, floats, lines and
//!    positioned boxes) and lists rectangles, borders and glyph runs, in
//!    page coordinates. Clips (`overflow`), see-through groups (`opacity`)
//!    and `position: fixed` become groups the items sit in, and so do
//!    `transform` and animations: [`Motion`] says what an animated box's
//!    opacity and transform are at any moment, which the compositor asks
//!    each frame. Items that must be drawn over the tiles every frame
//!    are listed in [`DisplayList::lifted`].
//! 2. [`Tiles`] cuts the page into 256-pixel squares and fingerprints the
//!    items in each. The GPU stage draws a tile once and keeps it; after a
//!    change only tiles whose fingerprint changed are drawn again, and
//!    scrolling draws only tiles never drawn before.
//!
//! Box shadows and gradients are fitted to their boxes in `decor`,
//! pictures drawn with `<svg>` in the page become outlines in `svg`, and
//! `url(...)` backgrounds and masks are decoded and placed in `pictures`.
//!
//! Colors in other color spaces (`lab()`, `oklch()`, `display-p3`) become
//! sRGB here, in [`color`].

pub mod color;
mod decor;
mod list;
mod motion;
mod pictures;
mod svg;
mod tiles;

pub use color::{Rgba, rgba};
pub use decor::{Blend, BlendKind};
pub use list::{
    Border, DisplayList, Group, Item, ItemKind, Placed, PlacedGlyph, Rounded, Shadow, canvas_name,
    client_rect, intersect, node_at,
};
pub use motion::{IDENTITY, Matrix, Motion, apply, bounds, multiply, transform_matrix};
pub use pictures::{Pictures, Ready, image_source};
pub use svg::{Outline, Seg};
pub use tiles::{TILE, Tiles};
