// Temporary bug hunt, not for merging. Draws every saved page at many
// sizes and many broken copies of each page with a viewer built with
// overflow checks and debug assertions, and lists every crash, hang and
// difference between two runs of the same page.
import { spawnSync } from 'node:child_process';
import { readdirSync, readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

const viewer = process.argv[2];
const pages = 'bench/pages';
const out = '/tmp/hunt';
mkdirSync(out, { recursive: true });
let bad = 0;

function draw(path, size, label) {
  const shot = join(out, 'shot.rgba');
  const r = spawnSync(viewer, ['--headless', path, shot, '--size', size, '--runs', '1'], {
    timeout: 60000,
    encoding: 'utf8',
  });
  if (r.status !== 0) {
    bad++;
    const why = r.error ? String(r.error) : `exit ${r.status} ${r.signal ?? ''}`;
    console.log(`FAIL ${label} ${size}: ${why}\n${(r.stderr || '').split('\n').slice(-12).join('\n')}`);
    return null;
  }
  return readFileSync(shot);
}

// A small random number generator, so each run breaks pages the same way.
let seed = 12345;
const rand = (n) => {
  seed = (seed * 1103515245 + 12345) & 0x7fffffff;
  return seed % n;
};

const tricky = [
  '<div>'.repeat(3000),
  '</div></span></table></svg>',
  '<style>*{float:left}</style>',
  '<style>*{position:absolute;transform:scale(1e30) rotate(1e9deg)}</style>',
  '<style>*{width:1e38px;height:-1e38px;margin:1e30px;padding:calc(1/0*1px)}</style>',
  '<style>*{font-size:0;line-height:1e30}</style>',
  '<style>*{font-size:1e20px;letter-spacing:-1e20px;word-spacing:1e30px}</style>',
  '<style>*{display:grid;grid-template-columns:repeat(9999,1fr);grid-row:1/99999}</style>',
  '<style>*{display:flex;flex:1e30 1e30 0;gap:1e30px;order:-2147483648}</style>',
  '<style>*{display:table-cell;border:1e30px solid red;border-radius:1e30px}</style>',
  '<style>*{display:list-item;counter-increment:x 2147483647;content:counter(x)}</style>',
  '<style>*{box-shadow:0 0 1e30px 1e30px red;filter:blur(1e30px);opacity:-5}</style>',
  '<style>*{background:repeating-linear-gradient(red 0 0, blue 0 0);background-size:0 0}</style>',
  '<style>*{background:url("data:image/svg+xml,<svg xmlns=\'http://www.w3.org/2000/svg\' width=\'1e30\' height=\'0\'/>") 0 0/1px 1px}</style>',
  '<style>*{columns:9999;column-gap:-1px;white-space:pre;tab-size:1e30}</style>',
  '<style>:root{--a:var(--b);--b:var(--a)} *{color:var(--a);width:var(--a,calc(var(--a)*2))}</style>',
  '<style>@layer a{@layer b{@layer c{*{color:red}}}} @supports (x:y){*{}} @media (min-width:0){*{}}</style>',
  '<style>*{animation:a 1s infinite} @keyframes a{from{opacity:0}to{opacity:1}}</style>',
  '<img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==" width="0" height="1e30">',
  '<img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB">',
  '<img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7">',
  '<svg viewBox="0 0 0 0" width="-5"><path d="M1e30 1e30 L-1e30 0 A1e30 1e30 0 1 1 0 0 Z"/><circle r="1e30"/></svg>',
  '<table><tr><td colspan="99999" rowspan="0">x</td></tr></table>',
  '<table>' + '<tr><td>a<td>b'.repeat(500) + '</table>',
  '<pre>' + 'x'.repeat(200000) + '</pre>',
  '<p>' + '\u{1F600}‍́‮￿\u0000'.repeat(500) + '</p>',
  '<template shadowrootmode="open"><slot></slot><style>:host{display:contents}</style></template>',
  '<details open><summary>x</summary><details><summary></summary></details></details>',
  '<input type="text" placeholder="' + 'p'.repeat(5000) + '"><select><option>' + 'o'.repeat(3000) + '</select><textarea rows="1e9"></textarea>',
  '<ol start="-2147483648" reversed><li value="2147483647">a<li>b</ol>',
  '&#x110000;&#0;&#xD800;&notarealentity;&amp',
  '<div style="position:sticky;top:-1e30px;z-index:2147483647">s</div><div style="position:fixed;inset:0;overflow:scroll">f</div>',
  '<div style="mask:url(data:x) 0 0/0 0 repeat-x, linear-gradient(red,blue)">m</div>',
];

function mutate(src) {
  const n = src.length;
  const a = rand(n), b = Math.min(n, a + rand(4000));
  switch (rand(5)) {
    case 0: return src.slice(0, a); // cut short
    case 1: return src.slice(0, a) + src.slice(b); // a piece missing
    case 2: return src.slice(0, b) + src.slice(a, b).repeat(1 + rand(8)) + src.slice(b); // a piece repeated
    case 3: return src.slice(0, a) + tricky[rand(tricky.length)] + src.slice(a); // a nasty piece
    default: { // bytes flipped
      const c = [...src.slice(a, b)].map((ch) => (rand(20) ? ch : String.fromCharCode(rand(128)))).join('');
      return src.slice(0, a) + c + src.slice(b);
    }
  }
}

const names = readdirSync(pages).filter((f) => f.endsWith('.html')).sort();
const sizes = ['390x844', '800x600', '1280x800', '1920x1080', '1280x6000', '1x1', '4000x300'];
for (const name of names) {
  const path = join(pages, name);
  for (const size of sizes) draw(path, size, name);
  const one = draw(path, '1280x800', name);
  const two = draw(path, '1280x800', name);
  if (one && two && !one.equals(two)) {
    bad++;
    let diff = 0;
    for (let i = 0; i < one.length; i += 4) if (one.readUInt32LE(i) !== two.readUInt32LE(i)) diff++;
    console.log(`DIFFERS ${name}: two runs differ in ${diff} pixels`);
  }
  const src = readFileSync(path, 'utf8');
  for (let i = 0; i < 25; i++) {
    const m = join(out, `${name}.${i}.html`);
    writeFileSync(m, mutate(src));
    draw(m, '1280x800', `${name} copy ${i}`);
  }
  // Every tricky piece once, on its own and inside the page.
  console.log(`done ${name}`);
}
tricky.forEach((t, i) => {
  const m = join(out, `tricky.${i}.html`);
  writeFileSync(m, `<!doctype html><body>${t}<p>text after</p>`);
  draw(m, '1280x800', `tricky ${i}`);
  draw(m, '390x844', `tricky ${i}`);
});
console.log(`${bad} problems`);
