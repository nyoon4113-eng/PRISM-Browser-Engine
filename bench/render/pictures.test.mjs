// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Tests for pictures.mjs: node --test bench/render/pictures.test.mjs

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { compare, readPng, writePng } from './pictures.mjs';

const W = 16, H = 16;
const blank = () => Buffer.alloc(W * H * 4, 255);
const box = (img, x0, y0, x1, y1, rgb) => {
  for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) img.set([...rgb, 255], (y * W + x) * 4);
  return img;
};

test('a PNG reads back as the pixels written', () => {
  const img = box(blank(), 2, 3, 9, 12, [10, 200, 30]);
  const back = readPng(writePng(W, H, img));
  assert.equal(back.width, W);
  assert.equal(back.height, H);
  assert.deepEqual(back.pixels, img);
});

test('the same picture matches fully', () => {
  const img = box(blank(), 0, 0, 8, 8, [0, 0, 0]);
  const s = compare(img, Buffer.from(img), W, H);
  assert.equal(s.content, 1);
  assert.equal(s.pixels, 1);
  assert.equal(s.squares, 1);
});

test('a missing box costs content match but blank areas do not count', () => {
  const chrome = box(blank(), 0, 0, 8, 8, [0, 0, 0]);
  const s = compare(blank(), chrome, W, H);
  assert.equal(s.content, 0);
  assert.equal(s.pixels, 0.75);
  assert.equal(s.contentShare, 0.25);
});

test('grey text a pixel off still matches its square', () => {
  const chrome = box(blank(), 0, 0, 8, 8, [128, 128, 128]);
  const ours = box(blank(), 1, 0, 9, 8, [128, 128, 128]);
  const s = compare(ours, chrome, W, H);
  assert.equal(s.content, 1);
  assert.ok(s.pixels < 1);
});

test('a pale tint is not content, so a blank picture cannot match it', () => {
  const chrome = box(box(blank(), 0, 0, 16, 8, [240, 240, 240]), 0, 8, 4, 12, [0, 0, 0]);
  const s = compare(blank(), chrome, W, H);
  assert.equal(s.content, 0);
  assert.equal(s.contentShare, 0.25);
});

test('small colour differences still match', () => {
  const a = box(blank(), 0, 0, 16, 16, [100, 100, 100]);
  const b = box(blank(), 0, 0, 16, 16, [120, 90, 100]);
  assert.equal(compare(a, b, W, H).pixels, 1);
});
