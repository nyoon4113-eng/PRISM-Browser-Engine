// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The render benchmark: draws each saved page in bench/pages with PRISM
// (prism-viewer --headless) and with headless Chrome at the same size,
// compares the two pictures and the two browsers' times, and prints a
// table in Markdown.
//
//   node bench/render/bench.mjs [--viewer target/release/prism-viewer]
//     [--pages bench/pages] [--out render-out] [--runs 5]
//     [--baseline bench/render/baseline.json] [--save-baseline] [--print-pictures]
//
// Chrome is found through $CHROME, or as google-chrome. It loads nothing
// from the network, so both browsers draw the pages without images or
// web fonts. Needs Node 22 (for its built-in WebSocket) and no packages.
//
// How the pictures are compared (see compare() in pictures.mjs): the
// page's score is its content match, the share of the 8x8 squares showing
// something in either browser that look the same in both. Blank areas,
// which match for free, don't count; text a pixel or two off still does.
// The pixel and square matches over the whole picture are shown beside it.
//
// How the times are compared. PRISM's time is its first full frame: the
// page's bytes parsed, styled, laid out, painted and drawn on the GPU.
// Chrome's is from the page's bytes being read (responseEnd) to the
// frame after its load event, read inside the page; its own stage times
// come from the DevTools protocol's performance counters. Both are the
// middle of --runs runs after a warm-up run, in an already running browser.
//
// The 1-10 score: 10 x (0.6 x the average content match + 0.4 x the speed
// share), where the speed share is Chrome's time over PRISM's, as a
// geometric mean over the pages, capped at 1 (as fast as Chrome or
// faster).

import { spawn, execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, readdirSync, writeFileSync, mkdtempSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, basename } from 'node:path';
import { compare, readPng, writePng } from './pictures.mjs';

const W = 1280;
const H = 800;

// ---- command line ----
const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : fallback;
};
const flag = (name) => args.includes(name);
const VIEWER = resolve(opt('--viewer', 'target/release/prism-viewer'));
const PAGES = resolve(opt('--pages', 'bench/pages'));
const OUT = resolve(opt('--out', 'render-out'));
const RUNS = Number(opt('--runs', '5'));
const BASELINE = resolve(opt('--baseline', 'bench/render/baseline.json'));
mkdirSync(OUT, { recursive: true });

// Both pictures side by side at half size, for looking at.
function sideBySide(ours, theirs) {
  const w = W / 2, h = H / 2;
  const out = Buffer.alloc(w * 2 * h * 4);
  for (const [k, img] of [ours, theirs].entries()) {
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < w; x++) {
        for (let c = 0; c < 4; c++) {
          let s = 0;
          for (const [dx, dy] of [[0, 0], [1, 0], [0, 1], [1, 1]]) {
            s += img[((2 * y + dy) * W + 2 * x + dx) * 4 + c];
          }
          out[(y * w * 2 + k * w + x) * 4 + c] = s >> 2;
        }
      }
    }
  }
  return writePng(w * 2, h, out);
}

// ---- Chrome, through the DevTools protocol ----
async function chrome() {
  const exe = process.env.CHROME || 'google-chrome';
  const profile = mkdtempSync(join(tmpdir(), 'prism-chrome-'));
  const proc = spawn(exe, [
    '--headless=new',
    '--disable-gpu',
    '--hide-scrollbars',
    '--force-device-scale-factor=1',
    `--window-size=${W},${H}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-extensions',
    // Draw frames as soon as they are ready, not on a 60 Hz clock, so
    // Chrome's time is its work and not time spent waiting for a tick.
    '--disable-frame-rate-limit',
    '--disable-gpu-vsync',
    '--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE localhost',
    `--user-data-dir=${profile}`,
    '--remote-debugging-port=0',
    'about:blank',
  ]);
  const url = await new Promise((ok, fail) => {
    let err = '';
    proc.stderr.on('data', (d) => {
      err += d;
      const m = err.match(/DevTools listening on (ws:\S+)/);
      if (m) ok(m[1]);
    });
    proc.on('exit', () => fail(new Error(`Chrome stopped: ${err}`)));
  });
  const ws = new WebSocket(url);
  await new Promise((ok) => ws.addEventListener('open', ok));
  let id = 0;
  const waiting = new Map();
  const listeners = [];
  ws.addEventListener('message', (e) => {
    const msg = JSON.parse(e.data);
    if (msg.id && waiting.has(msg.id)) {
      const { ok, fail } = waiting.get(msg.id);
      waiting.delete(msg.id);
      msg.error ? fail(new Error(JSON.stringify(msg.error))) : ok(msg.result);
    } else if (msg.method) {
      for (const l of [...listeners]) l(msg);
    }
  });
  const send = (method, params = {}, sessionId) =>
    new Promise((ok, fail) => {
      waiting.set(++id, { ok, fail });
      ws.send(JSON.stringify({ id, method, params, sessionId }));
    });
  const once = (method, sessionId) =>
    new Promise((ok) => {
      const l = (msg) => {
        if (msg.method === method && msg.sessionId === sessionId) {
          listeners.splice(listeners.indexOf(l), 1);
          ok(msg.params);
        }
      };
      listeners.push(l);
    });
  const version = await send('Browser.getVersion');
  return {
    version: version.product,
    async page() {
      const { targetId } = await send('Target.createTarget', { url: 'about:blank' });
      const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
      const s = (m, p) => send(m, p, sessionId);
      await s('Page.enable');
      await s('Performance.enable', { timeDomain: 'timeTicks' });
      await s('Emulation.setDeviceMetricsOverride', {
        width: W,
        height: H,
        deviceScaleFactor: 1,
        mobile: false,
      });
      return {
        async load(url) {
          const metrics = async () =>
            Object.fromEntries((await s('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
                    const loaded = once('Page.loadEventFired', sessionId);
          await s('Page.navigate', { url });
          await loaded;
          const { result } = await s('Runtime.evaluate', {
            awaitPromise: true,
            returnByValue: true,
            expression: `new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => {
              const nav = performance.getEntriesByType('navigation')[0];
              const fcp = performance.getEntriesByName('first-contentful-paint')[0];
              done({ frame: performance.now(), fcp: fcp ? fcp.startTime : null,
                     read: nav.responseEnd, load: nav.loadEventEnd });
            })))`,
          });
          // The counters start again with each new page.
          const after = await metrics();
          const d = (k) => (after[k] || 0) * 1000;
          const v = result.value;
          return {
            ...v,
            // From the page's bytes being read to its first full frame:
            // the same span PRISM's time covers.
            work: v.frame - v.read,
            style: d('RecalcStyleDuration'),
            layout: d('LayoutDuration'),
            script: d('ScriptDuration'),
            task: d('TaskDuration'),
          };
        },
        async screenshot() {
          const { data } = await s('Page.captureScreenshot', { format: 'png' });
          return readPng(Buffer.from(data, 'base64')).pixels;
        },
        close: () => send('Target.closeTarget', { targetId }),
      };
    },
    close() {
      ws.close();
      proc.kill();
    },
  };
}

const median = (v) => [...v].sort((a, b) => a - b)[Math.floor(v.length / 2)];
const f1 = (n) => (n == null ? '-' : n.toFixed(1));
const pct = (n) => `${(n * 100).toFixed(1)}%`;

// ---- the benchmark ----
const browser = await chrome();
const names = readdirSync(PAGES).filter((f) => f.endsWith('.html')).sort();
const rows = [];
for (const file of names) {
  const name = basename(file, '.html');
  const path = join(PAGES, file);
  // Chrome: a warm-up load, then the timed ones, then the picture.
  const tab = await browser.page();
  const url = `file://${path}`;
  await tab.load(url);
  const runs = [];
  for (let i = 0; i < RUNS; i++) runs.push(await tab.load(url));
  const theirs = await tab.screenshot();
  await tab.close();
  const c = Object.fromEntries(
    ['frame', 'work', 'fcp', 'style', 'layout', 'script', 'task'].map((k) => [
      k,
      runs[0][k] == null ? null : median(runs.map((r) => r[k])),
    ]),
  );
  // PRISM.
  const shot = join(OUT, `${name}.rgba`);
  let p;
  try {
    const line = execFileSync(VIEWER, ['--headless', path, shot, '--size', `${W}x${H}`, '--runs', `${RUNS}`], {
      encoding: 'utf8',
      timeout: 600_000,
    });
    p = JSON.parse(line.trim().split('\n').pop());
  } catch (e) {
    console.error(`${name}: PRISM failed: ${e.message}`);
    rows.push({ name, failed: true, chrome: c });
    continue;
  }
  const ours = existsSync(shot) ? readFileSync(shot) : Buffer.alloc(W * H * 4, 255);
  const score = compare(ours, theirs, W, H);
  const pic = sideBySide(ours, theirs);
  writeFileSync(join(OUT, `${name}.png`), pic);
  if (flag('--print-pictures')) {
    // In short numbered lines, so nothing printed meanwhile breaks them.
    const b64 = pic.toString('base64');
    for (let i = 0; i * 4000 < b64.length; i++) console.log(`PIC ${name} ${i} ${b64.slice(i * 4000, (i + 1) * 4000)}`);
  }
  rows.push({ name, kb: p.bytes / 1024, nodes: p.nodes, prism: p, chrome: c, score });
  console.error(`${name}: content ${pct(score.content)}, PRISM ${f1(p.total)} ms, Chrome ${f1(c.work)} ms`);
}
browser.close();

// ---- the report ----
const ok = rows.filter((r) => !r.failed);
const avg = (f) => ok.reduce((s, r) => s + f(r), 0) / Math.max(ok.length, 1);
const geo = (f) => Math.exp(ok.reduce((s, r) => s + Math.log(f(r)), 0) / Math.max(ok.length, 1));
const contentAvg = rows.reduce((s, r) => s + (r.failed ? 0 : r.score.content), 0) / Math.max(rows.length, 1);
const speed = geo((r) => r.chrome.work / r.prism.total);
const overall = 10 * (0.6 * contentAvg + 0.4 * Math.min(1, speed));
const gpu = ok[0]?.prism.gpu ?? 'unknown';
let md = `Chrome: ${browser.version}. PRISM drew on: ${gpu}. ${W}x${H}, median of ${RUNS} runs.\n\n`;
md += '| Page | KB | Nodes | Content match | Pixel match | Square match | PRISM ms | Chrome ms | Chrome / PRISM |\n';
md += '|---|--:|--:|--:|--:|--:|--:|--:|--:|\n';
for (const r of rows) {
  if (r.failed) {
    md += `| ${r.name} | | | failed | | | | ${f1(r.chrome.work)} | |\n`;
    continue;
  }
  md += `| ${r.name} | ${r.kb.toFixed(0)} | ${r.nodes} | ${pct(r.score.content)} | ${pct(r.score.pixels)} | ${pct(r.score.squares)} | ${f1(r.prism.total)} | ${f1(r.chrome.work)} | ${(r.chrome.work / r.prism.total).toFixed(2)}x |\n`;
}
md += `\nAverage content match ${pct(contentAvg)}; speed share (Chrome / PRISM, geometric mean) ${speed.toFixed(2)}x; score ${overall.toFixed(1)} / 10.\n\n`;
md += 'Stages in ms (PRISM: parse, style, layout, paint, raster | Chrome: style, layout, script, all tasks, then from navigation start: first contentful paint and the first full frame):\n\n';
md += '| Page | P parse | P style | P layout | P paint | P raster | C style | C layout | C script | C tasks | C FCP | C frame |\n';
md += '|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|\n';
for (const r of ok) {
  const p = r.prism, c = r.chrome;
  md += `| ${r.name} | ${f1(p.parse)} | ${f1(p.style)} | ${f1(p.layout)} | ${f1(p.paint)} | ${f1(p.raster)} | ${f1(c.style)} | ${f1(c.layout)} | ${f1(c.script)} | ${f1(c.task)} | ${f1(c.fcp)} | ${f1(c.frame)} |\n`;
}
console.log(md);
writeFileSync(join(OUT, 'report.md'), md);
const now = Object.fromEntries(
  rows.map((r) => [r.name, r.failed ? { content: 0, ms: null } : { content: +r.score.content.toFixed(4), ms: +r.prism.total.toFixed(2) }]),
);
const result = { score: +overall.toFixed(2), speed: +speed.toFixed(3), pages: now };
writeFileSync(join(OUT, 'scores.json'), JSON.stringify(result, null, 2));
console.log(`SCORES ${JSON.stringify(result)}`);
if (process.env.GITHUB_STEP_SUMMARY) writeFileSync(process.env.GITHUB_STEP_SUMMARY, `## Render benchmark\n\n${md}`, { flag: 'a' });

// ---- the gate: the scores never go down ----
if (flag('--save-baseline')) {
  writeFileSync(BASELINE, `${JSON.stringify({ speed: result.speed, pages: now }, null, 2)}\n`);
} else if (existsSync(BASELINE)) {
  const base = JSON.parse(readFileSync(BASELINE, 'utf8'));
  const worse = [];
  for (const [name, b] of Object.entries(base.pages)) {
    const n = now[name];
    if (!n) worse.push(`${name}: missing`);
    else if (n.content < b.content - 0.005) worse.push(`${name}: content match ${pct(b.content)} -> ${pct(n.content)}`);
  }
  // One page's time on a shared CI machine wanders by half, so the gate is
  // the speed share over all pages, which both browsers share the machine
  // for, and only a clear drop fails.
  if (base.speed && speed < base.speed * 0.75) worse.push(`speed share ${base.speed}x -> ${speed.toFixed(2)}x`);
  if (worse.length) {
    console.error(`The render benchmark got worse:\n  ${worse.join('\n  ')}`);
    process.exit(1);
  }
}
