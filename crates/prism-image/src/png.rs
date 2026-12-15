// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PNG files (W3C PNG specification, second edition).
//!
//! A PNG is an 8-byte signature and then chunks: `IHDR` (size and pixel
//! layout), `PLTE` (the palette), `tRNS` (which colors are see-through),
//! `IDAT` (the pixels, compressed) and `IEND`. Before compressing, each
//! row was "filtered": stored as its difference from the pixels to its
//! left, above, or both, which compresses better. Decoding undoes this.
//! An interlaced PNG (Adam7) sends its pixels in seven passes, each a
//! smaller picture of every eighth, fourth or second pixel.

use crate::{Picture, inflate};

/// The seven Adam7 passes: first column, first row, and the step across
/// and down.
const ADAM7: [[u32; 4]; 7] = [
    [0, 0, 8, 8],
    [4, 0, 8, 8],
    [0, 4, 4, 8],
    [2, 0, 4, 4],
    [0, 2, 2, 4],
    [1, 0, 2, 2],
    [0, 1, 1, 2],
];

/// The picture's layout, from `IHDR`.
struct Header {
    width: u32,
    height: u32,
    depth: u8,
    /// 0 gray, 2 red-green-blue, 3 palette, 4 gray and alpha, 6 RGBA.
    color: u8,
    interlaced: bool,
}

impl Header {
    fn channels(&self) -> u32 {
        match self.color {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }
}

/// Decodes a PNG file.
pub fn decode(bytes: &[u8]) -> Option<Picture> {
    let mut rest = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let (mut header, mut palette, mut idat) = (None, Vec::new(), Vec::new());
    let mut alpha: Vec<u8> = Vec::new();
    let mut key: Option<[u16; 3]> = None;
    while rest.len() >= 12 {
        let len = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        let kind = &rest[4..8];
        let data = rest.get(8..8 + len)?;
        rest = rest.get(12 + len..)?;
        match kind {
            b"IHDR" if data.len() == 13 => header = Some(ihdr(data)?),
            b"PLTE" => palette = data.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            b"tRNS" => {
                let be = |i: usize| data.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
                match header.as_ref()?.color {
                    3 => alpha = data.to_vec(),
                    0 => key = Some([be(0)?; 3]),
                    2 => key = Some([be(0)?, be(2)?, be(4)?]),
                    _ => {}
                }
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
    }
    let h = header?;
    let mut picture = Picture::new(h.width, h.height)?;
    let bits = h.channels() * u32::from(h.depth);
    // Bytes per pixel, for the filters (at least one).
    let step = (bits as usize).div_ceil(8);
    let passes: &[[u32; 4]] = if h.interlaced {
        &ADAM7
    } else {
        &[[0, 0, 1, 1]]
    };
    let size = |p: &[u32; 4]| {
        let w = (h.width + p[2] - 1 - p[0]) / p[2];
        let rows = (h.height + p[3] - 1 - p[1]) / p[3];
        (w, rows, (w as usize * bits as usize).div_ceil(8))
    };
    let total: usize = passes
        .iter()
        .map(|p| match size(p) {
            (0, _, _) | (_, 0, _) => 0,
            (_, rows, stride) => rows as usize * (stride + 1),
        })
        .sum();
    let raw = inflate::zlib(&idat, total)?;
    let mut at = 0;
    for p in passes {
        let (w, rows, stride) = size(p);
        if w == 0 || rows == 0 {
            continue;
        }
        let mut prev = vec![0u8; stride];
        for row in 0..rows {
            let filter = *raw.get(at)?;
            let mut line = raw.get(at + 1..at + 1 + stride)?.to_vec();
            at += 1 + stride;
            unfilter(filter, &mut line, &prev, step)?;
            for i in 0..w {
                let rgba = pixel(&h, &line, i as usize, &palette, &alpha, key)?;
                picture.set(p[0] + i * p[2], p[1] + row * p[3], rgba);
            }
            prev = line;
        }
    }
    Some(picture)
}

fn ihdr(d: &[u8]) -> Option<Header> {
    let width = u32::from_be_bytes(d[0..4].try_into().ok()?);
    let height = u32::from_be_bytes(d[4..8].try_into().ok()?);
    let (depth, color) = (d[8], d[9]);
    let ok = match color {
        0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(depth, 8 | 16),
        _ => false,
    };
    if !ok || d[10] != 0 || d[11] != 0 || d[12] > 1 {
        return None;
    }
    Some(Header {
        width,
        height,
        depth,
        color,
        interlaced: d[12] == 1,
    })
}

/// Undoes a row's filter, in place. `prev` is the row above, already
/// unfiltered (zeros for the first row); `step` is bytes per pixel.
fn unfilter(filter: u8, line: &mut [u8], prev: &[u8], step: usize) -> Option<()> {
    for i in 0..line.len() {
        let left = if i >= step { line[i - step] } else { 0 };
        let up = prev[i];
        let corner = if i >= step { prev[i - step] } else { 0 };
        let guess = match filter {
            0 => 0,
            1 => left,
            2 => up,
            3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
            4 => paeth(left, up, corner),
            _ => return None,
        };
        line[i] = line[i].wrapping_add(guess);
    }
    Some(())
}

/// The Paeth guess: whichever of left, up and corner is nearest to
/// left + up - corner.
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// The color of pixel `i` of an unfiltered row.
fn pixel(
    h: &Header,
    line: &[u8],
    i: usize,
    palette: &[[u8; 3]],
    alpha: &[u8],
    key: Option<[u16; 3]>,
) -> Option<[u8; 4]> {
    let n = h.channels() as usize;
    let sample = |k: usize| -> Option<u16> {
        let index = i * n + k;
        Some(match h.depth {
            16 => u16::from_be_bytes([*line.get(index * 2)?, *line.get(index * 2 + 1)?]),
            8 => u16::from(*line.get(index)?),
            d => {
                let bit = index * usize::from(d);
                let byte = *line.get(bit / 8)?;
                u16::from(byte >> (8 - d as usize - bit % 8) & ((1 << d) - 1))
            }
        })
    };
    // Scales a sample to 0..=255.
    let eight = |v: u16| match h.depth {
        16 => (v >> 8) as u8,
        d => (u32::from(v) * 255 / ((1u32 << d) - 1)) as u8,
    };
    let mut s = [0u16; 4];
    for (k, slot) in s.iter_mut().enumerate().take(n) {
        *slot = sample(k)?;
    }
    let keyed = |rgb: [u16; 3]| if key == Some(rgb) { 0 } else { 255 };
    Some(match h.color {
        0 => [eight(s[0]), eight(s[0]), eight(s[0]), keyed([s[0]; 3])],
        2 => [
            eight(s[0]),
            eight(s[1]),
            eight(s[2]),
            keyed([s[0], s[1], s[2]]),
        ],
        3 => {
            let [r, g, b] = *palette.get(usize::from(s[0]))?;
            [
                r,
                g,
                b,
                alpha.get(usize::from(s[0])).copied().unwrap_or(255),
            ]
        }
        4 => [eight(s[0]), eight(s[0]), eight(s[0]), eight(s[1])],
        _ => [eight(s[0]), eight(s[1]), eight(s[2]), eight(s[3])],
    })
}
