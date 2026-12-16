// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Styles the CSS checker's pages in headless Chrome and writes what
// getComputedStyle gives for a list of properties on every element with
// an id, so `css-check compare` can hold PRISM's values against Chrome's.
//
//   cd bench/chrome && npm install && node style.mjs <cases> <styles>
//
// The first line of `cases` lists the properties; every line after it
// is one page (from `css-check cases`). `styles` gets one line per page:
// each element's values joined by "|", elements joined by tabs, in page
// order. Set CHROME to Chrome's path if it isn't /usr/bin/google-chrome.

import { readFileSync, writeFileSync } from 'node:fs';
import puppeteer from 'puppeteer-core';

const [casesFile, stylesFile] = process.argv.slice(2);
if (!casesFile || !stylesFile) {
  console.error('usage: node style.mjs <cases> <styles>');
  process.exit(2);
}
const [head, ...pages] = readFileSync(casesFile, 'utf8').split('\n').filter((l) => l.length > 0);
const props = head.split(' ');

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
    const out = await page.evaluate(
      (batch, props) =>
        batch.map((html) => {
          document.open();
          document.write(html);
          document.close();
          return [...document.querySelectorAll('[id]')]
            .map((e) => {
              const s = getComputedStyle(e);
              return props.map((p) => s.getPropertyValue(p)).join('|');
            })
            .join('\t');
        }),
      batch,
      props,
    );
    lines.push(...out);
  }
  console.log(`Chrome (${await browser.version()}) styled ${lines.length} pages`);
} finally {
  await browser.close();
}
writeFileSync(stylesFile, lines.join('\n') + '\n');
