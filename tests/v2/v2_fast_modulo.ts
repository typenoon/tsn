export {};

// A full byte can bring the first sum to 2d-1. The next update uses its
// remainder, so this also exercises a second loop-carried dependency.
function fold(bytes: Uint8Array, start: number, end: number, a: number, b: number) {
  for (let i = start; i < end; i++) {
    a = (bytes[i] + a) % 255;
    b = (b + a) % 254;
  }
  console.log(a, b, Object.is(a, -0), Object.is(b, -0));
}
const bytes = new Uint8Array([33, 255, 254, 1, 0, 62, 241, 53]).subarray(1);
for (const seed of [0, 1, 254, 255, 510, 513, -0, -510, -539.5, 253.5, NaN, Infinity, 2 ** 49]) {
  fold(bytes, 0, 1, seed, 253);
  fold(bytes, 0, bytes.length, seed, seed);
}
// A miss on the first read must not turn a NaN into a number on re-entry.
fold(bytes, -1, bytes.length, 1, 2);
fold(bytes, 0, bytes.length + 1, 1, 2);
fold(bytes, 0, 0, -0, -0);
fold(bytes, 3, 4, -255, -254);

// With a smaller divisor, subtracting once could leave the result equal
// to the modulus. A reset on a different incoming edge breaks induction.
function wrap(a: number, reset: boolean) {
  for (let i = 0; i < bytes.length; i++) {
    if (reset && i === 1) {
      a = 3000;
      continue;
    }
    a = (a + bytes[i]) % 257;
  }
  return a;
}
function narrow(a: number) {
  for (let i = 0; i < bytes.length; i++) a = (a + bytes[i]) % 254;
  return a;
}
console.log(wrap(256, false), wrap(256, true), narrow(253));
