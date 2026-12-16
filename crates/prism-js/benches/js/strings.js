// String building: 200,000 small appends, then a few reads.
// Expected result: 2577772.
let s = '';
for (let i = 0; i < 200000; i++) {
  s += i + ',';
}
s.length + s.indexOf('199999') - s.charAt(0).length;
