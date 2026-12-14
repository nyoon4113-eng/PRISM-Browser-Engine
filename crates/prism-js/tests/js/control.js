let out = [];
for (let i = 0; i < 5; i++) { if (i % 2) out.push(i); else if (i === 4) out.push("four"); else out.push("e" + i); }
console.log(out.join(","));
let n = 0; while (n < 3) n++; console.log(n);
do { n-- } while (n > 0); console.log(n);
do n++; while (false); console.log(n);
for (;;) { if (++n > 5) break; } console.log(n);
for (var k = 0; k < 10; k++) { if (k < 8) continue; console.log("k", k); }
console.log(k);
lbl: { console.log("in"); break lbl; }
a: for (let i = 0; i < 3; i++) { b: for (let j = 0; j < 3; j++) { if (j === 2) continue a; if (i === 2) break a; console.log(i, j); } }
function sw(x) { switch (x) { case 1: return "one"; case "1": return "string one"; case 2: case 3: return "two or three"; default: return "other"; case 4: return "four"; } }
console.log(sw(1), sw("1"), sw(3), sw(4), sw(9));
function fall(x) { let r = ""; switch (x) { default: r += "d"; case 1: r += "1"; break; case 2: r += "2"; } return r; }
console.log(fall(1), fall(2), fall(7));
switch (1) { case 1: let v = "scoped"; console.log(v); }
let w = 0; while (true) { w++; if (w === 2) continue; if (w > 4) break; } console.log(w);
if (0) console.log("no"); else console.log("yes");
let r = 0; for (let i = 0, j = 10; i < j; i += 2, j -= 2) r += i * j; console.log(r);
const cmp = [];
const pairs = [[1, 2], [2, 2], [NaN, 1], ["a", "b"], ["10", 9], [null, 0]];
for (let i = 0; i < pairs.length; i++) {
  const a = pairs[i][0], b = pairs[i][1];
  let s = "";
  if (a < b) s += "<"; if (a <= b) s += "l"; if (a > b) s += ">"; if (a >= b) s += "g";
  if (!(a < b)) s += "!<"; if (!(a <= b)) s += "!l"; if (!(a > b)) s += "!>"; if (!(a >= b)) s += "!g";
  let t = ""; while (a <= b) { t += "w"; break; } while (a >= b) { t += "W"; break; }
  cmp.push(s + t);
}
console.log(cmp.join(" "));
