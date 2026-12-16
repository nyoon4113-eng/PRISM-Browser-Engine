// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Times how long headless Chrome takes to work out the styles and layout
// of a saved page from scratch, to compare with PRISM's style and layout
// stages.
//
//   cd bench/chrome && npm install && node time.mjs <page.html> [runs]
//
// The page is opened at 1280x800 with the network blocked (only file://
// loads) and the page's own scripts off. Each run hides <body>
// (display: none), makes Chrome lay that out, then shows it again and
// times the forced layout: Chrome has to restyle and lay out the whole
// body again, as PRISM does. The fastest run is printed and, if
// PRISM_SCORES names a file, added to it as `chrome.style_layout_ms`,
// with the page's height as `chrome.page.height`. Set CHROME to Chrome's
// path if it isn't /usr/bin/google-chrome.

import { appendFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import puppeteer from 'puppeteer-core';

const [file, runsArg] = process.argv.slice(2);
if (!file) {
  console.error('usage: node time.mjs <page.html> [runs]');
  process.exit(2);
}
const runs = Number(runsArg ?? 20);

const browser = await puppeteer.launch({
  executablePath: process.env.CHROME ?? '/usr/bin/google-chrome',
  headless: true,
  args: ['--hide-scrollbars', '--force-device-scale-factor=1'],
});
try {
  const page = await browser.newPage();
  await page.setViewport({ width: 1280, height: 800 });
  await page.setJavaScriptEnabled(false);
  await page.setRequestInterception(true);
  page.on('request', (r) => (r.url().startsWith('file:') ? r.continue() : r.abort()));
  await page.goto(pathToFileURL(resolve(file)).href, { waitUntil: 'load' });

  // Runs in the page through DevTools, which works with page scripts off.
  const { times, height, boxes } = await page.evaluate((runs) => {
    const body = document.body;
    const times = [];
    for (let i = 0; i < runs; i++) {
      body.style.display = 'none';
      void body.offsetHeight;
      const started = performance.now();
      body.style.display = '';
      void body.offsetHeight;
      times.push(performance.now() - started);
    }
    // One `tag top height` line per element, as `prism-tier1 --boxes`.
    const boxes = [...document.querySelectorAll('*')]
      .map((e) => {
        const r = e.getBoundingClientRect();
        return `${e.localName} ${Math.round(r.top + scrollY)} ${Math.round(r.height)}`;
      })
      .join('\n');
    return { times, height: document.documentElement.scrollHeight, boxes };
  }, runs);
  if (process.env.BOXES) writeFileSync(process.env.BOXES, boxes + '\n');

  times.sort((a, b) => a - b);
  const best = times[0];
  const median = times[Math.floor(times.length / 2)];
  const version = await browser.version();
  console.log(`Chrome (${version}) style + layout of ${file}, ${runs} runs`);
  console.log(`fastest  ${best.toFixed(2)} ms`);
  console.log(`median   ${median.toFixed(2)} ms`);
  console.log(`page     ${height} px tall at 1280 px wide`);
  if (process.env.PRISM_SCORES) {
    appendFileSync(
      process.env.PRISM_SCORES,
      `chrome.style_layout_ms ${best.toFixed(3)}\nchrome.page.height ${height}\n`,
    );
  }
} finally {
  await browser.close();
}
