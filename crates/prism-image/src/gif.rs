// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! GIF files (GIF89a specification). PRISM draws the first frame.
//!
//! A GIF has a screen size, maybe a palette of up to 256 colors, then
//! blocks: extensions (one says which palette entry is see-through) and
//! images. An image is a rectangle of palette numbers, compressed with
//! LZW: the decoder builds a table of byte strings as it reads, and each
//! code stands for one string in the table. Data comes in sub-blocks of
//! at most 255 bytes, each after its length.

use crate::Picture;

/// Decodes the first frame of a GIF file.
pub fn decode(bytes: &[u8]) -> Option<Picture> {
    if !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    let u16_at = |i: usize| Some(u16::from_le_bytes([*bytes.get(i)?, *bytes.get(i + 1)?]));
    let (width, height) = (u16_at(6)?, u16_at(8)?);
    let flags = *bytes.get(10)?;
    let mut at = 13;
    let mut global: &[u8] = &[];
    if flags & 0x80 != 0 {
        let len = 3 << ((flags & 7) + 1);
        global = bytes.get(at..at + len)?;
        at += len;
    }
    let mut picture = Picture::new(width.into(), height.into())?;
    let mut clear = None;
    loop {
        match *bytes.get(at)? {
            // An extension: a label, then sub-blocks.
            0x21 => {
                let label = *bytes.get(at + 1)?;
                at += 2;
                if label == 0xf9 && bytes.get(at) == Some(&4) {
                    let (packed, index) = (*bytes.get(at + 1)?, *bytes.get(at + 4)?);
                    clear = (packed & 1 != 0).then_some(index);
                }
                sub_blocks(bytes, &mut at)?;
            }
            0x2c => {
                let (x, y) = (u16_at(at + 1)?, u16_at(at + 3)?);
                let (w, h) = (u16_at(at + 5)?, u16_at(at + 7)?);
                let flags = *bytes.get(at + 9)?;
                at += 10;
                let mut palette = global;
                if flags & 0x80 != 0 {
                    let len = 3 << ((flags & 7) + 1);
                    palette = bytes.get(at..at + len)?;
                    at += len;
                }
                let min = *bytes.get(at)?;
                at += 1;
                let data = sub_blocks(bytes, &mut at)?;
                let count = usize::from(w) * usize::from(h);
                let indexes = lzw(&data, min, count)?;
                let rows = row_order(h, flags & 0x40 != 0);
                for (i, &index) in indexes.iter().enumerate() {
                    let (col, row) = (i % usize::from(w), rows[i / usize::from(w)]);
                    let rgb = palette.get(usize::from(index) * 3..usize::from(index) * 3 + 3);
                    if let (Some(c), false) = (rgb, clear == Some(index)) {
                        let px = u32::from(x) + col as u32;
                        picture.set(px, u32::from(y) + u32::from(row), [c[0], c[1], c[2], 255]);
                    }
                }
                return Some(picture);
            }
            // The end of the file, with no image.
            _ => return None,
        }
    }
}

/// Reads sub-blocks from `at` up to the empty one that ends them, and
/// gives their bytes joined.
fn sub_blocks(bytes: &[u8], at: &mut usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let len = usize::from(*bytes.get(*at)?);
        *at += 1;
        if len == 0 {
            return Some(out);
        }
        out.extend_from_slice(bytes.get(*at..*at + len)?);
        *at += len;
    }
}

/// Which picture row each row of an image fills. An interlaced image
/// sends every eighth row from 0, every eighth from 4, every fourth
/// from 2, then every second from 1.
fn row_order(h: u16, interlaced: bool) -> Vec<u16> {
    if !interlaced {
        return (0..h).collect();
    }
    [(0, 8), (4, 8), (2, 4), (1, 2)]
        .iter()
        .flat_map(|&(start, step)| (start..h).step_by(step))
        .collect()
}

/// Decodes LZW data into at most `limit` palette numbers. `min` is the
/// code size the image gives; codes start one bit wider and grow as the
/// table fills, up to 12 bits (4096 entries).
fn lzw(data: &[u8], min: u8, limit: usize) -> Option<Vec<u8>> {
    if !(1..=11).contains(&min) {
        return None;
    }
    let clear = 1u16 << min;
    let end = clear + 1;
    // Each table entry is an earlier entry plus one byte; `first` is the
    // byte its string starts with, and `len` how long the string is.
    let mut prefix = vec![0u16; 4096];
    let mut last = vec![0u8; 4096];
    let mut first = vec![0u8; 4096];
    let mut len = vec![0u16; 4096];
    for c in 0..clear {
        (last[c as usize], first[c as usize], len[c as usize]) = (c as u8, c as u8, 1);
    }
    let (mut size, mut next, mut prev): (u32, u16, Option<u16>) =
        (u32::from(min) + 1, end + 1, None);
    let (mut held, mut count, mut pos) = (0u32, 0u32, 0usize);
    let mut out = Vec::with_capacity(limit);
    while out.len() < limit {
        while count < size {
            let Some(&b) = data.get(pos) else {
                return Some(out);
            };
            held |= u32::from(b) << count;
            count += 8;
            pos += 1;
        }
        let code = (held & ((1 << size) - 1)) as u16;
        held >>= size;
        count -= size;
        if code == clear {
            (size, next, prev) = (u32::from(min) + 1, end + 1, None);
            continue;
        }
        if code == end {
            break;
        }
        let Some(p) = prev else {
            if code >= clear {
                return None;
            }
            out.push(code as u8);
            prev = Some(code);
            continue;
        };
        let known = code < next;
        if !known && code != next {
            return None;
        }
        if next < 4096 {
            let k = if known {
                first[code as usize]
            } else {
                first[p as usize]
            };
            let n = next as usize;
            (prefix[n], last[n], first[n], len[n]) = (p, k, first[p as usize], len[p as usize] + 1);
            next += 1;
            if u32::from(next) == 1 << size && size < 12 {
                size += 1;
            }
        }
        // Write the code's string, which is built back to front.
        let mut c = code.min(next - 1) as usize;
        let start = out.len();
        out.resize(start + len[c] as usize, 0);
        for i in (start..out.len()).rev() {
            out[i] = last[c];
            c = prefix[c] as usize;
        }
        out.truncate(limit);
        prev = Some(code);
    }
    Some(out)
}
