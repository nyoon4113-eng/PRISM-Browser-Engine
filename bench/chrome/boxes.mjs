// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Lists where Chrome puts every element of each saved page in a folder,
// to compare with `prism-tier1 <page> --boxes`.
//
//   cd bench/chrome && npm install && node boxes.mjs <folder>
//
// For each <name>.html it writes <name>.chrome.txt: one `tag top height`
// line per element, in page order. Pages open at 1280x800, as in
// prism-tier1, with the network blocked and scripts off, a mouse, and
// scrollbars that take no room, so Chrome draws what PRISM draws. With TREE=1 it also writes <name>.tree.txt, which
// says more about each element, for bench/top100/causes.mjs: the line
// number of its parent (-1 for none), its display and position, and its
// id and classes. Set CHROME to Chrome's path if it isn't
// /usr/bin/google-chrome.

import { readdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import puppeteer from 'puppeteer-core';

const [folder] = process.argv.slice(2);
if (!folder) {
  console.error('usage: node boxes.mjs <folder>');
  process.exit(2);
}

// PRISM tells pages it has a mouse, as a desktop browser does. Chrome with
// no window says it has none, which turns off `@media (hover: hover)` rules.
const mouse = 'primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4';

const browser = await puppeteer.launch({
  executablePath: process.env.CHROME ?? '/usr/bin/google-chrome',
  headless: true,
  args: ['--hide-scrollbars', '--force-device-scale-factor=1', `--blink-settings=${mouse}`],
});
try {
  for (const file of readdirSync(folder).filter((f) => f.endsWith('.html')).sort()) {
    const page = await browser.newPage();
    await page.setViewport({ width: 1280, height: 800 });
    // PRISM's scrollbars take no room. `--hide-scrollbars` alone still leaves
    // room for them where a page asks for `scrollbar-gutter: stable`.
    const session = await page.createCDPSession();
    await session.send('Emulation.setDeviceMetricsOverride', {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
      scrollbarType: 'overlay',
    });
    await page.setJavaScriptEnabled(false);
    await page.setRequestInterception(true);
    let opened = false;
    page.on('request', (r) => {
      const leaves = r.isNavigationRequest() && r.frame() === page.mainFrame();
      // A page that sends itself elsewhere stays: an empty reply ends that.
      if (leaves && opened) return r.respond({ status: 204 });
      opened ||= leaves;
      return r.url().startsWith('file:') ? r.continue() : r.abort();
    });
    let boxes = '';
    let tree = '';
    try {
      await page.goto(pathToFileURL(resolve(folder, file)).href, { waitUntil: 'load', timeout: 60_000 });
      // The first layout asks for the page's web fonts, and the text in them
      // takes its fallback font once the blocked requests have failed.
      // Measuring before that gave now one answer, now another (Snapchat).
      await page.evaluate(async () => {
        document.documentElement.getBoundingClientRect();
        await Promise.race([document.fonts.ready, new Promise((r) => setTimeout(r, 5000))]);
      });
      boxes = await page.evaluate(() =>
        [...document.querySelectorAll('*')]
          .map((e) => {
            const r = e.getBoundingClientRect();
            return `${e.localName} ${Math.round(r.top + scrollY)} ${Math.round(r.height)}`;
          })
          .join('\n'),
      );
      if (process.env.TREE) {
        tree = await page.evaluate(() => {
          const all = [...document.querySelectorAll('*')];
          const line = new Map(all.map((e, i) => [e, i]));
          return all
            .map((e) => {
              const s = getComputedStyle(e);
              const name = [e.id && `#${e.id}`, ...[...e.classList].map((c) => `.${c}`)].join('');
              return `${line.get(e.parentElement) ?? -1} ${s.display.replace(/ /g, '-')} ${s.position} ${name}`;
            })
            .join('\n');
        });
      }
    } catch (e) {
      console.error(`${file}: ${e.message}`);
    }
    writeFileSync(join(folder, file.replace(/\.html$/, '.chrome.txt')), boxes + '\n');
    if (process.env.TREE) writeFileSync(join(folder, file.replace(/\.html$/, '.tree.txt')), tree + '\n');
    await page.close();
  }
} finally {
  await browser.close();
}
