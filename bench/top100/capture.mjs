// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Saves the home pages of the 100 most visited websites, for the check
// that compares PRISM's layout with Chrome's on real pages.
//
//   node bench/top100/capture.mjs <tranco.csv> <out-folder>
//
// The sites come from the Tranco list (https://tranco-list.eu), which
// ranks sites by visits across several sources. It also lists domains
// that serve no page (APIs, CDNs, ad servers); those are passed over, and
// the next site down the list takes their place. Each page is saved as
// the render benchmark saves its pages (bench/render/capture.mjs): scripts
// taken out, stylesheets copied in. A page that shows almost nothing
// without its scripts is passed over too, as is any adult site.
//
// Writes <out-folder>/<rank>-<domain>.html.gz for each page (gzipped to
// keep the repository small; gunzip them before use) and
// <out-folder>/sites.txt, which says what was saved or passed over and why.

import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { capture } from '../render/capture.mjs';

const WANT = 100;
/// Fewer elements than this in <body> without scripts: an app shell.
const MIN_ELEMENTS = 50;
const ADULT = /porn|xxx|xvideos|xhamster|xnxx|onlyfans|chaturbate|stripchat|sex|cam4|livejasmin|bongacams/i;

const [list, out] = process.argv.slice(2);
if (!list || !out) {
  console.error('usage: node capture.mjs <tranco.csv> <out-folder>');
  process.exit(2);
}
mkdirSync(out, { recursive: true });

const rows = readFileSync(list, 'utf8')
  .split('\n')
  .map((line) => line.trim().split(','))
  .filter(([rank, domain]) => rank && domain)
  .slice(0, 1000);

// How many elements a saved page's body holds.
const elements = (html) => {
  const at = html.search(/<body\b/i);
  return at < 0 ? 0 : (html.slice(at).match(/<[a-z][a-z0-9-]*\b/gi) ?? []).length;
};

// Saves one site's home page, or says why it was passed over.
async function save(rank, domain) {
  if (ADULT.test(domain)) return { rank, domain, why: 'adult site' };
  let why = '';
  for (const url of [`https://${domain}/`, `https://www.${domain}/`]) {
    try {
      const html = await capture(url);
      if (elements(html) < MIN_ELEMENTS) return { rank, domain, why: 'shows almost nothing without scripts' };
      return { rank, domain, html };
    } catch (e) {
      why = e.message;
    }
  }
  return { rank, domain, why };
}

// Ten sites at a time, in rank order, until 100 pages are saved.
const done = [];
for (let at = 0; at < rows.length && done.filter((d) => d.html).length < WANT; at += 10) {
  done.push(...(await Promise.all(rows.slice(at, at + 10).map(([r, d]) => save(r, d)))));
  console.log(`tried ${done.length} sites, saved ${done.filter((d) => d.html).length}`);
}

const log = [`# Saved ${new Date().toISOString().slice(0, 10)} from the Tranco list, gzipped.`];
let saved = 0;
for (const { rank, domain, html, why } of done) {
  if (saved === WANT) break;
  if (!html) {
    log.push(`${rank} ${domain} passed over: ${why}`);
    continue;
  }
  const name = `${rank.padStart(3, '0')}-${domain.replace(/[^a-z0-9.-]/gi, '_')}.html.gz`;
  writeFileSync(join(out, name), gzipSync(html, { level: 9 }));
  log.push(`${rank} ${domain} saved as ${name} (${(html.length / 1024).toFixed(0)} KB)`);
  saved++;
}
writeFileSync(join(out, 'sites.txt'), log.join('\n') + '\n');
console.log(log.join('\n'));
console.log(`saved ${saved} pages`);
