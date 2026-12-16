// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Saves real web pages as single files for the render benchmark: the HTML
// with every stylesheet copied into a <style> element, and the scripts
// taken out (PRISM runs no scripts yet, and Chrome should draw the same
// page PRISM does). Images and fonts stay as links; the benchmark loads
// no network, so both browsers draw without them.
//
//   node bench/render/capture.mjs <out-folder>
//
// Each page is saved as <name>.html. Needs Node 18 or newer (for fetch).

import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export const PAGES = [
  ['wikipedia', 'https://en.wikipedia.org/wiki/Web_browser'],
  ['hacker-news', 'https://news.ycombinator.com/'],
  ['bbc-news', 'https://www.bbc.com/news'],
  ['mdn', 'https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Elements/div'],
  ['rust-book', 'https://doc.rust-lang.org/book/ch01-00-getting-started.html'],
  ['rust-blog', 'https://blog.rust-lang.org/'],
  ['books-shop', 'https://books.toscrape.com/'],
  ['github', 'https://github.com/rust-lang/rust'],
  ['python-org', 'https://www.python.org/'],
  ['lobsters', 'https://lobste.rs/'],
];

const AGENT =
  'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36';

async function get(url) {
  const res = await fetch(url, {
    headers: { 'user-agent': AGENT, accept: '*/*' },
    signal: AbortSignal.timeout(20_000),
  });
  if (!res.ok) throw new Error(`${url}: HTTP ${res.status}`);
  return { text: await res.text(), url: res.url, type: res.headers.get('content-type') ?? '' };
}

const attr = (tag, name) => {
  const m = tag.match(new RegExp(`\\s${name}\\s*=\\s*("([^"]*)"|'([^']*)'|([^\\s>]+))`, 'i'));
  return m ? (m[2] ?? m[3] ?? m[4]).replaceAll('&amp;', '&') : null;
};

// Makes the url(...) links in a stylesheet absolute, so they still name
// the right files once the sheet is moved into the page.
const absolute = (css, base) =>
  css.replace(/url\(\s*(['"]?)([^'")]+)\1\s*\)/gi, (all, q, link) => {
    if (/^(data:|#)/i.test(link)) return all;
    try {
      return `url(${q}${new URL(link, base)}${q})`;
    } catch {
      return all;
    }
  });

// A stylesheet with its @import rules replaced by the sheets they name.
async function sheet(url, depth = 0) {
  const { text, url: at } = await get(url);
  let css = absolute(text, at);
  if (depth > 2) return css;
  const imports = [...css.matchAll(/@import\s+(?:url\()?\s*['"]?([^'")\s;]+)['"]?\s*\)?([^;]*);/gi)];
  for (const [rule, link, media] of imports) {
    let inner = '';
    try {
      inner = await sheet(new URL(link, at).href, depth + 1);
    } catch (e) {
      console.error(`  skipped ${link}: ${e.message}`);
    }
    css = css.replace(rule, media.trim() ? `@media ${media.trim()}{${inner}}` : inner);
  }
  return css;
}

export async function capture(url) {
  const { text, url: at, type } = await get(url);
  if (!/html/i.test(type)) throw new Error(`${url}: not a web page (${type})`);
  let html = text
    .replace(/<script\b[^>]*>[\s\S]*?<\/script\s*>/gi, '')
    .replace(/<script\b[^>]*\/>/gi, '')
    .replace(/<meta[^>]+http-equiv\s*=\s*["']?content-security-policy[^>]*>/gi, '')
    .replace(/<link[^>]+rel\s*=\s*["']?(preload|modulepreload|prefetch|preconnect|dns-prefetch)[^>]*>/gi, '');
  const links = [...html.matchAll(/<link\b[^>]*>/gi)].map((m) => m[0]);
  for (const tag of links) {
    const rel = (attr(tag, 'rel') || '').toLowerCase().split(/\s+/);
    if (!rel.includes('stylesheet') || rel.includes('alternate')) continue;
    const href = attr(tag, 'href');
    if (!href) continue;
    let css = '';
    try {
      css = await sheet(new URL(href, at).href);
    } catch (e) {
      console.error(`  skipped ${href}: ${e.message}`);
    }
    const media = attr(tag, 'media');
    if (media && media !== 'all') css = `@media ${media}{${css}}`;
    html = html.replace(tag, () => `<style>${css.replaceAll('</style', '<\\/style')}</style>`);
  }
  // Inline <style> elements may @import or use relative links too.
  html = html.replace(/(<style\b[^>]*>)([\s\S]*?)(<\/style>)/gi, (all, open, css, close) =>
    open + absolute(css, at) + close,
  );
  return `<!-- Saved from ${at} on ${new Date().toISOString().slice(0, 10)} for PRISM's render benchmark. -->\n${html}`;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const out = process.argv[2] || 'pages';
  mkdirSync(out, { recursive: true });
  for (const [name, url] of PAGES) {
    try {
      const html = await capture(url);
      writeFileSync(join(out, `${name}.html`), html);
      console.log(`${name}: ${(html.length / 1024).toFixed(0)} KB from ${url}`);
    } catch (e) {
      console.log(`${name}: FAILED ${e.message}`);
    }
  }
}
