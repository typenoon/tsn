export {};

// A new view still inherits patches to its prototype. The length fast
// path must not skip the getter, its side effects, or its exceptions.
let hits = 0;
function read(x: number): number {
  const arr = new Float32Array(2);
  arr[1] = x;
  return arr[1] + arr.length;
}
console.log(read(5), hits);
Object.defineProperty(Float32Array.prototype, 'length', {
  get() {
    hits++;
    return 73;
  },
  configurable: true
});
console.log(read(5), hits);
Object.defineProperty(Float32Array.prototype, "length", {
  get() {
    hits++;
    throw new Error("patched");
  }
});
try { console.log(read(5)); }
catch (error) { console.log((error as Error).message, hits); }
console.log(new Uint16Array(3).length);
