
/* ---------- modules ---------- */
const maps = { __proto__: null }, addMap = (s) => { try { Object.assign(maps, JSON.parse(s).imports); } catch (e) { say(e); } };
const find = (name, from) => {
  for (const k of Object.keys(maps).sort((a, b) => b.length - a.length)) { if (name === k) return whole(maps[k], maps[k]); if (k.endsWith("/") && name.startsWith(k)) return whole(maps[k] + name.slice(k.length), name); }
  const p = /^(\.{0,2}\/|[a-z][a-z\d+.-]*:)/i.test(name) ? parse(name, from) : null; return p ? p[0] : fail(`Failed to resolve module specifier "${name}"`);
};
const modules = new Map(), moduleOf = (url, source) => { const [run_, from, stars] = N.module(source), space = Object.create(null), meta = { url, resolve: (n) => find(n, url) }; tag(space, "Module"); return { url, space, meta, run: run_, needs: from.map((n) => find(n, url)), stars, state: 0, done: null }; };
const loadModule = (url) => { let r = modules.get(url); if (!r) modules.set(url, (r = { ready: new Promise((y, n) => file(url, "module", (code) => { if (code === null) return n(new TypeError(`Failed to fetch dynamically imported module: ${url}`)); try { y((r.rec = moduleOf(url, code))); } catch (e) { n(e); } })) })); return r.ready; };
const graph = async (rec, seen = new Set()) => { if (seen.has(rec)) return; seen.add(rec); await Promise.all(rec.needs.map(async (u) => graph(await loadModule(u), seen))); };
/* Runs a module after those it needs. One already on its way further up is
   not waited for: that is a circle. */
const evaluate = (rec, above = new Set()) => (rec.done ??= (async () => {
  above = new Set(above).add(rec); const needs = rec.needs.map((u) => modules.get(u).rec);
  for (const d of needs) if (!above.has(d) && d.state !== 2) await evaluate(d, above);
  const give = (o) => { for (const k of Object.keys(o)) getter(rec.space, k, getOwnPropertyDescriptor(o, k).value); for (const i of rec.stars) for (const k of Object.keys(needs[i].space)) if (k !== "default" && !(k in rec.space)) getter(rec.space, k, () => needs[i].space[k]); };
  const p = rec.run(rec.meta, give, ...needs.map((d) => d.space)); await p; rec.state = 2; return rec.space;
})());
const importFrom = async (url) => { const rec = await loadModule(url); await graph(rec); return evaluate(rec); };
let coming = 0; N.on("modules", () => coming);
const runModule = (el, src, code) => { coming++; const url = src === null ? document.baseURI : whole(src, src); (async () => { if (src !== null) return importFrom(url); const rec = moduleOf(url, code); await graph(rec); return evaluate(rec); })().then(() => { coming--; if (src !== null) outcome(el, true); }, (e) => { coming--; say(e); outcome(el, false); }); };
L.import = (name, meta) => { try { return importFrom(find(text(name), meta?.url ?? document.baseURI)); } catch (e) { return Promise.reject(e); } };
