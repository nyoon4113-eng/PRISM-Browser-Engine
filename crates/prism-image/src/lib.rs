// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures for PRISM: the bytes of a `data:` URL, and PNG and GIF
//! files decoded into rows of pixels.
//!
//! Line budget: 900 lines of Rust in `src/`. The test in
//! `tests/budget.rs` fails if the crate grows past it.
//!
//! Everything here is written from the file formats' own specifications,
//! with no other crates, so a student can read how a picture becomes
//! pixels: [`data`] reads `data:` URLs, [`inflate`] unpacks the
//! compressed data inside PNG files, [`png`] and [`gif`] read the two
//! formats. SVG pictures are not decoded here: they are drawn as shapes
//! by `prism-paint`.
//!
//! Every reader takes untrusted bytes from the web, so none of them may
//! panic, loop forever or allocate without limit: a broken file gives
//! `None`. The fuzz tests in `tests/image.rs` feed them random and
//! damaged files to check this.

pub mod data;
pub mod gif;
pub mod inflate;
pub mod png;

/// The most pixels a picture may have (8192 by 8192). Bigger pictures
/// are refused, so a small file cannot ask for gigabytes of memory.
pub const MAX_PIXELS: u64 = 1 << 26;

/// A decoded picture: `width` times `height` pixels, row by row from the
/// top, four bytes each (red, green, blue and alpha, not premultiplied).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Picture {
    /// A clear picture of this size, or `None` if it is empty or too big.
    pub fn new(width: u32, height: u32) -> Option<Picture> {
        let count = u64::from(width) * u64::from(height);
        if count == 0 || count > MAX_PIXELS {
            return None;
        }
        Some(Picture {
            width,
            height,
            pixels: vec![0; count as usize * 4],
        })
    }

    /// Sets the pixel at (x, y), if it is inside the picture.
    pub fn set(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x < self.width && y < self.height {
            let at = (y as usize * self.width as usize + x as usize) * 4;
            self.pixels[at..at + 4].copy_from_slice(&rgba);
        }
    }
}

/// The kinds of picture PRISM knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Gif,
    Svg,
}

/// Which kind of picture the bytes are, from how they start (and, for
/// SVG, from the media type a `data:` URL gave, if any).
pub fn sniff(bytes: &[u8], mime: &str) -> Option<Format> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(Format::Png);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(Format::Gif);
    }
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    let svg = mime.eq_ignore_ascii_case("image/svg+xml") || start.contains("<svg");
    svg.then_some(Format::Svg)
}

/// Decodes a PNG or GIF file. SVG and anything else give `None`.
pub fn decode(bytes: &[u8]) -> Option<Picture> {
    match sniff(bytes, "")? {
        Format::Png => png::decode(bytes),
        Format::Gif => gif::decode(bytes),
        Format::Svg => None,
    }
}
