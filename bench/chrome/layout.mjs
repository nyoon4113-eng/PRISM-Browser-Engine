// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Lays out the layout checker's pages in headless Chrome and writes the
// border box of every element with an id, so `layout-check compare` can
// hold PRISM's boxes against Chrome's.
//
//   cd bench/chrome && npm install && node layout.mjs <cases> <rects>
//
// `cases` has one page to a line (from `layout-check cases`). `rects`
// gets one line per page: "x,y,width,height" for each element with an
// id, in page order, the way getBoundingClientRect gives them. The
// window is 800 by 600, as in PRISM's check. Pages go in through
// document.write, a few hundred to one call, which is much faster than
// a page load each. Set CHROME to Chrome's path if it isn't
// /usr/bin/google-chrome.

import { readFileSync, writeFileSync } from 'node:fs';
import puppeteer from 'puppeteer-core';

const [casesFile, rectsFile] = process.argv.slice(2);
if (!casesFile || !rectsFile) {
  console.error('usage: node layout.mjs <cases> <rects>');
  process.exit(2);
}
const pages = readFileSync(casesFile, 'utf8').split('\n').filter((l) => l.length > 0);

const browser = await puppeteer.launch({
  executablePath: process.env.CHROME ?? '/usr/bin/google-chrome',
  headless: true,
  args: ['--hide-scrollbars', '--force-device-scale-factor=1'],
});
const lines = [];
try {
  const page = await browser.newPage();
  await page.setViewport({ width: 800, height: 600 });
  await page.goto('about:blank');
  for (let at = 0; at < pages.length; at += 250) {
    const batch = pages.slice(at, at + 250);
    const out = await page.evaluate((batch) => {
      const two = (n) => Math.round(n * 100) / 100;
      return batch.map((html) => {
        document.open();
        document.write(html);
        document.close();
        return [...document.querySelectorAll('[id]')]
          .map((e) => {
            const r = e.getBoundingClientRect();
            return `${two(r.x)},${two(r.y)},${two(r.width)},${two(r.height)}`;
          })
          .join(' ');
      });
    }, batch);
    lines.push(...out);
  }
  console.log(`Chrome (${await browser.version()}) laid out ${lines.length} pages`);
} finally {
  await browser.close();
}
writeFileSync(rectsFile, lines.join('\n') + '\n');
