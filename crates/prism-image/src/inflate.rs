// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! DEFLATE, the compression inside PNG files (RFC 1951), in its zlib
//! wrapper (RFC 1950).
//!
//! Compressed data is a run of blocks. A block is stored as it is, or
//! written in Huffman codes: short bit patterns for common bytes and for
//! "copy `length` bytes from `distance` back", which is how repeats are
//! squeezed out. The codes are a fixed set, or a set the block sends
//! first, itself in codes. This decoder follows the layout of Mark
//! Adler's `puff.c`, the small reference decoder.

/// Reads bits from the bytes, lowest bit first, as DEFLATE packs them.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    held: u32,
    count: u32,
}

impl Bits<'_> {
    /// The next `n` bits (up to 16) as a number.
    fn take(&mut self, n: u32) -> Option<u32> {
        while self.count < n {
            let byte = *self.data.get(self.pos)?;
            self.pos += 1;
            self.held |= u32::from(byte) << self.count;
            self.count += 8;
        }
        let v = self.held & ((1 << n) - 1);
        self.held >>= n;
        self.count -= n;
        Some(v)
    }
}

/// A Huffman code, as DEFLATE sends it: how many codes there are of each
/// length, and the symbols in code order.
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    /// Builds the code from each symbol's code length (0 = unused).
    /// `None` if the lengths ask for more codes than there are.
    fn new(lengths: &[u8]) -> Option<Huffman> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        // Each length has twice the codes of the one before, less those
        // already used.
        let mut left: i32 = 1;
        for &c in &counts[1..] {
            left = left * 2 - i32::from(c);
            if left < 0 {
                return None;
            }
        }
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offsets[l as usize] as usize] = sym as u16;
                offsets[l as usize] += 1;
            }
        }
        Some(Huffman { counts, symbols })
    }

    /// Reads one symbol, a bit at a time: codes of each length come right
    /// after the codes of the length before.
    fn read(&self, bits: &mut Bits) -> Option<u16> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.take(1)? as i32;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                return self.symbols.get((index + code - first) as usize).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// For length symbols 257 to 285: the shortest length, and how many
/// extra bits add to it.
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// The same for distance symbols 0 to 29.
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order in which a block sends the lengths of its code-length code.
const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Unpacks zlib data: a two-byte header, DEFLATE blocks, and a checksum
/// (not checked). Gives up past `limit` bytes of output.
pub fn zlib(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let [cmf, flg] = [*data.first()?, *data.get(1)?];
    let preset_dictionary = flg & 0x20 != 0;
    if cmf & 0x0f != 8 || (u16::from(cmf) << 8 | u16::from(flg)) % 31 != 0 || preset_dictionary {
        return None;
    }
    inflate(&data[2..], limit)
}

/// Unpacks raw DEFLATE data. Gives up past `limit` bytes of output.
pub fn inflate(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut bits = Bits {
        data,
        pos: 0,
        held: 0,
        count: 0,
    };
    let mut out = Vec::new();
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => stored(&mut bits, &mut out, limit)?,
            1 => {
                let mut lengths = [8u8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                let codes = Huffman::new(&lengths)?;
                let dists = Huffman::new(&[5; 30])?;
                block(&mut bits, &mut out, &codes, &dists, limit)?;
            }
            2 => {
                let (codes, dists) = dynamic(&mut bits)?;
                block(&mut bits, &mut out, &codes, &dists, limit)?;
            }
            _ => return None,
        }
        if last {
            return Some(out);
        }
    }
}

/// A stored block: its length, the length again flipped, then the bytes.
fn stored(bits: &mut Bits, out: &mut Vec<u8>, limit: usize) -> Option<()> {
    bits.held = 0;
    bits.count = 0;
    let at = bits.pos;
    let head = bits.data.get(at..at + 4)?;
    let len = usize::from(u16::from_le_bytes([head[0], head[1]]));
    if u16::from_le_bytes([head[2], head[3]]) != !(len as u16) || out.len() + len > limit {
        return None;
    }
    out.extend_from_slice(bits.data.get(at + 4..at + 4 + len)?);
    bits.pos = at + 4 + len;
    Some(())
}

/// The codes a dynamic block sends before its data.
fn dynamic(bits: &mut Bits) -> Option<(Huffman, Huffman)> {
    let nlen = bits.take(5)? as usize + 257;
    let ndist = bits.take(5)? as usize + 1;
    let ncode = bits.take(4)? as usize + 4;
    if nlen > 286 || ndist > 30 {
        return None;
    }
    let mut code_lengths = [0u8; 19];
    for &i in &ORDER[..ncode] {
        code_lengths[i] = bits.take(3)? as u8;
    }
    let lencode = Huffman::new(&code_lengths)?;
    let mut lengths = vec![0u8; nlen + ndist];
    let mut i = 0;
    while i < lengths.len() {
        let sym = lencode.read(bits)?;
        let (value, times) = match sym {
            0..=15 => (sym as u8, 1),
            // Repeat the length before 3 to 6 times.
            16 => (*lengths.get(i.checked_sub(1)?)?, 3 + bits.take(2)?),
            // Zeros, 3 to 10 or 11 to 138 times.
            17 => (0, 3 + bits.take(3)?),
            _ => (0, 11 + bits.take(7)?),
        };
        for _ in 0..times {
            *lengths.get_mut(i)? = value;
            i += 1;
        }
    }
    // A block with no end-of-block code could never end.
    if lengths[256] == 0 {
        return None;
    }
    Some((
        Huffman::new(&lengths[..nlen])?,
        Huffman::new(&lengths[nlen..])?,
    ))
}

/// The data of a coded block: bytes, and copies of bytes already out.
fn block(
    bits: &mut Bits,
    out: &mut Vec<u8>,
    codes: &Huffman,
    dists: &Huffman,
    limit: usize,
) -> Option<()> {
    loop {
        let sym = codes.read(bits)? as usize;
        match sym {
            0..=255 => out.push(sym as u8),
            256 => return Some(()),
            _ => {
                let s = sym - 257;
                let len =
                    *LENGTH_BASE.get(s)? as usize + bits.take(u32::from(LENGTH_EXTRA[s]))? as usize;
                let d = dists.read(bits)? as usize;
                let dist =
                    *DIST_BASE.get(d)? as usize + bits.take(u32::from(DIST_EXTRA[d]))? as usize;
                let from = out.len().checked_sub(dist)?;
                for k in 0..len {
                    out.push(out[from + k]);
                }
            }
        }
        if out.len() > limit {
            return None;
        }
    }
}
