// Calls: the classic recursive Fibonacci. Expected result: 832040.
function fib(n) {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}
fib(30);
