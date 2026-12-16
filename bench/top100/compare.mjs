// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Compares where PRISM and Chrome put each element of each saved page.
//
//   node bench/top100/compare.mjs <folder>
//
// Reads <name>.prism.txt and <name>.chrome.txt (one `tag top height` line
// per element, in page order) for every page. An element agrees when its
// top and its height are each within 2 pixels of Chrome's; elements that
// neither browser shows (no height in either) are left out. A page
// matches Chrome when at least 90% of its elements agree. A page that
// shows nothing in either browser (its content waits for scripts) counts
// as not matching, since it tells us nothing.
//
// Prints a line per page, worst first, and adds `top100.match` (pages
// that match) and `top100.pages` to the file PRISM_SCORES names, if set.

import { appendFileSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

export const NEAR = 2;
export const PAGE_SHARE = 0.9;

const read = (file) =>
  readFileSync(file, 'utf8')
    .split('\n')
    .filter(Boolean)
    .map((line) => {
      const [tag, top, height] = line.split(' ');
      return { tag, top: Number(top), height: Number(height) };
    });

/// How many of the elements either browser shows agree, and how many
/// there are. Elements are paired in page order; where the two lists part
/// (a tag differs), PRISM's list skips ahead to the next element with
/// Chrome's tag, and anything left unpaired disagrees.
export function agree(prism, chrome) {
  let [i, j, good, all] = [0, 0, 0, 0];
  while (j < chrome.length) {
    const c = chrome[j];
    let k = i;
    while (k < prism.length && k < i + 50 && prism[k].tag !== c.tag) k++;
    const p = k < prism.length && prism[k].tag === c.tag ? prism[k] : null;
    if (p) i = k + 1;
    j++;
    if (c.height === 0 && (!p || p.height === 0)) continue;
    all++;
    if (p && Math.abs(p.top - c.top) <= NEAR && Math.abs(p.height - c.height) <= NEAR) good++;
  }
  return [good, all];
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const [folder] = process.argv.slice(2);
  const pages = readdirSync(folder)
    .filter((f) => f.endsWith('.chrome.txt'))
    .map((f) => {
      const name = f.replace(/\.chrome\.txt$/, '');
      const [good, all] = agree(read(join(folder, `${name}.prism.txt`)), read(join(folder, f)));
      return { name, share: all ? good / all : 0, good, all };
    })
    .sort((a, b) => a.share - b.share);
  for (const p of pages) {
    const mark = p.share >= PAGE_SHARE ? 'match' : 'differs';
    console.log(`${(p.share * 100).toFixed(1).padStart(5)}%  ${p.good}/${p.all}  ${mark}  ${p.name}`);
  }
  const match = pages.filter((p) => p.share >= PAGE_SHARE).length;
  console.log(`${match} of ${pages.length} pages match Chrome`);
  if (process.env.PRISM_SCORES) {
    appendFileSync(process.env.PRISM_SCORES, `top100.match ${match}\ntop100.pages ${pages.length}\n`);
  }
}
