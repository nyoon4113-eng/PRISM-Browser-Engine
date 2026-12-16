// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's GPU stage: puts a display list on the screen.
//!
//! The page is cut into 256-pixel tiles (see `prism_paint::Tiles`). A tile
//! is drawn once by [vello](https://github.com/linebender/vello), a
//! renderer that runs on the GPU's compute shaders, and kept in a texture
//! called the atlas. Each frame then only copies the kept tiles to the
//! screen at the scroll position, which is why scrolling stays smooth:
//! the expensive part, drawing, happens once per tile, not once per frame.
//!
//! Text needs no glyph atlas of its own. vello fills each glyph from its
//! outline, so text stays sharp at any zoom, and its renderer keeps the
//! GPU form of every glyph it has met (per font, size and glyph) from one
//! frame to the next. A glyph is prepared once, and a tile that holds it
//! is drawn once and then only copied.
//!
//! Boxes that move on their own (CSS animations of `opacity` and
//! `transform`), fixed boxes, and whatever they may pass under are lifted
//! out of the tiles and drawn over them each frame they change. When the
//! animations end, the page settles back into the tiles. Only opacity and
//! 2D transforms animate, on one clock that starts when the page is first
//! shown.
//!
//! - [`Gpu`] finds a graphics card, or a software one when there is none.
//! - [`Renderer`] keeps the tiles of one page and draws frames of it.
//! - [`Compositor`] runs a renderer on its own thread for a window, so
//!   scrolling never waits for the page to be laid out.

mod atlas;
mod compose;
mod compositor;
mod draw;
mod gpu;
mod helper;
mod platform;
mod renderer;

pub use compositor::{Compositor, Msg};
pub use draw::{Painter, Place};
pub use gpu::{Error, Gpu, read_pixels};
pub use renderer::{Drawn, Renderer};
pub use vello::wgpu;
