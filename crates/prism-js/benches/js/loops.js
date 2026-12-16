// Loops and arithmetic: 10 million steps. Expected result: 49999995000000.
let total = 0;
for (let i = 0; i < 1000; i++) {
  for (let j = 0; j < 10000; j++) {
    total += i * 10000 + j;
  }
}
total;
