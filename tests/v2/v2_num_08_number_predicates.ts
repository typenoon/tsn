export {};

// Arithmetic gives the predicates a number, even for a missing element.
function classify(xs: Float64Array) {
  for (let i = 0; i <= xs.length; i++) {
    const x = xs[i] * 1;
    console.log(x, Number.isFinite(x), Number.isNaN(x), Number.isInteger(x));
  }
}
classify(new Float64Array([0, -0, 1.25, -3, Number.MIN_VALUE, 2 ** 53, Number.MAX_VALUE, Infinity, -Infinity, NaN]));

// The Number methods never coerce. In particular, undefined itself isn't NaN.
const obj = { valueOf() { throw new Error("coerced"); } };
for (const x of [undefined, null, false, "1", 1n, Symbol(), obj, new Number(1), NaN, 3]) {
  console.log(Number.isFinite(x), Number.isNaN(x), Number.isInteger(x));
}
