// Fixes from the Dec 14 review. Each line printed must match Node 22.
var a = 1;
console.log(a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a+a);
var x = 1;
x = (x + 1) + x + (x = 5) + x;
console.log(x, 1 + 2 + "a" + 3 + 4);
var far = [];
far[100000] = 1;
console.log(far.length, far[100000], 100000 in far);
far.push(2);
console.log(far.length, far[100001], far[0]);
far.length = 2;
console.log(far.length, far[100000]);
console.log(new String("ab").length, Array.prototype.join.call({ length: 2, 0: "p", 1: "q" }, "-"));
function tryIt(f) {
  try { return f(); } catch (e) { return "threw " + e.name; }
}
console.log(tryIt(function () { return new Math.abs(-1); }));
console.log(tryIt(function () { return new console.log("x"); }));
function F() {}
F.prototype = 5;
console.log(tryIt(function () { return {} instanceof F; }), tryIt(function () { return 1 instanceof F; }));
// Counting loops: the update and the test run as one instruction.
var seen = [];
for (let i = 0; i < 10; i++) {
  if (i === 2) continue;
  if (i === 7) break;
  seen.push(i);
}
console.log(seen.join(","));
var n = 3, count = 0;
for (var k = 0; k < n; k++) { count++; if (k === 0) n = 5; }
console.log(count, k);
for (var s = "1"; s < 4; s++) console.log(typeof s, s);
for (var z = 5; z < 3; z++) console.log("never");
console.log(z);
// return c ? a : b is compiled as two returns.
function pick(c) { return c ? "yes" : c === 0 ? "zero" : "no"; }
console.log(pick(1), pick(0), pick(null));
function guarded(c) {
  try { return c ? "a" : "b"; } finally { console.log("finally", c); }
}
console.log(guarded(true), guarded(false));
function inLoop() { for (let i = 0; i < 3; i++) { if (i === 1) return i > 0 ? i : -1; } }
console.log(inLoop());
