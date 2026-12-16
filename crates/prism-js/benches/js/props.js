// Property access: read and write fields on 1,000 objects of one shape,
// 2,000 times over. Expected result: 996000000.
const points = [];
for (let i = 0; i < 1000; i++) {
  points.push({ x: i, y: 2 * i, hits: 0 });
}
let sum = 0;
for (let round = 0; round < 2000; round++) {
  for (let i = 0; i < points.length; i++) {
    const p = points[i];
    p.hits += 1;
    sum += p.x + p.y - p.hits + round - round;
  }
}
sum;
