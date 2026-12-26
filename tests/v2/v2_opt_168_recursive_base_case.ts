export {};

// Exercise both branch directions. The base case returns the argument
// and the recursive arm combines two or three results.
function fib(n: number): number {
  if (n < 2) return n;
  return fib(n - 1) + fib(n - 2);
}

function tri(n: number): number {
  if (n > 2) return tri(n - 1) + tri(n - 2) + tri(n - 3);
  return n;
}

for (let i = 0; i <= 10; i++) console.log(i, fib(i), tri(i));
