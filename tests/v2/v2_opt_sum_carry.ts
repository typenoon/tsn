// A numeric sum can stay unboxed across turns. An exit needs the current
// value, including its sign, before the next addition can run user code.
export {};

function accumulate(xs: any, start: any, n: number, cutoff: number) {
  let total = start;
  for (let i = 0; i < n; ++i) {
    total += xs[i];
    if (total > cutoff) return ["bound", i, typeof total, String(total)];
  }
  return ["end", typeof total, String(total), Object.is(total, -0)];
}

const events: string[] = [];
const rare = { valueOf() { events.push("value"); return 2; } };
const fail = { valueOf() { events.push("fail"); throw Error("stop"); } };
const getter = { 0: 0.25, 2: 3 };
Object.defineProperty(getter, 1, { get() { events.push("getter"); return "4"; } });
for (const [a, s, n, c] of [
  [new Uint32Array([0xffffffff, 4, 0]), 1, 3, Infinity],
  [new Float64Array([0.75, 2.25, 3, 4]), 0.5, 4, 2],
  [[1, 2.5, 3], 0, 3, 1e9],
  [new Float64Array([0.25, NaN, 1]), 1.25, 3, Infinity],
  [[Infinity, -Infinity], -1, 2, Infinity],
  [[0.1, 0.2, 0.3], 0, 3, 10],
  [[-0, -0], -0, 2, 100],
  [[7], -0, 0, 100],
  [[2, 4, 6], "3", 3, 1e9],
  [[1, 2, "z", 5], 0, 4, 1e9],
  [[3.5, rare, 1], 1, 3, 100],
  [[0.5, fail], 1, 2, 1e9],
  [[2, 3, , 7], 1.3, 4, 100],
  [new Int16Array([2, -3]), 4.5, 3, 100],
  [getter, 1, 3, 9999],
  [[1.25, Number.MAX_SAFE_INTEGER, 2], 0, 3, Infinity],
  [[2.5, 2, 5.75], 0.25, 3, Infinity],
] as any[]) {
  try { console.log(JSON.stringify(accumulate(a, s, n, c))); }
  catch (e) { console.log("caught", String(e)); }
}
console.log(events.join("|"));

// The second sum consumes this turn's first sum, including on early exits.
function pair(xs: any, n: number, a: any, b: any) {
  for (let i = 0; i < n; ++i) {
    a += xs[i];
    b += a;
    if (b > 1000) break;
  }
  return [String(a), String(b), Object.is(a, -0)];
}
console.log(JSON.stringify(pair(new Float64Array([0.25, 1.5, 2.25]), 3, 0.25, -0)));
console.log(JSON.stringify(pair([1, 0.5, "x", 9], 4, 0.25, -0)));
console.log(JSON.stringify(pair([0.5, Number.MAX_SAFE_INTEGER, 2], 3, 0.25, -0)));
