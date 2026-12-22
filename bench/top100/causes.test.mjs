// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { causes } from './causes.mjs';

const box = (tag, top, height) => ({ tag, top, height });

test('the cause is the innermost wrong height, not the boxes around it', () => {
  // body > (div > p, div): the p is too tall, so the rest moves.
  const chrome = [box('body', 0, 60), box('div', 0, 20), box('p', 0, 20), box('div', 20, 40)];
  const prism = [box('body', 0, 90), box('div', 0, 50), box('p', 0, 50), box('div', 50, 40)];
  assert.deepEqual(causes(prism, chrome, [-1, 0, 1, 0]), [2]);
});

test('a wrong box with nothing wrong inside is a cause itself', () => {
  const chrome = [box('body', 0, 60), box('div', 0, 60), box('p', 0, 20)];
  const prism = [box('body', 0, 30), box('div', 0, 30), box('p', 0, 20)];
  assert.deepEqual(causes(prism, chrome, [-1, 0, 1]), [1]);
});

test('shapes inside an svg are left out', () => {
  const chrome = [box('svg', 0, 20), box('g', 2, 16), box('path', 2, 16)];
  const prism = [box('svg', 0, 20), box('g', 0, 0), box('path', 0, 0)];
  assert.deepEqual(causes(prism, chrome, [-1, 0, 1]), []);
});
