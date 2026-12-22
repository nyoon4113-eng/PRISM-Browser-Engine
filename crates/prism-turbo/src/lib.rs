// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM tech: PRISM's fast parts, packed so another engine can plug
//! them in like a turbo.
//!
//! Each turbo pack takes over one job from the host engine and hands the
//! result back in a form the host can read without copying. This first
//! pack reads HTML.
//!
//! - [`html::read`] turns a page into PRISM's Tiny DOM, a few packed
//!   tables instead of one object per node.
//! - [`html::walk`] hands the host every element, text and comment in
//!   page order. Every name and text it hands over is borrowed straight
//!   from PRISM's tables, so the handoff copies nothing.
//! - [`html::Batch`] reads many pages at once, one per core, through the
//!   Beam Router, which learns on each computer whether spreading the
//!   pages out pays or not.
//! - After the host edits the page, [`Dom::take_changes`] gives only the
//!   nodes that changed, so the host redoes only that part.
//!
//! The second pack, [`style`], works out every element's style from the
//! page's CSS.
//!
//! - [`style::Style::style`] styles a whole page, level by level, with the
//!   Beam Router spreading each level over the cores when that pays.
//!   Look-alike siblings share one style record instead of each working
//!   theirs out.
//! - [`style::Style::restyle`] restyles only what changed since the last
//!   pass, using the page's change flags.
//! - [`style::Style::of`] hands the host an element's computed style as a
//!   shared, read-only record: many elements point at the same one, and
//!   nothing is copied.
//! - Sheets are kept once read, so the next page of a site that uses the
//!   same CSS skips reading it.
//!
//! The packs build with no outside crates. `bench/turbo-meter` measures
//! them against html5ever, the reader Servo and Blitz use, and Stylo, the
//! style engine of Firefox, Servo and Blitz.

pub mod html;
pub mod style;

pub use prism_core::{Mode, Router};
pub use prism_css::{ComputedStyle, Report, Sheet, Styler};
pub use prism_dom::{BELOW, Dom, LAYOUT, Namespace, NodeId, NodeKind, PAINT, STYLE};
