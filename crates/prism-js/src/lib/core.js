// The part of PRISM JS's built-ins that is written in JavaScript: what
// calls back into scripts (so that costs no Rust stack), and what is put
// together from the parts in `N`, which are written in Rust.
//
// This is the body of a function; `N` is its only argument. Whatever scripts
// may change later (like `Array.prototype.push`) is not used by name here
// where a changed one could do harm.
"use strict";
const { apply, construct, ownKeys, defineProperty, getPrototypeOf, setPrototypeOf } = Reflect;
const describe = Reflect.getOwnPropertyDescriptor;
const S = {};
for (const n of ["iterator", "asyncIterator", "hasInstance", "toPrimitive", "toStringTag", "species", "isConcatSpreadable", "unscopables", "match", "matchAll", "replace", "search", "split"])
  defineProperty(Symbol, n, { value: S[n] = N.knownSymbol(n) });
const global = globalThis, isFn = (f) => typeof f === "function";
const isObj = (v) => v !== null && (typeof v === "object" || typeof v === "function");
const fail = (what) => { throw new TypeError(what); };
const needFn = (f) => { if (!isFn(f)) fail(`${typeof f === "symbol" ? "a symbol" : typeof f === "object" && f ? "#<Object>" : f} is not a function`); };
const lengthOf = (o) => { const n = +o.length; return n > 0 ? Math.min(Math.floor(n), 9007199254740991) : 0; };
const whole = (v) => { v = +v; return v !== v ? 0 : Math.trunc(v); };
const place = (v, len, or) => { if (v === undefined) return or; v = whole(v); return v < 0 ? Math.max(len + v, 0) : Math.min(v, len); };

/* Puts the members of `from` on `to`, hidden from for-in. */
const def = (to, from) => {
  for (const k of ownKeys(from)) { const d = describe(from, k); d.enumerable = false; defineProperty(to, k, d); }
  return to;
};
const tag = (to, name) => defineProperty(to, S.toStringTag, { value: name, configurable: true });
const make = (name, value) => defineProperty(global, name, { value, writable: true, configurable: true });
/* A class as the language has them: hidden, with a fixed name. */
const share = (name, c) => { make(name, c); return c; };

/* ---------- objects ---------- */
def(Object, {
  fromEntries(list) { const o = {}; for (const e of list) { const [k, v] = [e[0], e[1]]; defineProperty(o, k, { value: v, writable: true, enumerable: true, configurable: true }); } return o; },
  getOwnPropertyDescriptors(o) { const out = {}; for (const k of ownKeys(Object(o))) out[k] = describe(o, k); return out; },
  groupBy(list, f) { const out = Object.create(null); let i = 0; for (const v of list) { const k = f(v, i++); (out[k] ||= []).push(v); } return out; },
});
def(Object.prototype, {
  toLocaleString() { return this.toString(); },
  __lookupGetter__(k) { for (let o = Object(this); o; o = getPrototypeOf(o)) { const d = describe(o, k); if (d) return d.get; } },
  __lookupSetter__(k) { for (let o = Object(this); o; o = getPrototypeOf(o)) { const d = describe(o, k); if (d) return d.set; } },
  get __proto__() { return this === null || this === undefined ? fail("Cannot read __proto__") : getPrototypeOf(Object(this)); },
  set __proto__(p) { if (isObj(this) && (isObj(p) || p === null)) Object.setPrototypeOf(this, p); },
});
def(Proxy, { revocable(target, handler) { const proxy = new Proxy(target, handler); return { proxy, revoke() { N.revoke(proxy); } }; } });
defineProperty(Function.prototype, S.hasInstance, { value: { [S.hasInstance](v) { return N.plainInstance(this, v); } }[S.hasInstance] });
tag(Reflect, "Reflect"); tag(JSON, "JSON"); tag(Math, "Math");
def(Error, { captureStackTrace(o) { defineProperty(o, "stack", { value: `${o.name || "Error"}: ${o.message || ""}\n${N.stack()}`, writable: true, configurable: true }); }, stackTraceLimit: 10 });
share("AggregateError", class AggregateError extends Error { constructor(errors, message, options) { super(message, options); def(this, { errors: [...errors] }); } });
def(AggregateError.prototype, { name: "AggregateError", message: "" });

/* ---------- the console ---------- */
{
  const { log } = console, counts = new Map(), times = new Map(); let inside = "";
  /* `%s` and the like take the values that follow. */
  const fill = (s, rest) => [s.replace(/%([sdifoOc%])/g, (all, k) => { if (k === "%") return k; if (!rest.length) return all; const v = rest.shift(); return k === "c" ? "" : k === "s" ? (typeof v === "symbol" ? v.toString() : `${v}`) : k === "d" || k === "i" ? `${parseInt(v, 10)}` : k === "f" ? `${parseFloat(v)}` : isObj(v) ? JSON.stringify(v) ?? "" : `${v}`; }), ...rest];
  const plain = { log(...a) { if (typeof a[0] === "string" && a.length > 1 && a[0].includes("%")) a = fill(a.shift(), a); if (inside) a[0] = inside + (typeof a[0] === "string" ? a[0] : JSON.stringify(a[0])); log(...a); } }.log;
  for (const n of ["log", "info", "warn", "error", "debug", "dirxml"]) def(console, { [n]: { [n](...a) { apply(plain, null, a); } }[n] });
  def(console, {
    dir(v) { plain(v); }, table(v) { plain(v); }, trace(...a) { plain("Trace:", ...a); }, assert(ok, ...a) { if (!ok) plain("Assertion failed", ...a); }, clear() {},
    group(...a) { if (a.length) plain(...a); inside += "  "; }, groupCollapsed(...a) { console.group(...a); }, groupEnd() { inside = inside.slice(2); },
    count(n = "default") { counts.set(n, (counts.get(n) || 0) + 1); plain(`${n}: ${counts.get(n)}`); }, countReset(n = "default") { counts.delete(n); },
    time(n = "default") { times.set(n, N.now()); }, timeLog(n = "default", ...a) { if (times.has(n)) plain(`${n}: ${N.now() - times.get(n)}ms`, ...a); }, timeEnd(n = "default") { if (times.has(n)) plain(`${n}: ${N.now() - times.get(n)}ms`); times.delete(n); }, timeStamp() {}, profile() {}, profileEnd() {},
  });
}

/* ---------- symbols ---------- */
const known = new Map();
def(Symbol, {
  for(k) { k = `${k}`; let s = known.get(k); if (!s) known.set(k, s = Symbol(k)); return s; },
  keyFor(s) { for (const [k, v] of known) if (v === s) return k; },
});
def(Symbol.prototype, {
  toString() { return `Symbol(${N.symbolWords(N.symbolOf(this))})`; },
  valueOf() { return N.symbolOf(this); },
  get description() { return N.symbolWords(N.symbolOf(this)); },
});
defineProperty(Symbol.prototype, S.toPrimitive, { value: { [S.toPrimitive]() { return N.symbolOf(this); } }[S.toPrimitive], configurable: true });
tag(Symbol.prototype, "Symbol");

/* ---------- walks ---------- */
const Walk = getPrototypeOf(getPrototypeOf(function* () {}()));                  // %GeneratorPrototype%
const Iterator = share("Iterator", function Iterator() { if (!new.target || new.target === Iterator) fail("Iterator cannot be made by itself"); });
const walks = Iterator.prototype;
def(walks, { [S.iterator]() { return this; } });
tag(walks, "Iterator");
setPrototypeOf(Walk, walks);
tag(Walk, "Generator");
const kind = (name, next) => { const p = Object.create(walks); def(p, { next }); tag(p, name); return p; };
const own = Symbol("walk");                                                        // where a walk keeps its place
const walk = (proto, state) => { const w = Object.create(proto); defineProperty(w, own, { value: state }); return w; };
const step = (value, done) => ({ value, done });
const arrayWalk = kind("Array Iterator", { next() {
  const s = this[own]; if (!s.of) return step(undefined, true);
  const i = s.i++; if (i >= (typeof s.of === "string" ? s.of.length : lengthOf(s.of))) { s.of = null; return step(undefined, true); }
  return step(s.how === 0 ? i : s.how === 1 ? s.of[i] : [i, s.of[i]], false);
} }.next);
const stringWalk = kind("String Iterator", { next() {
  const s = this[own]; if (s.i >= s.of.length) return step(undefined, true);
  const c = String.fromCodePoint(s.of.codePointAt(s.i)), v = c.length === 2 ? c : s.of[s.i]; s.i += v.length;
  return step(v, false);
} }.next);
const mapNext = { next() {
  const s = this[own]; if (!s.of) return step(undefined, true);
  s.i = N.mapAfter(s.of, s.i, s.pair); if (s.i < 0) { s.of = null; return step(undefined, true); }
  return step(s.how === 2 ? [s.pair[0], s.pair[1]] : s.pair[s.how], false);
} }.next;
const mapWalk = kind("Map Iterator", mapNext), setWalk = kind("Set Iterator", mapNext);
/* What an iterator gives, as a list. */
function* lazy(it, f) { let done = false; try { for (;;) { const r = it.next(); if (r.done) { done = true; return; } const v = f(r.value); if (v === lazy) return; if (v !== walk) yield v; } } finally { if (!done && it.return) it.return(); } }
def(Iterator, { from(o) { const it = o[S.iterator] ? o[S.iterator]() : o; return it instanceof Iterator ? it : lazy(it, (v) => v); } });
def(walks, {
  map(f) { needFn(f); let i = 0; return lazy(this, (v) => f(v, i++)); },
  filter(f) { needFn(f); let i = 0; return lazy(this, (v) => (f(v, i++) ? v : walk)); },
  take(n) { n = whole(n); return n > 0 ? lazy(this, (v) => (n-- > 0 ? v : lazy)) : lazy(this, () => lazy); },
  drop(n) { n = whole(n); return lazy(this, (v) => (n-- > 0 ? walk : v)); },
  *flatMap(f) { let i = 0; for (const v of this) yield* f(v, i++); },
  forEach(f) { let i = 0; for (const v of this) f(v, i++); },
  toArray() { return [...this]; },
  some(f) { let i = 0; for (const v of this) if (f(v, i++)) return true; return false; },
  every(f) { let i = 0; for (const v of this) if (!f(v, i++)) return false; return true; },
  find(f) { let i = 0; for (const v of this) if (f(v, i++)) return v; },
  reduce(f, ...first) { let i = 0, has = first.length > 0, sum = first[0]; for (const v of this) { if (!has) { has = true; sum = v; i++; } else sum = f(sum, v, i++); } if (!has) fail("Reduce of empty iterator with no initial value"); return sum; },
});

/* ---------- async generators ---------- */
/* One is a plain generator inside, which gives `{ wait: true }` for each
   `await`. This runs it: what is asked of it waits in line. */
const asyncWalks = {}; def(asyncWalks, { [S.asyncIterator]() { return this; } });
const AsyncWalk = getPrototypeOf(getPrototypeOf(async function* () {}()));
setPrototypeOf(AsyncWalk, asyncWalks);
tag(AsyncWalk, "AsyncGenerator");
const lines = new WeakMap(), genStep = [Walk.next, Walk.return, Walk.throw];
const drive = (g, line) => {
  if (line.busy || !line.asks.length) return;
  line.busy = true;
  const ask = line.asks[0];
  const end = (f, v) => { line.busy = false; line.asks.shift(); f(v); drive(g, line); };
  const run = (how, v) => {
    let r; try { r = apply(genStep[how], g, [v]); } catch (e) { line.over = true; return end(ask.no, e); }
    if (r.wait) return Promise.resolve(r.value).then((v) => run(0, v), (e) => run(2, e));
    if (r.done) line.over = true;
    end(ask.yes, step(r.value, r.done));
  };
  // A `return` waits for its value first.
  if (ask.how === 1) Promise.resolve(ask.v).then((v) => run(1, v), (e) => run(2, e)); else run(ask.how, ask.v);
};
const askGen = (g, how, v) => new Promise((yes, no) => { let line = lines.get(g); if (!line) lines.set(g, line = { asks: [], busy: false }); line.asks.push({ how, v, yes, no }); drive(g, line); });
def(AsyncWalk, { next(v) { return askGen(this, 0, v); }, return(v) { return askGen(this, 1, v); }, throw(v) { return askGen(this, 2, v); } });
/* An iterator that does not wait, for `for await`. */
const waited = (r) => Promise.resolve(r.value).then((value) => step(value, r.done));
const asyncFrom = (it) => ({
  next(v) { return new Promise((y) => y(waited(it.next(v)))); },
  return(v) { return new Promise((y) => { const f = it.return; y(f ? waited(apply(f, it, [v])) : step(v, true)); }); },
  throw(v) { return new Promise((y, n) => { const f = it.throw; if (f) y(waited(apply(f, it, [v]))); else n(v); }); },
});
/* The constructors nobody names. */
const hiddenFn = (f, name) => { const c = { [name](...a) { return Function(...a); } }[name]; const p = Object.create(Function.prototype); tag(p, name); def(p, { constructor: c }); defineProperty(c, "prototype", { value: p }); };
hiddenFn(null, "GeneratorFunction"); hiddenFn(null, "AsyncFunction");

/* ---------- arrays ---------- */
/* What an array method works on. */
const here = (v) => (v === null || v === undefined ? fail("an array method was called on null or undefined") : Object(v));
const A = Array.prototype, { push, slice } = A;
const newArray = (n) => new Array(n > 1e7 ? 0 : n);
const flatten = (out, list, depth) => { const n = lengthOf(list); for (let i = 0; i < n; i++) if (i in list) { const v = list[i]; if (depth > 0 && Array.isArray(v)) flatten(out, v, depth - 1); else out[out.length] = v; } return out; };
/* Merges sorted halves, so equal values stay in order. */
const sorted = (list, by) => {
  let n = list.length, a = list, b = newArray(n);
  // Often it is in order already, or just the other way round.
  if (n > 1) {
    const first = by(a[0], a[1]); let i = 1;
    if (first <= 0) { while (i < n && by(a[i - 1], a[i]) <= 0) i++; if (i === n) return a; }
    else { while (i < n && by(a[i - 1], a[i]) > 0) i++; if (i === n) return a.reverse(); }
  }
  const RUN = 8;
  for (let s = 0; s < n; s += RUN) {
    const e = Math.min(s + RUN, n);
    for (let i = s + 1; i < e; i++) { const v = a[i]; let j = i - 1; while (j >= s && by(a[j], v) > 0) { a[j + 1] = a[j]; j--; } a[j + 1] = v; }
  }
  for (let w = RUN; w < n; w *= 2) {
    for (let s = 0; s < n; s += 2 * w) {
      const m = Math.min(s + w, n), e = Math.min(s + 2 * w, n); let i = s, j = m, k = s;
      while (i < m && j < e) b[k++] = by(a[i], a[j]) <= 0 ? a[i++] : a[j++];
      while (i < m) b[k++] = a[i++];
      while (j < e) b[k++] = a[j++];
    }
    [a, b] = [b, a];
  }
  return a;
};
const sortList = (list, by) => {
  if (by === undefined) return N.sortPlain(list);
  const some = [], none = []; for (let i = 0; i < list.length; i++) if (list[i] === undefined) none.push(undefined); else some.push(list[i]);
  return none.length ? sorted(some, by).concat(none) : sorted(some, by);
};
const checkBy = (by) => { if (by !== undefined && !isFn(by)) fail("The comparison function must be either a function or undefined"); };
/* These work on anything with a length, as jQuery and others count on. */
const each = {
  forEach(f, on) { const o = here(this), n = lengthOf(o); needFn(f); if (on === undefined) { for (let i = 0; i < n; i++) if (i in o) f(o[i], i, o); } else for (let i = 0; i < n; i++) if (i in o) apply(f, on, [o[i], i, o]); },
  map(f, on) { const o = here(this), n = lengthOf(o); needFn(f); const C = N.species(o), out = C ? new C(n) : newArray(n); if (on === undefined) { for (let i = 0; i < n; i++) if (i in o) out[i] = f(o[i], i, o); } else for (let i = 0; i < n; i++) if (i in o) out[i] = apply(f, on, [o[i], i, o]); return out; },
  filter(f, on) { const o = here(this), n = lengthOf(o); needFn(f); const C = N.species(o), out = C ? new C(0) : []; let k = 0; for (let i = 0; i < n; i++) if (i in o) { const v = o[i]; if (on === undefined ? f(v, i, o) : apply(f, on, [v, i, o])) out[k++] = v; } return out; },
  some(f, on) { const o = here(this), n = lengthOf(o); needFn(f); for (let i = 0; i < n; i++) if (i in o && (on === undefined ? f(o[i], i, o) : apply(f, on, [o[i], i, o]))) return true; return false; },
  every(f, on) { const o = here(this), n = lengthOf(o); needFn(f); for (let i = 0; i < n; i++) if (i in o && !(on === undefined ? f(o[i], i, o) : apply(f, on, [o[i], i, o]))) return false; return true; },
  find(f, on) { const o = here(this), n = lengthOf(o); needFn(f); for (let i = 0; i < n; i++) { const v = o[i]; if (apply(f, on, [v, i, o])) return v; } },
  findIndex(f, on) { const o = here(this), n = lengthOf(o); needFn(f); for (let i = 0; i < n; i++) if (apply(f, on, [o[i], i, o])) return i; return -1; },
  findLast(f, on) { const o = here(this); needFn(f); for (let i = lengthOf(o) - 1; i >= 0; i--) { const v = o[i]; if (apply(f, on, [v, i, o])) return v; } },
  findLastIndex(f, on) { const o = here(this); needFn(f); for (let i = lengthOf(o) - 1; i >= 0; i--) if (apply(f, on, [o[i], i, o])) return i; return -1; },
  reduce(f, ...first) { const o = here(this), n = lengthOf(o); needFn(f); let i = 0, sum = first[0]; if (!first.length) { while (i < n && !(i in o)) i++; if (i >= n) fail("Reduce of empty array with no initial value"); sum = o[i++]; } for (; i < n; i++) if (i in o) sum = f(sum, o[i], i, o); return sum; },
  reduceRight(f, ...first) { const o = here(this); needFn(f); let i = lengthOf(o) - 1, sum = first[0]; if (!first.length) { while (i >= 0 && !(i in o)) i--; if (i < 0) fail("Reduce of empty array with no initial value"); sum = o[i--]; } for (; i >= 0; i--) if (i in o) sum = f(sum, o[i], i, o); return sum; },
  at(i) { const o = here(this), n = lengthOf(o); i = whole(i); return o[i < 0 ? n + i : i]; },
  keys() { return walk(arrayWalk, { of: here(this), i: 0, how: 0 }); },
  values() { return walk(arrayWalk, { of: here(this), i: 0, how: 1 }); },
  entries() { return walk(arrayWalk, { of: here(this), i: 0, how: 2 }); },
};
def(A, each);
def(A, {
  [S.iterator]: A.values,
  flat(depth) { return flatten([], here(this), depth === undefined ? 1 : whole(depth)); },
  flatMap(f, on) { return flatten([], apply(A.map, this, [f, on]), 1); },
  sort(by) { checkBy(by); const o = here(this), n = lengthOf(o), list = []; for (let i = 0; i < n; i++) if (i in o) list[list.length] = o[i]; const out = sortList(list, by); for (let i = 0; i < out.length; i++) o[i] = out[i]; for (let i = out.length; i < n; i++) delete o[i]; return o; },
  toSorted(by) { checkBy(by); return sortList([...apply(slice, this, [])], by); },
  toReversed() { return apply(slice, this, []).reverse(); },
  toSpliced(...a) { const out = apply(slice, this, []); out.splice(...a); return out; },
  with(i, v) { const out = apply(slice, this, []); i = whole(i); if (i < 0) i += out.length; if (i < 0 || i >= out.length) throw new RangeError("Invalid index"); out[i] = v; return out; },
  copyWithin(to, from, end) { const o = here(this), n = lengthOf(o); to = place(to, n, 0); from = place(from, n, 0); end = place(end, n, n); const part = apply(slice, o, [from, end]); for (let i = 0; i < part.length && to + i < n; i++) o[to + i] = part[i]; return o; },
  toLocaleString() { return apply(A.map, this, [(v) => (v === null || v === undefined ? "" : v.toLocaleString())]).join(","); },
});
defineProperty(A, S.unscopables, { value: Object.create(null), configurable: true });
def(Array, {
  from(list, f, on) {
    const C = isFn(this) && this !== Array && this.prototype ? this : null, out = C ? new C() : [];
    if (list === null || list === undefined) fail(`${list} is not iterable`);
    let i = 0; const put = (v) => { if (f) v = apply(f, on, [v, i]); if (C) defineProperty(out, i, { value: v, writable: true, enumerable: true, configurable: true }); else out[i] = v; i++; };
    if (list[S.iterator] !== undefined && list[S.iterator] !== null) for (const v of list) put(v);
    else { const o = Object(list), n = lengthOf(o); for (let k = 0; k < n; k++) put(o[k]); if (!n) out.length = 0; }
    if (C) out.length = i; return out;
  },
  of(...list) { return list; },
  async fromAsync(list, f) { const out = []; let i = 0; for await (const v of list) out.push(f ? await f(v, i++) : v); return out; },
  get [S.species]() { return this; },
});

/* ---------- Map and Set ---------- */
const tableMethods = (C, how) => {
  const w = how ? setWalk : mapWalk, p = C.prototype, go = (of, how) => { N.mapSize.call(of); return walk(w, { of, i: 0, how, pair: [0, 0] }); };
  def(p, {
    forEach(f, on) { needFn(f); const pair = [0, 0]; let i = 0; while ((i = N.mapAfter(this, i, pair)) >= 0) apply(f, on, [pair[1], pair[0], this]); },
    keys() { return go(this, 0); }, values() { return go(this, 1); }, entries() { return go(this, 2); },
    clear() { N.mapClear.call(this); }, get size() { return N.mapSize.call(this); },
  });
  def(p, { [S.iterator]: how ? p.values : p.entries });
  if (how) def(p, { keys: p.values });
  defineProperty(C, S.species, { get() { return this; }, configurable: true });
};
const named = (f, name) => { defineProperty(f, "name", { value: name, configurable: true }); return f; };
const tableFns = { get: named(N.mapGet, "get"), has: named(N.mapHas, "has"), delete: named(N.mapDelete, "delete"), set: N.mapSet };
for (const C of [Map, WeakMap]) def(C.prototype, { get: tableFns.get, has: tableFns.has, delete: tableFns.delete, set: named(N.mapSet, "set") });
for (const C of [Set, WeakSet]) def(C.prototype, { has: tableFns.has, delete: tableFns.delete, add(v) { return apply(N.mapSet, this, [v]); } });
tableMethods(Map, 0); tableMethods(Set, 1);
for (const [n, C] of [["Map", Map], ["Set", Set], ["WeakMap", WeakMap], ["WeakSet", WeakSet]]) tag(C.prototype, n);
def(Map, { groupBy(list, f) { const out = new Map(); let i = 0; for (const v of list) { const k = f(v, i++), g = out.get(k); if (g) g.push(v); else out.set(k, [v]); } return out; } });
def(Map.prototype, { getOrInsert(k, v) { if (!this.has(k)) this.set(k, v); return this.get(k); }, getOrInsertComputed(k, f) { if (!this.has(k)) this.set(k, f(k)); return this.get(k); } });
const others = (s) => (isFn(s.has) && isFn(s.keys) ? s.keys() : fail("expected a set"));
const listed = (it) => ({ [S.iterator]: () => it });
def(Set.prototype, {
  union(s) { const out = new Set(this); for (const v of listed(others(s))) out.add(v); return out; },
  intersection(s) { const out = new Set(); others(s); for (const v of this) if (s.has(v)) out.add(v); return out; },
  difference(s) { const out = new Set(); others(s); for (const v of this) if (!s.has(v)) out.add(v); return out; },
  symmetricDifference(s) { const out = new Set(this); for (const v of listed(others(s))) if (this.has(v)) out.delete(v); else out.add(v); return out; },
  isSubsetOf(s) { for (const v of this) if (!s.has(v)) return false; return true; },
  isSupersetOf(s) { for (const v of listed(others(s))) if (!this.has(v)) return false; return true; },
  isDisjointFrom(s) { for (const v of this) if (s.has(v)) return false; return true; },
});
share("WeakRef", class WeakRef { #v; constructor(v) { if (!isObj(v)) fail("WeakRef: invalid target"); this.#v = v; } deref() { return this.#v; } });
tag(WeakRef.prototype, "WeakRef");
share("FinalizationRegistry", class FinalizationRegistry { constructor(f) { needFn(f); } register() {} unregister() { return false; } });

/* ---------- promises ---------- */
const P = Promise.prototype, resolved = Promise.resolve;
def(P, {
  catch(f) { return this.then(undefined, f); },
  finally(f) { return isFn(f) ? this.then((v) => Promise.resolve(f()).then(() => v), (e) => Promise.resolve(f()).then(() => { throw e; })) : this.then(f, f); },
});
tag(P, "Promise");
const every = (C, list, each) => new C((yes, no) => {
  const out = []; let left = 1, i = 0;
  const done = () => { if (--left === 0) yes(out); };
  for (const p of list) { const n = i++; left++; each(C.resolve(p), n, out, done, no); }
  done();
});
/* `then` for a promise that wants its children made another way. */
N.on("then", (p, C, a, b) => {
  let yes, no; const child = new C((y, n) => { yes = y; no = n; }); needFn(yes); needFn(no); const step = (f, or) => (isFn(f) ? (v) => { try { yes(f(v)); } catch (e) { no(e); } } : or);
  N.wait(p, step(a, yes), step(b, no)); return child;
});
def(Promise, {
  resolve(v) { if (this === Promise || !isFn(this)) return resolved(v); return v instanceof this && v.constructor === this ? v : new this((y) => y(v)); },
  all(list) { return every(this, list, (p, n, out, done, no) => p.then((v) => { out[n] = v; done(); }, no)); },
  allSettled(list) { return every(this, list, (p, n, out, done) => p.then((value) => { out[n] = { status: "fulfilled", value }; done(); }, (reason) => { out[n] = { status: "rejected", reason }; done(); })); },
  race(list) { return new this((yes, no) => { for (const p of list) this.resolve(p).then(yes, no); }); },
  any(list) { return new this((yes, no) => { const errors = []; let left = 1, i = 0; const lose = () => { if (--left === 0) no(new AggregateError(errors, "All promises were rejected")); }; for (const p of list) { const n = i++; left++; this.resolve(p).then(yes, (e) => { errors[n] = e; lose(); }); } lose(); }); },
  withResolvers() { let resolve, reject; const promise = new this((y, n) => { resolve = y; reject = n; }); return { promise, resolve, reject }; },
  try(f, ...a) { return new this((y) => y(f(...a))); },
  get [S.species]() { return this; },
});

/* ---------- regular expressions and the string methods that take them ---------- */
const RegExp = share("RegExp", function RegExp(body, flags) {
  const is = N.classOf(body) === "RegExp";
  if (is && flags === undefined && !new.target) return body;
  const r = N.regex(is ? N.regexSource(body) : body === undefined ? "" : `${body}`, flags === undefined ? (is ? N.regexFlags(body) : "") : `${flags}`);
  if (new.target && new.target !== RegExp) setPrototypeOf(r, new.target.prototype);
  return r;
});
const R = getPrototypeOf(N.regex("a", "")), { exec, test } = R;
defineProperty(RegExp, "prototype", { value: R, writable: false });
def(R, { constructor: RegExp });
for (const [k, f] of [["global", "g"], ["ignoreCase", "i"], ["multiline", "m"], ["dotAll", "s"], ["unicode", "u"], ["unicodeSets", "v"], ["sticky", "y"], ["hasIndices", "d"]])
  defineProperty(R, k, { get() { return this === R ? undefined : N.regexFlags(this).includes(f); }, configurable: true });
const usual = (r) => r.exec === exec && getPrototypeOf(r) === R;                   // nobody put another `exec` on it
const runExec = (r, s) => { const f = r.exec; if (isFn(f)) { const m = apply(f, r, [s]); if (m !== null && !isObj(m)) fail("exec must give an object or null"); return m; } return apply(exec, r, [s]); };
/* The text a `$1` in a replacement stands for. */
const fill = (to, whole, at, s, groups, names) => {
  if (!to.includes("$")) return to;
  let out = "", i = 0;
  for (;;) {
    const d = to.indexOf("$", i); if (d < 0 || d === to.length - 1) return out + to.slice(i);
    out += to.slice(i, d); const c = to[d + 1]; i = d + 2;
    if (c === "$") out += "$"; else if (c === "&") out += whole; else if (c === "`") out += s.slice(0, at); else if (c === "'") out += s.slice(at + whole.length);
    else if (c >= "0" && c <= "9") {
      const two = to.slice(d + 1, d + 3); let n = +c;
      if (/^\d\d$/.test(two) && +two >= 1 && +two <= groups.length) { n = +two; i++; }
      if (n >= 1 && n <= groups.length) out += groups[n - 1] ?? ""; else out += to.slice(d, i);
    } else if (c === "<" && names) { const e = to.indexOf(">", i); if (e < 0) out += "$<"; else { out += names[to.slice(i, e)] ?? ""; i = e + 1; } } else out += "$" + c;
  }
};
const replaceBy = (r, s, to) => {
  s = `${s}`; const fn = isFn(to); if (!fn) to = `${to}`;
  const flags = usual(r) ? N.regexFlags(r) : `${r.flags}`, all = flags.includes("g");
  if (usual(r) && !flags.includes("y")) {
    // The usual case: all matches at once, as a list of places.
    if (all) r.lastIndex = 0;
    const m = N.regexAll(r, s, 0, all ? Infinity : 1); if (!m.length) return s;
    const src = N.regexSource(r), named = src.includes("(?<");
    if (!named) {
      const w = N.regexWidth(r); let out = "", last = 0;
      for (let k = 0; k < m.length; k += w) {
        const a = m[k], b = m[k + 1], hit = s.slice(a, b), groups = [];
        for (let g = k + 2; g < k + w; g += 2) groups.push(m[g] < 0 ? undefined : s.slice(m[g], m[g + 1]));
        out += s.slice(last, a) + (fn ? `${to(hit, ...groups, a, s)}` : fill(to, hit, a, s, groups)); last = b;
      }
      return out + s.slice(last);
    }
  }
  const hits = []; if (all) r.lastIndex = 0;
  for (let m; (m = runExec(r, s));) { hits.push(m); if (!all) break; if (`${m[0]}` === "") r.lastIndex++; }
  let out = "", last = 0;
  for (const m of hits) {
    const hit = `${m[0]}`, at = Math.max(Math.min(whole(m.index), s.length), 0), groups = apply(slice, m, [1]);
    const a = m.groups === undefined ? [hit, ...groups, at, s] : [hit, ...groups, at, s, m.groups];
    if (at >= last) { out += s.slice(last, at) + (fn ? `${to(...a)}` : fill(to, hit, at, s, groups, m.groups)); last = at + hit.length; }
  }
  return out + s.slice(last);
};
/* `split` with something that only acts like a regular expression. */
const splitBy = (r, s, most) => {
  const from = r.constructor, C = isObj(from) ? from[S.species] ?? RegExp : RegExp, flags = `${r.flags}`, by = new C(r, flags.includes("y") ? flags : flags + "y"), out = [];
  most = most === undefined ? 4294967295 : most >>> 0; if (!most) return out; if (!s.length) return runExec(by, s) === null ? [s] : out;
  let last = 0;
  for (let at = 0; at < s.length;) {
    by.lastIndex = at; const m = runExec(by, s), end = m === null ? 0 : Math.min(whole(by.lastIndex), s.length); if (m === null || end === last) { at++; continue; }
    out.push(s.slice(last, at)); if (out.length === most) return out; last = at = end;
    for (let g = 1; g < lengthOf(m); g++) { out.push(m[g]); if (out.length === most) return out; }
  }
  out.push(s.slice(last)); return out;
};
def(R, {
  exec, test(s) { return usual(this) ? apply(test, this, [s]) : runExec(this, `${s}`) !== null; },
  toString() { return `/${this.source}/${this.flags}`; },
  compile() { return this; },
  get source() { return this === R ? "(?:)" : N.regexSource(this).replace(/\n/g, "\\n").replace(/\\.|\[(?:\\.|[^\]])*\]|\//g, (m) => (m === "/" ? "\\/" : m)); },
  get flags() { let f = ""; for (const [k, c] of [["hasIndices", "d"], ["global", "g"], ["ignoreCase", "i"], ["multiline", "m"], ["dotAll", "s"], ["unicode", "u"], ["unicodeSets", "v"], ["sticky", "y"]]) if (this[k]) f += c; return f; },
  [S.match](s) {
    s = `${s}`; if (!this.global) return runExec(this, s);
    this.lastIndex = 0; const out = [];
    if (usual(this) && !this.sticky) { const m = N.regexAll(this, s, 0, Infinity), w = m.length ? N.regexWidth(this) : 1; for (let k = 0; k < m.length; k += w) out.push(s.slice(m[k], m[k + 1])); return out.length ? out : null; }
    for (let m; (m = runExec(this, s));) { const t = `${m[0]}`; out.push(t); if (t === "") this.lastIndex++; }
    return out.length ? out : null;
  },
  *[S.matchAll](s) { s = `${s}`; const r = new RegExp(this, this.flags); r.lastIndex = this.lastIndex; for (let m; (m = runExec(r, s));) { yield m; if (!r.global) return; if (`${m[0]}` === "") r.lastIndex++; } },
  [S.replace](s, to) { return replaceBy(this, s, to); },
  [S.search](s) { const old = this.lastIndex; this.lastIndex = 0; const m = runExec(this, `${s}`); this.lastIndex = old; return m ? m.index : -1; },
  [S.split](s, most) {
    if (N.classOf(this) !== "RegExp" || !usual(this) || this.constructor !== RegExp) return splitBy(this, `${s}`, most);
    s = `${s}`; most = most === undefined ? 4294967295 : most >>> 0; if (!most) return [];
    const r = N.regex(N.regexSource(this), N.regexFlags(this).split("y").join("").split("g").join("") + "g"), m = N.regexAll(r, s, 0, Infinity), out = [];
    if (s === "") return m.length ? [] : [s];
    const w = m.length ? N.regexWidth(r) : 1; let last = 0;
    for (let k = 0; k < m.length; k += w) {
      const a = m[k], b = m[k + 1]; if (b === last && a === b || a >= s.length) continue;
      out.push(s.slice(last, a)); if (out.length === most) return out;
      for (let g = k + 2; g < k + w; g += 2) { out.push(m[g] < 0 ? undefined : s.slice(m[g], m[g + 1])); if (out.length === most) return out; }
      last = b;
    }
    out.push(s.slice(last)); return out;
  },
});
/* What the last match was, as old pages ask for it. */
{
  let given = null; const last = (o) => { if (o !== RegExp) fail("this belongs to RegExp itself"); return N.regexLast(); }, piece = (m, g) => (m[2 * g + 1] >= 0 ? m[0].slice(m[2 * g + 1], m[2 * g + 2]) : "");
  const old = (names, says) => { for (const k of names) defineProperty(RegExp, k, { get() { return says(last(this)); }, set: undefined, configurable: true }); };
  for (let n = 1; n <= 9; n++) old([`$${n}`], (m) => piece(m, n));
  old(["lastMatch", "$&"], (m) => piece(m, 0)); old(["lastParen", "$+"], (m) => (m.length > 3 ? piece(m, (m.length - 3) / 2) : ""));
  old(["leftContext", "$`"], (m) => m[0].slice(0, Math.max(m[1] ?? 0, 0))); old(["rightContext", "$'"], (m) => m[0].slice(m[2] ?? 0));
  for (const k of ["input", "$_"]) defineProperty(RegExp, k, { get() { return given ?? last(this)[0]; }, set(v) { last(this); given = `${v}`; }, configurable: true });
}
def(RegExp, { get [S.species]() { return this; }, escape(s) { return s.replace(/[\\^$.*+?()[\]{}|\/]/g, "\\$&").replace(/^[0-9a-z]/i, (c) => "\\x" + c.charCodeAt(0).toString(16)).replace(/[-,=<>#&!%:;@~'`"]/g, (c) => "\\x" + c.charCodeAt(0).toString(16).padStart(2, "0")); } });
/* A string method hands over to an object that says how. */
const by = (s, v, k) => { if (s === null || s === undefined) fail("a string method was called on null or undefined"); if (isObj(v)) { const f = v[k]; if (f !== undefined && f !== null) return f; } };
const replacePlain = (s, find, to, all) => {
  s = `${s}`; find = `${find}`; const fn = isFn(to); if (!fn) to = `${to}`; let out = "", last = 0;
  for (const at of N.places(s, find, all)) { out += s.slice(last, at) + (fn ? `${to(find, at, s)}` : fill(to, find, at, s, [])); last = at + find.length; }
  return out + s.slice(last);
};
def(String.prototype, {
  match(r) { const f = by(this, r, S.match); return f ? apply(f, r, [this]) : new RegExp(r)[S.match](`${this}`); },
  matchAll(r) { const f = by(this, r, S.matchAll); if (f) { if (N.classOf(r) === "RegExp" && !`${r.flags}`.includes("g")) fail("String.prototype.matchAll called with a non-global RegExp argument"); return apply(f, r, [this]); } return new RegExp(r, "g")[S.matchAll](`${this}`); },
  search(r) { const f = by(this, r, S.search); return f ? apply(f, r, [this]) : new RegExp(r)[S.search](`${this}`); },
  replace(r, to) { const f = by(this, r, S.replace); return f ? apply(f, r, [this, to]) : replacePlain(this, r, to, false); },
  replaceAll(r, to) { const f = by(this, r, S.replace); if (f) { if (N.classOf(r) === "RegExp" && !`${r.flags}`.includes("g")) fail("replaceAll must be called with a global RegExp"); return apply(f, r, [this, to]); } return replacePlain(this, r, to, true); },
  split(r, most) { const f = by(this, r, S.split); if (f) return apply(f, r, [this, most]); return r === undefined ? (most === 0 ? [] : [`${this}`]) : N.split(`${this}`, `${r}`, most); },
  normalize() { return `${this}`; }, isWellFormed() { return !/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/.test(this); }, toWellFormed() { return `${this}`.replace(/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g, "\ufffd"); },
  [S.iterator]() { return walk(stringWalk, { of: `${this}`, i: 0 }); },
  anchor(n) { return `<a name="${n}">${this}</a>`; }, link(u) { return `<a href="${u}">${this}</a>`; }, bold() { return `<b>${this}</b>`; }, sub() { return `<sub>${this}</sub>`; }, sup() { return `<sup>${this}</sup>`; },
});
def(String, { raw(t, ...v) { const r = t.raw, n = lengthOf(r); let out = ""; for (let i = 0; i < n; i++) out += r[i] + (i < v.length && i < n - 1 ? v[i] : ""); return out; } });

/* ---------- numbers ---------- */
def(Number, {
  isInteger(n) { return typeof n === "number" && n - n === 0 && Math.trunc(n) === n; }, isSafeInteger(n) { return Number.isInteger(n) && Math.abs(n) <= 9007199254740991; },
  isFinite(n) { return typeof n === "number" && n - n === 0; }, isNaN(n) { return typeof n === "number" && n !== n; }, parseFloat, parseInt,
});
const num = (v) => { v = N.unbox(v); return typeof v === "number" ? v : fail("this is not a number"); }, big = (v) => { v = N.unbox(v); return typeof v === "bigint" ? v : fail("this is not a BigInt"); };
def(Number.prototype, { toFixed(d) { return N.digits(num(this), d, 0); }, toExponential(d) { return N.digits(num(this), d, 1); }, toPrecision(d) { return d === undefined ? `${num(this)}` : N.digits(num(this), d, 2); }, toLocaleString(l, o) { return new Intl.NumberFormat(l, o).format(num(this)); } });
def(BigInt, { asUintN(b, n) { return N.bigFit(b, n, false); }, asIntN(b, n) { return N.bigFit(b, n, true); } });
def(BigInt.prototype, { toString(r) { return N.bigText(big(this), r); }, valueOf() { return big(this); }, toLocaleString() { return this.toString().replace(/\B(?=(\d{3})+$)/g, ","); } });
tag(BigInt.prototype, "BigInt");
make("encodeURIComponent", { encodeURIComponent(s) { return N.encode(s, ""); } }.encodeURIComponent);
make("encodeURI", { encodeURI(s) { return N.encode(s, ";/?:@&=+$,#"); } }.encodeURI);
make("decodeURIComponent", { decodeURIComponent(s) { return N.decode(s, ""); } }.decodeURIComponent);
make("decodeURI", { decodeURI(s) { return N.decode(s, ";/?:@&=+$,#"); } }.decodeURI);
make("escape", { escape(s) { return `${s}`.replace(/[^\w@*+\-./]/g, (c) => { const n = c.charCodeAt(0).toString(16).toUpperCase(); return n.length > 2 ? "%u" + n.padStart(4, "0") : "%" + n.padStart(2, "0"); }); } }.escape);
make("unescape", { unescape(s) { return `${s}`.replace(/%u([\da-f]{4})|%([\da-f]{2})/gi, (_, a, b) => String.fromCharCode(parseInt(a || b, 16))); } }.unescape);
const revive = (f, on, k) => { const v = on[k]; if (isObj(v)) for (const n of Object.keys(v)) { const r = revive(f, v, n); if (r === undefined) delete v[n]; else defineProperty(v, n, { value: r, writable: true, enumerable: true, configurable: true }); } return apply(f, on, [k, v]); };
def(JSON, { parse(s, f) { const v = N.parse(s); return isFn(f) ? revive(f, { "": v }, "") : v; } });

/* ---------- dates ---------- */
const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"], MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const two = (n, w = 2) => `${Math.abs(n)}`.padStart(w, "0");
const readDate = (s) => {
  let m = /^([+-]\d{6}|\d{4})(?:-(\d\d)(?:-(\d\d))?)?(?:[T ](\d\d):(\d\d)(?::(\d\d)(?:[.,](\d{1,9}))?)?)?\s*(Z|[+-]\d\d:?\d\d)?$/i.exec(s = `${s}`.trim());
  if (m) {
    const [, y, mo = 1, d = 1, h, mi = 0, se = 0, ms = "0", z] = m;
    if (mo < 1 || mo > 12 || d < 1 || d > 31 || h > 24 || mi > 59 || se > 59) return NaN;
    const utc = z || h === undefined, t = N.dateFrom(+y, mo - 1, +d, +(h || 0), +mi, +se, +ms.slice(0, 3).padEnd(3, "0"), utc);
    return z && z.toUpperCase() !== "Z" ? t - (z[0] === "-" ? -1 : 1) * (+z.slice(1, 3) * 60 + +z.slice(-2)) * 60000 : t;
  }
  // The other ways people write one: "Dec 26, 2026 10:00 GMT+0100", "12/26/2026".
  let y, mo, d, h = 0, mi = 0, se = 0, zone; const nums = [];
  m = /(\d{1,2}):(\d\d)(?::(\d\d))?(?:\.\d+)?\s*([ap]m)?/i.exec(s); if (m) { h = +m[1]; mi = +m[2]; se = +(m[3] || 0); if (m[4]) h = (h % 12) + (/p/i.test(m[4]) ? 12 : 0); s = s.replace(m[0], " "); }
  m = /(?:GMT|UTC|\bZ\b)?\s*([+-]\d{4}|[+-]\d\d:\d\d)?\s*(?:\(.*\))?$/i.exec(s); if (m && /GMT|UTC|Z|[+-]\d/i.test(m[0])) { const o = m[1] ? m[1].replace(":", "") : "+0000"; zone = (o[0] === "-" ? -1 : 1) * (+o.slice(1, 3) * 60 + +o.slice(3)); s = s.slice(0, m.index); }
  for (const w of s.match(/[a-z]+|\d+/gi) || []) { if (/\d/.test(w)) nums.push(w); else { const i = MONTHS.findIndex((x) => w.slice(0, 3).toLowerCase() === x.toLowerCase()); if (i >= 0) mo = i; else if (!DAYS.some((x) => w.slice(0, 3).toLowerCase() === x.toLowerCase())) return NaN; } }
  if (mo === undefined) { if (nums.length < 3) return NaN; if (nums[0].length > 2) [y, mo, d] = nums; else [mo, d, y] = nums; mo = +mo - 1; } else { if (nums.length < 1) return NaN; if (nums.length === 1) nums.unshift("1"); [d, y] = nums[0].length > 2 ? [nums[1], nums[0]] : nums; }
  y = +y; if (y < 50) y += 2000; else if (y < 100) y += 1900; if (mo > 11 || d > 31 || d < 1) return NaN;
  const t = N.dateFrom(y, mo, +d, h, mi, se, 0, zone !== undefined); return zone === undefined ? t : t - zone * 60000;
};
const full = (y) => { y = whole(y); return y >= 0 && y <= 99 ? 1900 + y : y; };
const parts = (a, utc) => N.dateFrom(isNaN(+a[0]) ? NaN : full(a[0]), +(a[1] ?? 0), a[2] === undefined ? 1 : +a[2], +(a[3] ?? 0), +(a[4] ?? 0), +(a[5] ?? 0), +(a[6] ?? 0), utc);
const Date = share("Date", function Date(...a) {
  if (!new.target) return new Date().toString();
  let t; if (!a.length) t = N.now(); else if (a.length > 1) t = parts(a, false); else { let v = a[0]; v = N.classOf(v) === "Date" ? N.time(v) : isObj(v) ? (v[S.toPrimitive] ? v[S.toPrimitive]("default") : isObj(v.valueOf()) ? `${v}` : v.valueOf()) : v; t = typeof v === "string" ? readDate(v) : +v; }
  const d = N.date(t); if (new.target !== Date) setPrototypeOf(d, new.target.prototype); return d;
});
defineProperty(Date, "length", { value: 7 });
const D = getPrototypeOf(N.date(0)); defineProperty(Date, "prototype", { value: D, writable: false });
def(D, { constructor: Date });
def(Date, { now() { return N.now(); }, parse(s) { return readDate(s); }, UTC(...a) { return parts(a, true); } });
["FullYear", "Month", "Date", "Hours", "Minutes", "Seconds", "Milliseconds"].forEach((name, i) => {
  for (const utc of [false, true]) {
    const get = (utc ? "getUTC" : "get") + name, set = (utc ? "setUTC" : "set") + name, last = i < 3 ? 2 : 6;
    def(D, {
      [get]() { return N.dateFields(N.time(this), utc)[i]; },
      [set](...a) { let t = N.time(this); if (t !== t) { if (i) return NaN; t = 0; } const f = N.dateFields(t, utc); for (let k = i; k <= last && k - i < a.length; k++) f[k] = +a[k - i]; if (!a.length) f[i] = NaN; return N.time(this, N.dateFrom(f[0], f[1], f[2], f[3], f[4], f[5], f[6], utc)); },
    });
  }
});
const dayText = (f) => `${DAYS[f[7]]} ${MONTHS[f[1]]} ${two(f[2])} ${f[0] < 0 ? "-" : ""}${two(f[0], 4)}`;
const timeText = (f) => { const o = -f[8]; return `${two(f[3])}:${two(f[4])}:${two(f[5])} GMT${o < 0 ? "-" : "+"}${two(Math.trunc(Math.abs(o) / 60))}${two(Math.abs(o) % 60)}`; };
const written = (d, f) => { const t = N.time(d); return t !== t ? "Invalid Date" : f(N.dateFields(t, false), t); };
def(D, {
  getTime() { return N.time(this); }, valueOf() { return N.time(this); }, setTime(t) { return N.time(this, t); },
  getDay() { return N.dateFields(N.time(this), false)[7]; }, getUTCDay() { return N.dateFields(N.time(this), true)[7]; },
  getTimezoneOffset() { return N.dateFields(N.time(this), false)[8]; }, getYear() { return this.getFullYear() - 1900; }, setYear(y) { return this.setFullYear(full(y)); },
  toISOString() { const t = N.time(this); if (t !== t) throw new RangeError("Invalid time value"); const f = N.dateFields(t, true), y = f[0]; return `${y < 0 || y > 9999 ? (y < 0 ? "-" : "+") + two(y, 6) : two(y, 4)}-${two(f[1] + 1)}-${two(f[2])}T${two(f[3])}:${two(f[4])}:${two(f[5])}.${two(f[6], 3)}Z`; },
  toJSON() { const t = this.valueOf(); return typeof t === "number" && !Number.isFinite(t) ? null : this.toISOString(); },
  toString() { return written(this, (f) => `${dayText(f)} ${timeText(f)} (${Intl.zone(f)})`); }, toDateString() { return written(this, dayText); }, toTimeString() { return written(this, (f) => `${timeText(f)} (${Intl.zone(f)})`); },
  toUTCString() { const t = N.time(this); if (t !== t) return "Invalid Date"; const f = N.dateFields(t, true); return `${DAYS[f[7]]}, ${two(f[2])} ${MONTHS[f[1]]} ${two(f[0], 4)} ${two(f[3])}:${two(f[4])}:${two(f[5])} GMT`; },
  toLocaleDateString(l, o) { return written(this, () => new Intl.DateTimeFormat(l, dateOnly(o)).format(this)); }, toLocaleTimeString(l, o) { return written(this, () => new Intl.DateTimeFormat(l, timeOnly(o)).format(this)); },
  toLocaleString(l, o) { return written(this, () => new Intl.DateTimeFormat(l, o && Object.keys(o).some((k) => k !== "timeZone") ? o : { ...o, ...DATE, ...TIME }).format(this)); },
  [S.toPrimitive](hint) { const s = hint === "number" ? [this.valueOf, this.toString] : [this.toString, this.valueOf]; for (const f of s) if (isFn(f)) { const v = apply(f, this, []); if (!isObj(v)) return v; } fail("Cannot convert object to primitive value"); },
});
def(D, { toGMTString: D.toUTCString });
const DATE = { year: "numeric", month: "numeric", day: "numeric" }, TIME = { hour: "numeric", minute: "2-digit", second: "2-digit" };
const has = (o, keys) => o && keys.some((k) => o[k] !== undefined);
const dateOnly = (o) => (has(o, ["weekday", "year", "month", "day", "dateStyle"]) ? o : { ...o, ...DATE });
const timeOnly = (o) => (has(o, ["hour", "minute", "second", "timeStyle"]) ? o : { ...o, ...TIME });

/* ---------- Intl: English, in the ways most pages ask for it ---------- */
const Intl = {}; make("Intl", Intl); tag(Intl, "Intl");
const LONG = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"], WEEK = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const locale = (l) => { const v = Array.isArray(l) ? l[0] : l; return v === undefined || v === null ? "en-US" : `${v}`; };
const intl = (name, make, methods) => {
  const C = { [name]: function (l, o) { if (!new.target && name !== "NumberFormat" && name !== "DateTimeFormat" && name !== "Collator") fail(`Constructor Intl.${name} requires 'new'`); const me = Object.create((new.target || C).prototype); defineProperty(me, own, { value: { l: locale(l), o: { ...o }, ...make({ ...o }, locale(l)) } }); return me; } }[name];
  named(C, name); def(Intl, { [name]: C }); def(C, { supportedLocalesOf(l) { return l === undefined ? [] : [].concat(l); } });
  def(C.prototype, { resolvedOptions() { return { locale: this[own].l, ...this[own].r }; } }); def(C.prototype, methods); tag(C.prototype, `Intl.${name}`); return C;
};
def(Intl, { getCanonicalLocales(l) { return l === undefined ? [] : [].concat(l); }, supportedValuesOf() { return []; }, zone(f) { const o = -f[8]; return ZONES[o] || "Coordinated Universal Time"; } });
const ZONES = { 0: "Coordinated Universal Time", "-300": "Eastern Standard Time", "-360": "Central Standard Time", "-420": "Mountain Standard Time", "-480": "Pacific Standard Time" };
const ZONE_NAMES = { 0: "UTC", "-300": "America/New_York", "-360": "America/Chicago", "-420": "America/Denver", "-480": "America/Los_Angeles", 60: "Europe/Paris", 120: "Europe/Athens", 540: "Asia/Tokyo", 480: "Asia/Shanghai", 330: "Asia/Kolkata" };
const SYMBOLS = { USD: "$", EUR: "€", GBP: "£", JPY: "¥", INR: "₹", CNY: "CN¥", KRW: "₩", CAD: "CA$", AUD: "A$", MXN: "MX$", BRL: "R$" };
const commas = (s) => s.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
const formatNumber = (n, o) => {
  n = typeof n === "bigint" ? n : +n; if (n !== n) return "NaN"; const neg = n < 0 || Object.is(n, -0) && false; let v = neg ? -n : n, end = "", start = "";
  const money = o.style === "currency", yen = money && /JPY|KRW/.test(o.currency); if (o.style === "percent") { v *= 100; end = "%"; }
  let least = o.minimumFractionDigits, most = o.maximumFractionDigits;
  if (o.notation === "compact") { let i = 0; const units = o.compactDisplay === "long" ? ["", " thousand", " million", " billion", " trillion"] : ["", "K", "M", "B", "T"]; v = Number(v); while (v >= 999.5 && i < 4) { v /= 1000; i++; } end = units[i]; if (most === undefined && o.maximumSignificantDigits === undefined) { most = v < 100 && i + (v % 1 ? 1 : 0) ? (v < 9.95 ? 1 : 0) : 0; least = 0; if (v >= 10 && v < 100 && i) most = 0; } }
  if (least === undefined) least = money ? Math.min(yen ? 0 : 2, most ?? 2) : 0; if (most === undefined) most = Math.max(least, money ? (yen ? 0 : 2) : o.style === "percent" ? 0 : 3);
  let s = typeof v === "bigint" ? `${v}` : v === Infinity ? "∞" : o.maximumSignificantDigits !== undefined ? `${+v.toPrecision(o.maximumSignificantDigits)}` : v.toFixed(most);
  if (s.includes(".") && o.maximumSignificantDigits === undefined) { let e = s.length; const stop = s.indexOf(".") + 1 + least; while (e > stop && s[e - 1] === "0") e--; s = s.slice(0, s[e - 1] === "." ? e - 1 : e); }
  let [a, b] = s.split("."); a = a.padStart(o.minimumIntegerDigits || 1, "0"); if (o.useGrouping !== false && o.useGrouping !== "false") a = commas(a);
  if (money) { const c = `${o.currency}`.toUpperCase(); if (o.currencyDisplay === "code") start = c + "\u00a0"; else if (o.currencyDisplay === "name") end += ` ${c}`; else start = SYMBOLS[c] || c + "\u00a0"; }
  if (o.style === "unit") { const u = { kilobyte: "kB", megabyte: "MB", gigabyte: "GB", byte: "byte", kilometer: "km", mile: "mi", percent: "%", celsius: "°C", fahrenheit: "°F", second: "sec", minute: "min", hour: "hr", day: v === 1 ? "day" : "days" }[o.unit] || o.unit; end += (/[%°]/.test(u) ? "" : " ") + u; }
  const sign = neg && /[1-9∞]/.test(s) ? "-" : o.signDisplay === "always" || (o.signDisplay === "exceptZero" && v) ? "+" : ""; return sign + start + a + (b ? "." + b : "") + end;
};
intl("NumberFormat", (o) => ({ r: { numberingSystem: "latn", style: "decimal", minimumIntegerDigits: 1, minimumFractionDigits: o.style === "currency" ? 2 : 0, maximumFractionDigits: o.style === "currency" ? 2 : 3, useGrouping: "auto", notation: "standard", signDisplay: "auto", ...o } }), {
  get format() { return (n) => formatNumber(n, this[own].o); },
  formatToParts(n) { const out = []; for (const m of formatNumber(n, this[own].o).matchAll(/(\d+)|(,)|(\.)|(-)|(%)|([^\d,.\-%]+)/g)) { const seen = out.some((p) => p.type === "decimal"); out.push({ type: m[1] ? (seen ? "fraction" : "integer") : m[2] ? "group" : m[3] ? "decimal" : m[4] ? "minusSign" : m[5] ? "percentSign" : /^\s+$/.test(m[0]) ? "literal" : "currency", value: m[0] }); } return out; },
  formatRange(a, b) { return `${this.format(a)} – ${this.format(b)}`; },
});
const zoneShift = (z, t) => {                                                       // minutes from UTC of a zone the page names
  if (/^(utc|gmt|etc\/utc)$/i.test(z)) return 0; const m = /^([+-])(\d\d):?(\d\d)$/.exec(z); if (m) return (m[1] === "-" ? -1 : 1) * (+m[2] * 60 + +m[3]);
  const base = { "America/New_York": -300, "US/Eastern": -300, "America/Chicago": -360, "US/Central": -360, "America/Denver": -420, "America/Phoenix": -420, "America/Los_Angeles": -480, "US/Pacific": -480, "Europe/London": 0, "Europe/Paris": 60, "Europe/Berlin": 60, "Europe/Madrid": 60, "Europe/Rome": 60, "Asia/Tokyo": 540, "Asia/Seoul": 540, "Asia/Shanghai": 480, "Asia/Kolkata": 330, "Australia/Sydney": 600 }[z];
  if (base === undefined) return undefined; const y = N.dateFields(t, true)[0], sunday = (m, n) => { const w = N.dateFields(N.dateFrom(y, m, 1, 0, 0, 0, 0, true), true)[7], first = 1 + ((7 - w) % 7); return n ? first + 7 * (n - 1) : first + 28 <= 31 ? first + 28 : first + 21; };
  let summer = false; if (/^(America|US)/.test(z) && z !== "America/Phoenix") summer = t >= N.dateFrom(y, 2, sunday(2, 2), 2, -base, 0, 0, true) && t < N.dateFrom(y, 10, sunday(10, 1), 1, -base, 0, 0, true); else if (/^Europe/.test(z)) summer = t >= N.dateFrom(y, 2, sunday(2, 0), 1, 0, 0, 0, true) && t < N.dateFrom(y, 9, sunday(9, 0), 1, 0, 0, 0, true);
  return base + (summer ? 60 : 0);
};
const dateParts = (t, o) => {
  o = { ...o }; const S1 = { full: { weekday: "long", month: "long", day: "numeric", year: "numeric" }, long: { month: "long", day: "numeric", year: "numeric" }, medium: { month: "short", day: "numeric", year: "numeric" }, short: { month: "numeric", day: "numeric", year: "2-digit" } }[o.dateStyle], S2 = { full: TIME, long: TIME, medium: TIME, short: { hour: "numeric", minute: "2-digit" } }[o.timeStyle];
  if (S1 || S2) Object.assign(o, S1, S2); if (!has(o, ["weekday", "year", "month", "day", "hour", "minute", "second", "era", "dayPeriod", "fractionalSecondDigits"])) Object.assign(o, DATE);
  const shift = o.timeZone ? zoneShift(o.timeZone, t) : undefined, f = shift === undefined ? N.dateFields(t, false) : N.dateFields(t + shift * 60000, true), out = [], add = (type, value) => { if (value !== "") out.push({ type, value: `${value}` }); }, lit = (s) => out.length && add("literal", s);
  const y = o.year === "2-digit" ? two(f[0] % 100) : f[0], word = o.month === "long" || o.month === "short" || o.month === "narrow", d = o.day === "2-digit" ? two(f[2]) : f[2];
  if (o.weekday) add("weekday", o.weekday === "long" ? WEEK[f[7]] : o.weekday === "narrow" ? DAYS[f[7]][0] : DAYS[f[7]]);
  if (word) { if (o.month) { lit(", "); add("month", o.month === "long" ? LONG[f[1]] : o.month === "narrow" ? LONG[f[1]][0] : MONTHS[f[1]]); } if (o.day) { lit(o.month ? " " : ", "); add("day", d); } if (o.year) { lit(o.day ? ", " : " "); add("year", y); } }
  else { let first = true; for (const [k, v] of [["month", o.month && (o.month === "2-digit" ? two(f[1] + 1) : f[1] + 1)], ["day", o.day && d], ["year", o.year && y]]) if (v !== undefined && v !== false && o[k]) { lit(first ? ", " : "/"); first = false; add(k, v); } }
  if (o.hour || o.minute || o.second) {
    lit(o.dateStyle === "full" || o.dateStyle === "long" ? " at " : ", "); const h24 = o.hour12 === false || o.hourCycle === "h23" || o.hourCycle === "h24"; let first = true; const colon = () => { if (!first) add("literal", ":"); first = false; };
    if (o.hour) { colon(); const h = h24 ? f[3] : f[3] % 12 || 12; add("hour", o.hour === "2-digit" || h24 ? two(h) : h); } if (o.minute) { colon(); add("minute", o.hour || o.minute === "2-digit" ? two(f[4]) : f[4]); } if (o.second) { colon(); add("second", o.minute || o.second === "2-digit" ? two(f[5]) : f[5]); }
    if (o.hour && !h24) { add("literal", "\u202f"); add("dayPeriod", f[3] < 12 ? "AM" : "PM"); }
  }
  if (o.timeZoneName) { lit(" "); const m = shift === undefined ? -f[8] : shift; add("timeZoneName", { 0: "UTC", "-300": "EST", "-360": "CST", "-420": "MST", "-480": "PST" }[m] || `GMT${m < 0 ? "-" : "+"}${Math.trunc(Math.abs(m) / 60)}`); }
  return out;
};
const stamp = (d) => { const t = d === undefined ? N.now() : typeof d === "number" ? d : N.time(new Date(d)); if (t !== t) throw new RangeError("Invalid time value"); return t; };
intl("DateTimeFormat", (o) => ({ r: { calendar: "gregory", numberingSystem: "latn", timeZone: o.timeZone || ZONE_NAMES[-N.dateFields(N.now(), false)[8]] || "UTC", ...(has(o, ["hour", "timeStyle"]) ? { hourCycle: "h12", hour12: true } : {}), ...o } }), {
  get format() { return (d) => dateParts(stamp(d), this[own].o).map((p) => p.value).join(""); }, formatToParts(d) { return dateParts(stamp(d), this[own].o); },
  formatRange(a, b) { return `${this.format(a)} – ${this.format(b)}`; }, formatRangeToParts(a, b) { return [...this.formatToParts(a), { type: "literal", value: " – " }, ...this.formatToParts(b)]; },
});
const plural = (n, o) => (o.type === "ordinal" ? (n % 10 === 1 && n % 100 !== 11 ? "one" : n % 10 === 2 && n % 100 !== 12 ? "two" : n % 10 === 3 && n % 100 !== 13 ? "few" : "other") : n === 1 ? "one" : "other");
intl("PluralRules", (o) => ({ r: { type: "cardinal", pluralCategories: o.type === "ordinal" ? ["few", "one", "two", "other"] : ["one", "other"], ...o } }), { select(n) { return plural(+n, this[own].o); } });
intl("Collator", (o) => ({ r: { usage: "sort", sensitivity: "variant", ignorePunctuation: false, collation: "default", numeric: false, caseFirst: "false", ...o } }), { get compare() { const { o } = this[own]; const base = o.sensitivity === "base" || o.sensitivity === "accent"; return (a, b) => { a = `${a}`; b = `${b}`; if (base) { a = a.toLowerCase(); b = b.toLowerCase(); } if (o.numeric) { const x = a.split(/(\d+)/), y = b.split(/(\d+)/); for (let i = 0; i < x.length && i < y.length; i++) { const c = i % 2 ? x[i] - y[i] : x[i].localeCompare(y[i]); if (c) return Math.sign(c); } return Math.sign(x.length - y.length); } return a.localeCompare(b); }; } });
intl("RelativeTimeFormat", (o) => ({ r: { style: "long", numeric: "always", numberingSystem: "latn", ...o } }), { format(n, unit) { unit = `${unit}`.replace(/s$/, ""); const { o } = this[own]; if (o.numeric === "auto") { const w = { day: { "-1": "yesterday", 0: "today", 1: "tomorrow" }, year: { "-1": "last year", 0: "this year", 1: "next year" }, month: { "-1": "last month", 0: "this month", 1: "next month" }, week: { "-1": "last week", 0: "this week", 1: "next week" }, second: { 0: "now" } }[unit]?.[n]; if (w) return w; } const v = Math.abs(n), short = { second: "sec.", minute: "min.", hour: "hr.", day: v === 1 ? "day" : "days", week: "wk.", month: "mo.", quarter: "qtr.", year: "yr." }[unit], u = o.style && o.style !== "long" ? short : v === 1 ? unit : unit + "s", t = formatNumber(v, {}); return n < 0 || Object.is(n, -0) ? `${t} ${u} ago` : `in ${t} ${u}`; }, formatToParts(n, u) { return [{ type: "literal", value: this.format(n, u) }]; } });
intl("ListFormat", (o) => ({ r: { type: "conjunction", style: "long", ...o } }), { format(l) { l = [...l]; const w = this[own].o.type === "disjunction" ? "or" : "and"; if (this[own].o.type === "unit") return l.join(", "); return l.length < 2 ? l.join("") : l.length === 2 ? `${l[0]} ${w} ${l[1]}` : `${l.slice(0, -1).join(", ")}, ${w} ${l[l.length - 1]}`; }, formatToParts(l) { return [...l].map((value) => ({ type: "element", value })); } });
intl("DisplayNames", (o) => ({ r: { ...o } }), { of(c) { const k = `${c}`; return { en: "English", es: "Spanish", fr: "French", de: "German", US: "United States", GB: "United Kingdom", USD: "US Dollar" }[k] || k; } });
intl("Segmenter", (o) => ({ r: { granularity: "grapheme", ...o } }), { segment(s) { s = `${s}`; const g = this[own].o.granularity, list = []; for (const m of s.matchAll(g === "word" ? /[\p{L}\p{N}_']+|\s+|[^\p{L}\p{N}_'\s]/gu : g === "sentence" ? /[^.!?]+[.!?]*\s*/gu : /\P{M}[\p{M}\u200d\ufe0f\u{1f3fb}-\u{1f3ff}]*(?:(?<=\u200d)\P{M}[\p{M}\u200d\ufe0f]*)*/gu)) list.push({ segment: m[0], index: m.index, input: s, ...(g === "word" ? { isWordLike: /[\p{L}\p{N}]/u.test(m[0]) } : {}) }); return { [S.iterator]() { return list[S.iterator](); }, containing(i = 0) { return list.find((x) => i >= x.index && i < x.index + x.segment.length); } }; } });
intl("Locale", (o, l) => ({ r: {} }), { get language() { return this[own].l.split("-")[0]; }, get region() { return this[own].l.split("-").find((p, i) => i && /^([A-Z]{2}|\d{3})$/.test(p)); }, get baseName() { return this[own].l; }, toString() { return this[own].l; }, maximize() { return this; }, minimize() { return this; } });

/* ---------- typed arrays ---------- */
const buffers = ArrayBuffer.prototype;
def(buffers, { get byteLength() { return N.bufferSize(this); }, slice(a, b) { const n = N.bufferSize(this); a = place(a, n, 0); return N.bufferSlice(this, a, Math.max(a, place(b, n, n))); }, get maxByteLength() { return N.bufferSize(this); }, get resizable() { return false; }, get detached() { return gone.has(this); }, transfer(n) { return moved(this, n); }, transferToFixedLength(n) { return moved(this, n); } });
const gone = new WeakSet(), moved = (b, n) => { const size = N.bufferSize(b); if (gone.has(b)) throw new TypeError("The buffer is detached"); n = n === undefined ? size : place(n, Infinity, 0); const to = N.bufferSlice(b, 0, Math.min(n, size)), out = n > size ? new ArrayBuffer(n) : to; if (out !== to) new Uint8Array(out).set(new Uint8Array(to)); detach(b); return out; }, detach = (b) => { gone.add(b); N.detach(b); };
def(ArrayBuffer, { isView(v) { return N.viewAbout(v) !== undefined; }, get [S.species]() { return this; } }); tag(buffers, "ArrayBuffer");
const SIZES = [1, 1, 1, 2, 2, 4, 4, 4, 8, 8, 8], KINDS = ["Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array", "Uint16Array", "Int32Array", "Uint32Array", "Float32Array", "Float64Array", "BigInt64Array", "BigUint64Array"];
const TypedArray = function TypedArray() { fail("Abstract class TypedArray not directly constructable"); };
const T = TypedArray.prototype, about = (v) => N.viewAbout(v) || fail("this is not a typed array"), CTORS = [];
const like = (v, n) => { const C = v.constructor; return new (isFn(C) && C.BYTES_PER_ELEMENT ? C : CTORS[about(v)[3]])(n); };
KINDS.forEach((name, kind) => {
  const size = SIZES[kind], C = { [name]: function (a, at, n) {
    if (!new.target) fail(`Constructor ${name} requires 'new'`); let v;
    if (!isObj(a)) { const len = a === undefined ? 0 : whole(a); if (len < 0) throw new RangeError(`Invalid typed array length: ${a}`); v = N.view(new ArrayBuffer(len * size), kind, 0, len); }
    else if (N.classOf(a) === "ArrayBuffer") v = N.view(a, kind, whole(at), n);
    else { const from = N.viewAbout(a) ? a : a[S.iterator] ? [...a] : a, len = lengthOf(from); v = N.view(new ArrayBuffer(len * size), kind, 0, len); if (N.viewAbout(a)) N.viewCopy(v, 0, 0, len, a); else for (let i = 0; i < len; i++) v[i] = from[i]; }
    setPrototypeOf(v, new.target.prototype); return v;
  } }[name];
  named(C, name); setPrototypeOf(C, TypedArray); setPrototypeOf(C.prototype, T); CTORS[kind] = C;
  for (const o of [C, C.prototype]) defineProperty(o, "BYTES_PER_ELEMENT", { value: size }); def(C.prototype, { constructor: C }); make(name, C);
});
def(T, each);
def(T, {
  get length() { const v = N.viewAbout(this); return v ? v[2] : 0; }, get byteLength() { const v = about(this); return v[2] * SIZES[v[3]]; }, get byteOffset() { return about(this)[1]; }, get buffer() { return about(this)[0]; },
  get [S.toStringTag]() { const v = N.viewAbout(this); return v && KINDS[v[3]]; }, [S.iterator]: T.values,
  set(a, at) { at = whole(at); const n = lengthOf(a); if (at < 0 || at + n > this.length) throw new RangeError("offset is out of bounds"); if (N.viewAbout(a)) N.viewCopy(this, at, 0, n, a); else for (let i = 0; i < n; i++) this[at + i] = a[i]; },
  subarray(a, b) { const v = about(this), n = v[2]; a = place(a, n, 0); b = Math.max(a, place(b, n, n)); const C = isFn(this.constructor) ? this.constructor : CTORS[v[3]]; return new C(v[0], v[1] + a * SIZES[v[3]], b - a); },
  slice(a, b) { const n = this.length; a = place(a, n, 0); b = Math.max(a, place(b, n, n)); const out = like(this, b - a); N.viewCopy(out, 0, a, b, this); return out; },
  fill(v, a, b) { const n = this.length; a = place(a, n, 0); b = place(b, n, n); for (let i = a; i < b; i++) this[i] = v; return this; },
  map(f, on) { const n = this.length, out = like(this, n); for (let i = 0; i < n; i++) out[i] = apply(f, on, [this[i], i, this]); return out; },
  filter(f, on) { const l = apply(A.filter, this, [f, on]), out = like(this, l.length); for (let i = 0; i < l.length; i++) out[i] = l[i]; return out; },
  indexOf(v, i) { return apply(A.indexOf, this, i === undefined ? [v] : [v, i]); }, lastIndexOf(...a) { return apply(A.lastIndexOf, this, a); }, includes(v, i) { return apply(A.includes, [...this], [v, i]); }, join(s) { return apply(A.join, this, [s]); },
  reverse() { const l = [...this].reverse(); this.set(l); return this; }, sort(by) { const l = sorted([...this], by || ((a, b) => (a < b ? -1 : a > b ? 1 : 0))); this.set(l); return this; },
  copyWithin(to, a, b) { const n = this.length; to = place(to, n, 0); a = place(a, n, 0); b = place(b, n, n); N.viewCopy(this, to, a, b, this); return this; },
  toString() { return this.join(","); }, toLocaleString() { return this.join(","); }, toReversed() { return this.slice().reverse(); }, toSorted(by) { return this.slice().sort(by); }, with(i, v) { const out = this.slice(); out[i < 0 ? out.length + i : i] = v; return out; },
});
def(TypedArray, { from(l, f, on) { l = Array.from(l, f, on); return new this(l); }, of(...l) { return new this(l); }, get [S.species]() { return this; } });
share("DataView", class DataView { constructor(b, at, n) { if (N.classOf(b) !== "ArrayBuffer") fail("First argument to DataView constructor must be an ArrayBuffer"); const v = N.view(b, 11, whole(at), n); setPrototypeOf(v, new.target.prototype); return v; } });
def(DataView.prototype, { get buffer() { return about(this)[0]; }, get byteLength() { return about(this)[2]; }, get byteOffset() { return about(this)[1]; } }); tag(DataView.prototype, "DataView");
["Int8", "Uint8", "", "Int16", "Uint16", "Int32", "Uint32", "Float32", "Float64", "BigInt64", "BigUint64"].forEach((n, k) => { if (n) def(DataView.prototype, { ["get" + n](at, little) { return N.viewData(this, k, at, little); }, ["set" + n](at, v, little) { N.viewData(this, k, at, little, v); } }); });
share("SharedArrayBuffer", undefined); delete global.SharedArrayBuffer;

/* ---------- copies of data ---------- */
make("structuredClone", { structuredClone(v) {
  const seen = new Map(), copy = (v) => {
    if (!isObj(v)) { if (typeof v === "symbol") no(v); return v; } if (seen.has(v)) return seen.get(v);
    const put = (o) => { seen.set(v, o); return o; }, k = N.classOf(v);
    if (k === "Date") return put(new Date(N.time(v))); if (k === "RegExp") return put(new RegExp(v)); if (k === "Boxed") return put(Object(N.unbox(v)));
    if (k === "ArrayBuffer") return put(v.slice(0)); if (k === "View") return put(new (v.constructor)(copy(v.buffer), v.byteOffset, v.length ?? v.byteLength));
    if (k === "Map") { const o = put(new Map()); for (const [a, b] of [...v]) o.set(copy(a), copy(b)); return o; } if (k === "Set") { const o = put(new Set()); for (const a of [...v]) o.add(copy(a)); return o; }
    if (k !== "Array" && k !== "Object") no(v);
    if (v instanceof Error) { const o = put(Object.create(({ TypeError, RangeError, SyntaxError, ReferenceError }[v.name] || Error).prototype)); def(o, { message: v.message, stack: v.stack }); return o; }
    const o = put(k === "Array" ? new Array(v.length) : {}); for (const n of Object.keys(v)) o[n] = copy(v[n]); return o;
  }, no = (v) => { const e = new Error(`${typeof v === "function" ? "a function" : "this"} could not be cloned.`); e.name = "DataCloneError"; throw e; };
  return copy(v);
} }.structuredClone);
N.library({ asyncFrom, detach, import() { return Promise.reject(new TypeError("import() has no modules here")); }, def, tag, share, make, own, walk, arrayWalk, S, N });
