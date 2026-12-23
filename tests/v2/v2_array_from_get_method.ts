export {};
// Array.from and the TypedArray.from fallback must not probe then re-read @@iterator.
for (const make of [(a: any) => Array.from(a), (a: any) => Uint8Array.from(a)]) {
  let reads = 0;
  const x = new Uint8Array([5, 6]);
  Object.defineProperty(x, Symbol.iterator, { get() {
    reads++;
    return function* (this: Uint8Array) { yield this[1]; yield reads; };
  } });
  console.log(make(x).join(), reads);
  const a = {0: 7, length: 1, get [Symbol.iterator]() { reads++; return null; }};
  console.log(make(a).join(), reads);
  Object.defineProperty(a, Symbol.iterator, {get() { throw new RangeError("iterator"); }});
  try { make(a); } catch (e) { console.log((e as Error).message); }
}
