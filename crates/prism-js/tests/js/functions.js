function add(a, b) { return a + b; }
console.log(add(1, 2), add(1), add(1, 2, 3), add.length, add.name);
const sq = x => x * x, sum = (a, b) => { return a + b; }, none = () => {};
console.log(sq(5), sum(2, 3), none(), sq.name, (() => 1).name);
const fe = function named(n) { return n ? n * named(n - 1) : 1; }; console.log(fe(5), fe.name);
console.log(hoisted()); function hoisted() { return "hoisted"; }
function make() { let count = 0; return { inc() { return ++count; }, get: () => count }; }
const m1 = make(), m2 = make(); m1.inc(); m1.inc(); m2.inc(); console.log(m1.get(), m2.get());
function adder(x) { return y => z => x + y + z; } console.log(adder(1)(2)(3));
const fns = []; for (var i = 0; i < 3; i++) fns.push(() => i); console.log(fns.map ? "" : "", fns[0](), fns[2]());
const lets = []; for (let i = 0; i < 3; i++) { lets.push(() => i); } console.log(lets[0](), lets[1](), lets[2]());
let shared = 0; const setS = v => { shared = v; }; setS(9); console.log(shared);
function outer() { var x = "o"; function inner() { return x; } x = "changed"; return inner(); } console.log(outer());
function rec(n) { return n <= 1 ? 1 : n * rec(n - 1); } console.log(rec(10), rec(20));
function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); } console.log(fib(15));
const obj = { v: 3, get() { return this.v; }, arrow: () => typeof this }; console.log(obj.get(), obj.arrow());
function Pt(x, y) { this.x = x; this.y = y; } Pt.prototype.len = function () { return Math.sqrt(this.x * this.x + this.y * this.y); };
const p = new Pt(3, 4); console.log(p.len(), p instanceof Pt, p.constructor === Pt, p);
function ctorReturns() { this.a = 1; return { b: 2 }; } console.log(new ctorReturns());
console.log(add.call(null, 4, 5), typeof Function.prototype.call);
function argsLen(a, b, c) { return [a, b, c]; } console.log(argsLen(1));
(function () { console.log("iife"); })();
const deep = n => n === 0 ? 0 : 1 + deep(n - 1); console.log(deep(500));
