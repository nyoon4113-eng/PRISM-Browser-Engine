// What JavaScript gained since 2015.
class A {
  #x = 1; static n = 5; y = this.#x + 1; ["k" + 1] = 2;
  static { this.made = "block"; }
  get x() { return this.#x; } set x(v) { this.#x = v; }
  #hidden() { return "hidden" + this.#x; } show() { return this.#hidden() + (#x in this); }
  static make() { return new this(); } m() { return "A.m"; }
}
class B extends A { constructor() { super(); this.z = 3; } m() { return super.m() + "B"; } static make() { return super.make(); } }
const b = new B(); b.x = 9;
console.log(b.x, b.y, b.z, b.k1, b.m(), b.show(), B.make() instanceof B, B.n, A.made, typeof A, A.name);
try { A(); } catch (e) { console.log(e.name, e.message); }
try { new (class extends A { constructor() { } })(); } catch (e) { console.log(e.name); }
class Else extends A { constructor() { return { other: 1 }; } } console.log(new Else().other);
class List extends Array { last() { return this[this.length - 1]; } } const l = new List(); l.push(4, 5); console.log(l.last(), l.length, l instanceof Array);
class Bad extends TypeError { constructor(m) { super(m); this.code = 7; } } try { throw new Bad("oops"); } catch (e) { console.log(e.message, e.code, e instanceof TypeError, e instanceof Bad); }

const { a, q: [s, , t = 8] = [], ...rest } = { a: 1, q: [2, 3], b: 2, c: 3 }; console.log(a, s, t, rest);
function f({ q = 5, w: [e, r] = [1, 2] } = {}, ...more) { return [q, e, r, more, arguments.length, f.length]; }
console.log(f(undefined, 7, 8), f({ q: 1 })); let u = 1, v = 2; [u, v] = [v, u]; console.log(u, v);
console.log([...[1, 2], ...new Set([3, 3, 4]), ..."hé"], Math.max(...[1, 5, 3]), new Date(...[2020, 1, 2]).getFullYear());
const base = { hi() { return "base"; } }, kid = { __proto__: base, hi() { return super.hi() + "!"; }, get v() { return 7; }, ["c" + 1]: 2, async *z() { } };
console.log(kid.hi(), kid.v, kid.c1, Object.keys(kid), { ...kid, extra: 1 }.extra);

function* g() { try { const x = yield 1; console.log("got", x); yield* [2, 3]; return 4; } finally { console.log("fin"); } }
console.log([...g()]); const it = g(); it.next(); it.next("hey"); console.log(it.return(8), it.next());
function* inner() { try { yield "a"; yield "b"; } catch (e) { yield "caught " + e; } return "end"; } function* outer() { console.log("inner gave", yield* inner()); }
const o = outer(); console.log(o.next().value, o.throw("T").value, o.next().done);
for (const [k, v] of Object.entries({ p: 1, o: 2 })) console.log(k, v); for (const k in Object.create({ m: 1 }, { n: { value: 2, enumerable: true } })) console.log(k);
const closes = { [Symbol.iterator]() { return { next: () => ({ value: 1, done: false }), return() { console.log("closed"); return {}; } }; } };
for (const x of closes) break; const [first] = closes; (() => { for (const x of closes) return x; })(); try { for (const x of closes) throw 1; } catch { }
outside: for (const i of [1, 2, 3]) { for (const j of [1, 2]) { if (j == 2) continue outside; if (i == 3) break outside; console.log(i, j); } }
const fns = []; for (const i of [1, 2]) fns.push(() => i); console.log(fns.map((h) => h()));

console.log(null?.x, undefined?.[1], ({ a: { b() { return this.c; }, c: 4 } }).a?.b?.(), kid.nope?.(), delete rest.b, rest, delete null?.x);
const tagged = (p, ...v) => p.raw.join("|") + v.join(); console.log(tagged`a\n${1}b${2}`, String.raw`\u0041${3}`);
console.log(10n ** 20n, typeof 1n, 7n / 2n, -(3n), 2n > 1, 5n == 5, 0x1fn); try { 1n + 1; } catch (e) { console.log(e.name); }
console.log("a-b-c".replace(/-(\w)/g, (_, c) => c.toUpperCase()), "x1y22".match(/\d+/g), /(?<y>\d{4})/.exec("in 2026").groups.y, "a,b;c".split(/[,;]/), "aXbX".replaceAll("X", "$&!"), /^\p{L}+$/u.test("né"));
const re = /a(b)?/y; re.lastIndex = 1; console.log(re.test("xa"), re.lastIndex, [..."a1b2".matchAll(/[a-z](\d)/g)].map((m) => m[1] + m.index), "2020-01".replace(/(\d+)-(\d+)/, "$2/$1"));
const m = new Map([[1, "a"], ["k", 2]]); m.set(NaN, 3); console.log(m.size, m.get(NaN), [...m.keys()], [...new Set([1, 2, 1])].length, new WeakMap([[m, 1]]).get(m)); m.forEach((v, k) => console.log(k, v));
const p = new Proxy({ z: 1 }, { get: (t, k) => k in t ? t[k] : "P" + String(k), has: () => true, deleteProperty() { console.log("del"); return true; } }); console.log(p.foo, p.z, "zz" in p, delete p.z);
const sym = Symbol("s"); console.log({ [sym]: 1 }[sym], sym.toString(), sym.description, typeof sym, Symbol.for("a") === Symbol.for("a"));
console.log(JSON.stringify({ a: [1, { b: "x\n" }], u: undefined, n: null, d: new Date(0), t: { toJSON: () => "T" } }), JSON.parse('{"a":[1,2,{"b":null}]}', (k, v) => v === 2 ? 20 : v), JSON.stringify([1, [2]], null, 2));
console.log([3, 1, 2].sort(), [3, 1, 10].sort((a, b) => b - a), [1, [2, [3]]].flat(Infinity), [1, 2, 3].findLast((x) => x < 3), Object.fromEntries([["a", 1]]), Array.from({ length: 3 }, (_, i) => i * i), [1, 2, 3].at(-1), [1, 2, 3, 4].includes(3));
console.log((255).toString(16), (0.1).toString(3).slice(0, 12), (1.005).toFixed(2), (1234.5678).toFixed(1), (0.00001).toPrecision(1), 1e21 + "", (25).toString(36), Number("0x1f"), Math.hypot(3, 4), Math.clz32(1), Math.fround(5.5));
console.log(new Uint8Array([1, 300, -1]).join(), new Float32Array([1.5]).byteLength, [...new Uint16Array(new Uint8Array([1, 1]).buffer)], new DataView(new ArrayBuffer(8)).getInt32(0));
let log = "x"; log ||= "y"; log &&= "z"; let nul = null; nul ??= 5; console.log(log, nul, 2 ** 10, [1, 2, 3].reduce((a, b) => a + b));
console.log(new Date(Date.UTC(2026, 11, 26, 1, 2, 3)).toISOString(), Date.parse("2026-12-26T00:00:00Z"), new Date("2026-02-30x").getTime(), new Date(2020, 0, 31).getMonth());
Object.freeze(rest); rest.new = 1; console.log(Object.isFrozen(rest), rest.new, (function () { "use strict"; try { rest.c = 1; } catch (e) { return e.name; } })(), (function () { "use strict"; return this; })());

console.log("sync end");
const say = (x) => console.log("then", x), later = (v) => new Promise((r) => r(v));
(async () => { console.log("async start"); const v = await Promise.all([1, later(2), later(later(3))]); console.log("all", v); return "ret"; })().then(say);
(async () => { try { await Promise.reject(new TypeError("no")); } catch (e) { console.log(e.name, e.message); } finally { console.log("finally"); } })();
(async () => { for await (const x of (async function* () { yield 1; await 0; yield* [2, later(3)]; })()) console.log("aw", x); })();
Promise.any([Promise.reject(1), later("any")]).then(say); Promise.race([later("race"), later(0)]).then(say); Promise.allSettled([Promise.reject(1), 2]).then((r) => say(r.map((x) => x.status)));
Promise.resolve(1).then(() => { throw new Error("E"); }).catch((e) => say(e.message)).finally(() => say("done")); queueMicrotask(() => console.log("micro"));
import("nowhere:at-all").catch(() => 0);
