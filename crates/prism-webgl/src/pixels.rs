// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pixels in the formats of textures: how many bytes they take, and how
//! pictures become them.

/// How the bytes of an upload are laid out.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub align: usize,
    pub row: usize,
    pub rows: usize,
    pub skip_pixels: usize,
    pub skip_rows: usize,
    pub skip_images: usize,
}

impl Default for Layout {
    fn default() -> Layout {
        Layout {
            align: 4,
            row: 0,
            rows: 0,
            skip_pixels: 0,
            skip_rows: 0,
            skip_images: 0,
        }
    }
}

/// How many parts a pixel of this format has.
fn parts(format: u32) -> Option<usize> {
    Some(match format {
        0x1908 | 0x8D99 | 0x8C42 => 4,
        0x1907 | 0x8D98 | 0x8C40 => 3,
        0x190A | 0x8227 | 0x8228 | 0x84F9 => 2,
        0x1909 | 0x1906 | 0x1903 | 0x8D94 | 0x1902 => 1,
        _ => return None,
    })
}

/// The bytes of a pixel.
pub(crate) fn bytes(format: u32, kind: u32) -> Option<usize> {
    let parts = parts(format)?;
    Some(match kind {
        0x1400 | 0x1401 => parts,
        0x1402 | 0x1403 | 0x140B | 0x8D61 => parts * 2,
        0x1404..=0x1406 => parts * 4,
        0x8363 | 0x8033 | 0x8034 => 2,
        0x8368 | 0x8C3B | 0x8C3E | 0x84FA => 4,
        0x8DAD => 8,
        _ => return None,
    })
}

impl Layout {
    /// How far apart rows start.
    fn stride(&self, w: usize, size: usize) -> Option<usize> {
        let row = if self.row > 0 { self.row } else { w };
        row.checked_mul(size)?.checked_next_multiple_of(self.align)
    }

    /// How many bytes an upload of this size reads.
    pub fn needs(&self, [w, h, d]: [usize; 3], size: usize) -> Option<usize> {
        if w == 0 || h == 0 || d == 0 {
            return Some(0);
        }
        let stride = self.stride(w, size)?;
        let image = stride.checked_mul(if self.rows > 0 { self.rows } else { h })?;
        let start = image.checked_mul(self.skip_images)?;
        let start = start.checked_add(stride.checked_mul(self.skip_rows)?)?;
        let start = start.checked_add(self.skip_pixels.checked_mul(size)?)?;
        let rows = image
            .checked_mul(d - 1)?
            .checked_add(stride.checked_mul(h - 1)?)?;
        start.checked_add(rows)?.checked_add(w.checked_mul(size)?)
    }

    /// The rows of an upload close together, from the last to the first if
    /// `flip`. The bytes must be as many as [`Layout::needs`] says.
    pub fn tight(&self, data: &[u8], [w, h, d]: [usize; 3], size: usize, flip: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(w * h * d * size);
        let stride = self.stride(w, size).unwrap_or(0);
        let image = stride * if self.rows > 0 { self.rows } else { h };
        let start = image * self.skip_images + stride * self.skip_rows + self.skip_pixels * size;
        for z in 0..d {
            for y in 0..h {
                let y = if flip { h - 1 - y } else { y };
                let at = start + z * image + y * stride;
                out.extend_from_slice(&data[at..at + w * size]);
            }
        }
        out
    }
}

/// Multiplies the colors by the alpha, where there is one.
pub(crate) fn multiply(data: &mut [u8], format: u32, kind: u32) {
    let by = |c: u8, a: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
    match (format, kind) {
        (0x1908, 0x1401) => {
            for p in data.as_chunks_mut::<4>().0 {
                for i in 0..3 {
                    p[i] = by(p[i], p[3]);
                }
            }
        }
        (0x190A, 0x1401) => {
            for p in data.as_chunks_mut::<2>().0 {
                p[0] = by(p[0], p[1]);
            }
        }
        (0x1908, 0x1406) => {
            for p in data.as_chunks_mut::<16>().0 {
                let at = |p: &[u8], i: usize| {
                    f32::from_ne_bytes([p[i * 4], p[i * 4 + 1], p[i * 4 + 2], p[i * 4 + 3]])
                };
                let a = at(p, 3);
                for i in 0..3 {
                    let v = (at(p, i) * a).to_ne_bytes();
                    p[i * 4..i * 4 + 4].copy_from_slice(&v);
                }
            }
        }
        _ => {}
    }
}

/// A number as a half-size float.
fn half(n: f32) -> u16 {
    let bits = n.to_bits();
    let sign = (bits >> 16) as u16 & 0x8000;
    let power = ((bits >> 23) & 0xff) as i32 - 112;
    match power {
        ..=0 => sign,
        31.. => sign | 0x7c00,
        _ => sign | ((power as u16) << 10) | ((bits >> 13) & 0x3ff) as u16,
    }
}

/// A picture, red, green, blue and alpha in bytes, in another format.
pub(crate) fn convert(rgba: &[u8], format: u32, kind: u32) -> Option<Vec<u8>> {
    if (format, kind) == (0x1908, 0x1401) {
        return Some(rgba.to_vec());
    }
    let pick: &[usize] = match format {
        0x1908 | 0x8D99 | 0x8C42 => &[0, 1, 2, 3],
        0x1907 | 0x8D98 | 0x8C40 => &[0, 1, 2],
        0x190A => &[0, 3],
        0x8227 | 0x8228 => &[0, 1],
        0x1909 | 0x1903 | 0x8D94 => &[0],
        0x1906 => &[3],
        _ => return None,
    };
    let size = bytes(format, kind)?;
    let mut out = Vec::with_capacity(rgba.len() / 4 * size);
    for p in rgba.as_chunks::<4>().0 {
        let short = |bits: [u32; 4]| {
            let mut all = 0u32;
            for (c, n) in p.iter().zip(bits) {
                if n > 0 {
                    let most = (1 << n) - 1;
                    all = (all << n) | ((u32::from(*c) * most + 127) / 255);
                }
            }
            (all as u16).to_ne_bytes()
        };
        match kind {
            0x1401 => out.extend(pick.iter().map(|&i| p[i])),
            0x1406 => {
                for &i in pick {
                    out.extend((f32::from(p[i]) / 255.0).to_ne_bytes());
                }
            }
            0x140B | 0x8D61 => {
                for &i in pick {
                    out.extend(half(f32::from(p[i]) / 255.0).to_ne_bytes());
                }
            }
            0x8363 => out.extend(short([5, 6, 5, 0])),
            0x8033 => out.extend(short([4, 4, 4, 4])),
            0x8034 => out.extend(short([5, 5, 5, 1])),
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_are_measured() {
        let l = Layout::default();
        // Rows of three bytes start four apart, but the last ends at once.
        assert_eq!(l.needs([1, 2, 1], 3), Some(7));
        assert_eq!(l.needs([0, 2, 1], 3), Some(0));
        let l = Layout {
            align: 1,
            row: 5,
            skip_rows: 1,
            skip_pixels: 2,
            ..l
        };
        assert_eq!(l.needs([2, 2, 1], 1), Some(5 + 2 + 5 + 2));
        assert_eq!(l.needs([usize::MAX, 2, 1], 4), None);
        let data: Vec<u8> = (0..14).collect();
        assert_eq!(l.tight(&data, [2, 2, 1], 1, false), [7, 8, 12, 13]);
        assert_eq!(l.tight(&data, [2, 2, 1], 1, true), [12, 13, 7, 8]);
    }

    #[test]
    fn pictures_change_format() {
        let p = [255, 128, 0, 255];
        assert_eq!(convert(&p, 0x1907, 0x1401), Some(vec![255, 128, 0]));
        assert_eq!(convert(&p, 0x1906, 0x1401), Some(vec![255]));
        let short = (31u16 << 11) | (32 << 5);
        assert_eq!(
            convert(&p, 0x1907, 0x8363),
            Some(short.to_ne_bytes().to_vec())
        );
        assert_eq!(half(1.0), 0x3c00);
        assert_eq!(half(0.5), 0x3800);
    }
}
