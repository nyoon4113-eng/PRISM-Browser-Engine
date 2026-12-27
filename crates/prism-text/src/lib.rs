// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's text stage: turns a paragraph's letters into glyphs from real
//! fonts and says where its lines may break. [`TextShaper`] is what
//! prism-layout measures text with once it is handed one.
//!
//! For each paragraph it:
//!
//! 1. Works out which way each letter reads (the Unicode bidi algorithm,
//!    `unicode-bidi`), so Arabic and Hebrew read right to left inside
//!    English and the other way round.
//! 2. Picks a font for each letter: the first of the style's fonts that
//!    has it, else a color emoji font for emoji, else the system's choice
//!    (DirectWrite's on Windows), else a fallback list ([`FontDb`]).
//! 3. Cuts the paragraph where the style, font, direction or script
//!    changes, and shapes each part with `rustybuzz`, a Rust port of
//!    HarfBuzz, so Arabic letters join and accents sit on their letters.
//! 4. Cuts the glyphs again where lines may break (the Unicode line
//!    breaking rules, `unicode-linebreak`), into the pieces layout fills
//!    lines with.
//!
//! Layout runs each paragraph inside one of its beams, so paragraphs are
//! shaped and broken into lines in parallel. Fonts are shared: every tab
//! uses the one [`FontDb::shared`], and each font file is read once.

mod fonts;
mod scan;
mod shape;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod system;
mod web;

pub use fonts::FontDb;
pub use shape::TextShaper;
