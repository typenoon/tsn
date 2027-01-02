export {};
// MIR inlining (src/inline.rs): every kind of inlined call site and what the copy must keep

// plain functions, missing / extra arguments, nested inlining (add3 → add → id)
function id(x: any): any {
  return x;
}
function add(a: number, b: number): number {
  return id(a) + id(b);
}
function add3(a: number, b: number, c: number): number {
  return add(add(a, b), c);
}
function missing(a: any, b?: any): string {
  return typeof a + "/" + typeof b;
}
let s = 0;
for (let i = 0; i < 1000; i++) s += add3(i, 1, 2);
console.log("sum", s, missing(1), missing(1, "x"), (missing as any)(1, 2, 3));

// several returns, a loop inside the callee
function classify(n: number): string {
  if (n < 0) return "neg";
  if (n === 0) return "zero";
  let k = 0;
  while (n > 1) {
    n = n / 2;
    k++;
  }
  return "pos" + k;
}
console.log(classify(-3), classify(0), classify(1), classify(1024));

// closures: captured cells read and written by the inlined body
function counter() {
  let c = 0;
  const inc = (k: number) => {
    c += k;
    return c;
  };
  for (let i = 0; i < 10; i++) inc(i);
  return inc(0) + c;
}
console.log("counter", counter());

// `this`: method calls, an ordinary function called plainly (this undefined)
const obj = {
  base: 10,
  plus(x: number) {
    return this.base + x;
  },
};
let t = 0;
for (let i = 0; i < 5; i++) t += obj.plus(i);
function whoAmI(this: any) {
  return this === undefined ? "undefined this" : "some this";
}
console.log("this", t, whoAmI());

// exceptions: thrown inside the inlined callee, caught by the caller; try/catch/finally inside the callee
function check(x: number): number {
  if (x > 3) throw new Error("too big: " + x);
  return x * 2;
}
function guarded(x: number): string {
  try {
    return "ok " + check(x);
  } catch (e) {
    return "caught " + (e as Error).message;
  } finally {
    s++;
  }
}
function safeDiv(a: number, b: number): number {
  try {
    if (b === 0) throw new RangeError("div by zero");
    return a / b;
  } catch (e) {
    return -1;
  }
}
const log: string[] = [];
for (let i = 2; i < 6; i++) log.push(guarded(i));
console.log(log.join(", "), safeDiv(6, 3), safeDiv(1, 0), s);
let acc = 0;
for (let i = 0; i < 10; i++) {
  try {
    acc += check(i);
  } catch (e) {
    acc += 100;
  }
}
console.log("acc", acc);

// recursion is not unrolled; generators are not inlined
function fact(n: number): number {
  return n <= 1 ? 1 : n * fact(n - 1);
}
function* gen(n: number) {
  for (let i = 0; i < n; i++) yield i * i;
}
function useGen(): number {
  let r = 0;
  for (const v of gen(5)) r += v;
  return r;
}
console.log("fact", fact(10), "gen", useGen());

// a record returned from several places, used only through its fields: scalar replacement across the call
type Tok = { kind: number; end: number; value: number };
function next(src: number[], pos: number): Tok {
  if (pos >= src.length) return { kind: 0, end: pos, value: 0 };
  const c = src[pos];
  if (c >= 0) return { kind: 1, end: pos + 1, value: c };
  return { kind: 2, end: pos + 1, value: -c };
}
const src = [3, -4, 5, -6, 7];
let pos = 0;
let total = 0;
let prev: Tok | null = null;
while (true) {
  const tk = next(src, pos);
  if (tk.kind === 0) break;
  total += tk.kind === 1 ? tk.value : 10 * tk.value;
  pos = tk.end;
}
// a record kept past the next call (two alive at once)
let a1 = next(src, 0);
let a2 = next(src, 1);
console.log("tokens", total, a1.value, a2.value, a1.end + a2.end);
for (let i = 0; i < 3; i++) {
  const cur = next(src, i);
  if (prev !== null) total += prev.value - cur.value;
  prev = cur;
}
console.log("prev", total);

// an uncaught error thrown inside an inlined function keeps its location
function boom(x: number): number {
  if (x === 3) throw new TypeError("boom at " + x);
  return x;
}
let b = 0;
for (let i = 0; i < 5; i++) b += boom(i);
console.log(b);
// tsn-node-source-map
