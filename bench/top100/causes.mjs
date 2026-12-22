// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Finds where PRISM first goes wrong on each saved page, and groups the
// pages by the kind of element it goes wrong at, so one fix can mend many.
//
//   (cd bench/chrome && TREE=1 node boxes.mjs <folder>)
//   node bench/top100/causes.mjs <folder> [pages to show for each kind]
//
// A wrong height makes every box around it wrong too, and moves all that
// is below it. So an element is a cause when its height differs from
// Chrome's but the height of everything inside it is right. Shapes inside
// an svg are left out.
//
// Reads the .prism.txt and .chrome.txt files that compare.mjs reads, and
// the .tree.txt files from TREE=1. Prints the kinds of cause (tag,
// display, position), the ones that come first on the most pages first.

import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { NEAR, pair, read } from './compare.mjs';

/// The causes on one page, as line numbers, in page order. `parents` has
/// the line number of each element's parent, -1 for none.
export function causes(prism, chrome, parents) {
  const pairs = pair(prism, chrome);
  const inSvg = [];
  chrome.forEach((_, j) => {
    const up = parents[j];
    inSvg[j] = up >= 0 && (inSvg[up] || chrome[up].tag === 'svg');
  });
  const wrong = chrome.map(
    (c, j) => !inSvg[j] && pairs[j] !== null && Math.abs(pairs[j].height - c.height) > NEAR,
  );
  // Whether something inside each element is wrong. Children come after
  // their parents, so going backwards sees them first.
  const inside = chrome.map(() => false);
  for (let j = chrome.length - 1; j >= 0; j--) {
    if ((wrong[j] || inside[j]) && parents[j] >= 0) inside[parents[j]] = true;
  }
  return chrome.map((_, j) => j).filter((j) => wrong[j] && !inside[j]);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const [folder, show = '4'] = process.argv.slice(2);
  const kinds = new Map();
  let total = 0;
  for (const file of readdirSync(folder).filter((f) => f.endsWith('.tree.txt'))) {
    const name = file.replace(/\.tree\.txt$/, '');
    const chrome = read(join(folder, `${name}.chrome.txt`));
    const prism = read(join(folder, `${name}.prism.txt`));
    const tree = readFileSync(join(folder, file), 'utf8')
      .split('\n')
      .filter(Boolean)
      .map((line) => line.split(' '));
    const found = causes(prism, chrome, tree.map((t) => Number(t[0])));
    const pairs = pair(prism, chrome);
    found.forEach((j, rank) => {
      const [, display, position, id] = tree[j];
      const kind = `${chrome[j].tag} ${display} ${position}`;
      if (!kinds.has(kind)) kinds.set(kind, { count: 0, first: 0, pages: new Map() });
      const k = kinds.get(kind);
      k.count++;
      total++;
      if (rank === 0) k.first++;
      if (!k.pages.has(name)) {
        const c = chrome[j];
        k.pages.set(name, `${name} ${id.slice(0, 60)}  Chrome ${c.height}px, PRISM ${pairs[j].height}px`);
      }
    });
  }
  const sorted = [...kinds].sort(
    ([, a], [, b]) => b.first - a.first || b.pages.size - a.pages.size || b.count - a.count,
  );
  for (const [kind, k] of sorted) {
    console.log(`${kind}: first on ${k.first} pages, on ${k.pages.size} pages, ${k.count} in all`);
    for (const line of [...k.pages.values()].slice(0, Number(show))) console.log(`    ${line}`);
  }
  console.log(`${total} causes of ${kinds.size} kinds`);
}
