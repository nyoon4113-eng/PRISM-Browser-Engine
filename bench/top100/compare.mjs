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
// Prints a line per page, worst first, with the share of elements whose
// height alone agrees: one wrong height near the top moves all that is
// below it, so this shows how much of a page is right in itself. Adds `top100.match` (pages
// that match) and `top100.pages` to the file PRISM_SCORES names, if set.

import { appendFileSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

export const NEAR = 2;
export const PAGE_SHARE = 0.9;

export const read = (file) =>
  readFileSync(file, 'utf8')
    .split('\n')
    .filter(Boolean)
    .map((line) => {
      const [tag, top, height] = line.split(' ');
      return { tag, top: Number(top), height: Number(height) };
    });

/// PRISM's element for each of Chrome's, or null. Elements are paired in
/// page order; where the two lists part (a tag differs), PRISM's list
/// skips ahead to the next element with Chrome's tag.
export function pair(prism, chrome) {
  let i = 0;
  return chrome.map((c) => {
    let k = i;
    while (k < prism.length && k < i + 50 && prism[k].tag !== c.tag) k++;
    if (prism[k]?.tag !== c.tag) return null;
    i = k + 1;
    return prism[k];
  });
}

/// How many of the elements either browser shows agree, how many there
/// are, and how many have the right height, wherever they are. An element
/// PRISM has no pair for disagrees.
export function agree(prism, chrome) {
  const pairs = pair(prism, chrome);
  let [good, all, heights] = [0, 0, 0];
  chrome.forEach((c, j) => {
    const p = pairs[j];
    if (c.height === 0 && (!p || p.height === 0)) return;
    all++;
    if (!p || Math.abs(p.height - c.height) > NEAR) return;
    heights++;
    if (Math.abs(p.top - c.top) <= NEAR) good++;
  });
  return [good, all, heights];
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const [folder] = process.argv.slice(2);
  const pages = readdirSync(folder)
    .filter((f) => f.endsWith('.chrome.txt'))
    .map((f) => {
      const name = f.replace(/\.chrome\.txt$/, '');
      const [good, all, heights] = agree(read(join(folder, `${name}.prism.txt`)), read(join(folder, f)));
      return { name, share: all ? good / all : 0, tall: all ? heights / all : 0, good, all };
    })
    .sort((a, b) => a.share - b.share);
  for (const p of pages) {
    const mark = p.share >= PAGE_SHARE ? 'match' : 'differs';
    console.log(`${(p.share * 100).toFixed(1).padStart(5)}%  ${p.good}/${p.all}  ${mark}  ${p.name}  (heights ${(p.tall * 100).toFixed(1)}%)`);
  }
  const match = pages.filter((p) => p.share >= PAGE_SHARE).length;
  console.log(`${match} of ${pages.length} pages match Chrome`);
  const tall = pages.filter((p) => p.tall >= PAGE_SHARE).length;
  console.log(`${tall} pages would match if every element were in its right place`);
  if (process.env.PRISM_SCORES) {
    appendFileSync(process.env.PRISM_SCORES, `top100.match ${match}\ntop100.pages ${pages.length}\n`);
  }
}
