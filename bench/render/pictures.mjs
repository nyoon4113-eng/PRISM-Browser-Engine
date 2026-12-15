// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Pictures for the render benchmark: reading and writing PNG files, and
// comparing PRISM's picture of a page with Chrome's. See bench.mjs for
// what the scores mean.

import { inflateSync, deflateSync } from 'node:zlib';

/** How far apart two colour channels may be and still match. */
export const NEAR = 32;
/** How far a square's average colour may be from another and still look the same. */
export const SHOW = 24;

// ---- PNG: just enough to read Chrome's screenshots and write pictures ----
export function readPng(buf) {
  let p = 8;
  let width, height, type, depth;
  const idat = [];
  while (p < buf.length) {
    const len = buf.readUInt32BE(p);
    const kind = buf.toString('latin1', p + 4, p + 8);
    const data = buf.subarray(p + 8, p + 8 + len);
    if (kind === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      depth = data[8];
      type = data[9];
      if (depth !== 8 || data[12] !== 0 || (type !== 2 && type !== 6)) {
        throw new Error('only 8-bit RGB or RGBA PNGs without interlacing are read');
      }
    } else if (kind === 'IDAT') idat.push(data);
    p += 12 + len;
  }
  const bpp = type === 6 ? 4 : 3;
  const raw = inflateSync(Buffer.concat(idat));
  const stride = width * bpp;
  const out = Buffer.alloc(width * height * 4);
  let prev = Buffer.alloc(stride);
  for (let y = 0; y < height; y++) {
    const f = raw[y * (stride + 1)];
    const line = Buffer.from(raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1)));
    for (let i = 0; i < stride; i++) {
      const a = i >= bpp ? line[i - bpp] : 0;
      const b = prev[i];
      const c = i >= bpp ? prev[i - bpp] : 0;
      let v = line[i];
      if (f === 1) v += a;
      else if (f === 2) v += b;
      else if (f === 3) v += (a + b) >> 1;
      else if (f === 4) {
        const pa = Math.abs(b - c), pb = Math.abs(a - c), pc = Math.abs(a + b - 2 * c);
        v += pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
      line[i] = v & 255;
    }
    for (let x = 0; x < width; x++) {
      const o = (y * width + x) * 4;
      out[o] = line[x * bpp];
      out[o + 1] = line[x * bpp + 1];
      out[o + 2] = line[x * bpp + 2];
      out[o + 3] = bpp === 4 ? line[x * bpp + 3] : 255;
    }
    prev = line;
  }
  return { width, height, pixels: out };
}

const CRC = new Int32Array(256).map((_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c;
});
const crc32 = (buf) => {
  let c = -1;
  for (const b of buf) c = CRC[(c ^ b) & 255] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
};
export function writePng(width, height, rgba) {
  const chunk = (kind, data) => {
    const head = Buffer.alloc(8);
    head.writeUInt32BE(data.length, 0);
    head.write(kind, 4, 'latin1');
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])), 0);
    return Buffer.concat([head, data, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr.set([8, 6, 0, 0, 0], 8);
  const raw = Buffer.alloc(height * (width * 4 + 1));
  for (let y = 0; y < height; y++) {
    rgba.copy(raw, y * (width * 4 + 1) + 1, y * width * 4, (y + 1) * width * 4);
  }
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

// ---- comparing pictures ----

/** Compares PRISM's picture with Chrome's, both `W` x `H` RGBA.
 *
 * - `pixels`: the share of pixels whose colour is within `NEAR` of Chrome's.
 * - `squares`: the same for the average colour of each 8x8 square.
 * - `content`: the page's score. Of the 8x8 squares that clearly show
 *   something in either browser (their average is more than `SHOW` from the
 *   background), the share that look the same. A blank page scores 0, text
 *   a pixel or two off still counts, and a block in the wrong place does not.
 * - `contentShare`: how much of the page those squares are.
 *
 * The background is Chrome's most common colour. */
export function compare(ours, theirs, W, H) {
  const n = W * H;
  const counts = new Map();
  for (let i = 0; i < n; i += 7) {
    const k = theirs.readUInt32BE(i * 4);
    counts.set(k, (counts.get(k) || 0) + 1);
  }
  const bg = [...counts].sort((a, b) => b[1] - a[1])[0][0];
  const bgRgb = [(bg >>> 24) & 255, (bg >>> 16) & 255, (bg >>> 8) & 255];
  let same = 0;
  for (let o = 0; o < n * 4; o += 4) {
    if ([0, 1, 2].every((c) => Math.abs(ours[o + c] - theirs[o + c]) <= NEAR)) same++;
  }
  const sq = 8;
  let squares = 0, sqSame = 0, content = 0, contentSame = 0;
  for (let sy = 0; sy < H / sq; sy++) {
    for (let sx = 0; sx < W / sq; sx++) {
      const a = [0, 0, 0], b = [0, 0, 0];
      let k = 0;
      for (let y = sy * sq; y < Math.min((sy + 1) * sq, H); y++) {
        for (let x = sx * sq; x < Math.min((sx + 1) * sq, W); x++, k++) {
          const o = (y * W + x) * 4;
          for (let c = 0; c < 3; c++) {
            a[c] += ours[o + c];
            b[c] += theirs[o + c];
          }
        }
      }
      const match = a.every((v, c) => Math.abs(v - b[c]) / k <= SHOW);
      const shows = (s) => s.some((v, c) => Math.abs(v / k - bgRgb[c]) > SHOW);
      squares++;
      if (match) sqSame++;
      if (shows(a) || shows(b)) {
        content++;
        if (match) contentSame++;
      }
    }
  }
  return {
    pixels: same / n,
    squares: sqSame / squares,
    content: content ? contentSame / content : 1,
    contentShare: content / squares,
  };
}
