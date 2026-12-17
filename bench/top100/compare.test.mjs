// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { agree } from './compare.mjs';

const box = (tag, top, height) => ({ tag, top, height });

test('elements within 2 pixels agree, farther ones do not', () => {
  const chrome = [box('div', 0, 100), box('p', 10, 20), box('p', 40, 20)];
  const prism = [box('div', 0, 101), box('p', 12, 20), box('p', 43, 20)];
  assert.deepEqual(agree(prism, chrome), [2, 3, 3]);
});

test('elements neither browser shows are left out', () => {
  const chrome = [box('head', 0, 0), box('div', 0, 50)];
  const prism = [box('head', 0, 0), box('div', 0, 50)];
  assert.deepEqual(agree(prism, chrome), [1, 1, 1]);
});

test('an element only PRISM has is skipped, so the rest still pair up', () => {
  const chrome = [box('div', 0, 50), box('p', 50, 10)];
  const prism = [box('div', 0, 50), box('span', 0, 5), box('p', 50, 10)];
  assert.deepEqual(agree(prism, chrome), [2, 2, 2]);
});

test('an element PRISM is missing disagrees', () => {
  const chrome = [box('div', 0, 50), box('img', 50, 10)];
  const prism = [box('div', 0, 50)];
  assert.deepEqual(agree(prism, chrome), [1, 2, 1]);
});
