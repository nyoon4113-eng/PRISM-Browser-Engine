function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
console.log(fib(20));
let s = "";
for (let i = 0; i < 5; i++) s += i;
console.log(s, s.length, `t${1+1}x`);
var o = { a: 1, b: "x", c: [1, , 3], d: { e: null } };
console.log(o, [1, 2, 3], typeof o, typeof undefinedVar);
const fs = [];
for (let i = 0; i < 3; i++) fs.push(() => i);
console.log(fs[0](), fs[1](), fs[2]());
function counter() { let c = 0; return function () { return ++c; }; }
const k = counter(); k(); k();
console.log(k());
try { null.x } catch (e) { console.log(e.message, e instanceof TypeError) }
function f() { try { return 1 } finally { console.log("fin") } }
console.log(f());
outer: for (var i = 0; i < 3; i++) { for (var j = 0; j < 3; j++) { if (j == 1) continue outer; if (i == 2) break outer; console.log(i, j) } }
switch (3) { case 1: console.log("one"); case 3: console.log("three"); case 4: console.log("four"); break; default: console.log("d") }
console.log(Math.max(1, 5, 3), Math.round(2.5), Math.round(-2.5), parseInt("42px"), parseFloat("3.5e1"), 0.1 + 0.2, 1/3, -0, 1e21);
console.log("abc".charAt(1), "hello".indexOf("l"), "hello".slice(-3), [1,2,3].indexOf(2), [1,2].pop());
function P(x) { this.x = x } P.prototype.get = function () { return this.x }; console.log(new P(7).get(), new P(1) instanceof P);
console.log(String(12), Number("  3 "), Boolean(""), isNaN("x"), 7 % 3, 2 ** 10, -7 >> 1, -7 >>> 28, 5 & 3, null ?? "dflt", 0 || "or", 1 && "and");
let x = 1; x += 2; x **= 2; console.log(x, x++, ++x, x);
console.log([1,2,3] + "", {} + "", "5" * "2", "5" + 2, 5 - "2", true + 1, null + 1, undefined + 1, "a" < "b", 2 < "10");
