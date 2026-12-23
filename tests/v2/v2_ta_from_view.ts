// tsn-opt: -seal
// This test writes @@iterator on both concrete and shared built-in prototypes.
export {};
// Same-kind copies cover only the view, own their storage and keep the raw float bits.
const words = new Uint32Array([1, 0x7f812345, 0x80000000, 0xff800000, 2]);
const src = new Float32Array(words.buffer, 4, 3);
const dst = Float32Array.from(src);
words[1] = 0;
console.log(dst.length, dst.byteOffset, dst.buffer === src.buffer, new Uint32Array(dst.buffer).join(), 1 / dst[1]);
const u = new Uint32Array([0xffffffff, 2, 3]);
console.log(Uint32Array.from(u).join(), Int8Array.from(u).join(), BigInt64Array.from(new BigInt64Array([1n, -2n])).join());
// The mapper works on a snapshot. A user constructor receives the length.
console.log(Uint32Array.from(u, function(this: any, n, i) {
  if (!i) u[1] = 99;
  return n + this.add;
}, {add: 1}).join());
class Custom extends Uint32Array {
  constructor(n: number) { super(n); console.log("constructed", n); }
}
console.log(Custom.from(u) instanceof Custom);
function* replacement() { yield 11; yield 12; }
const key = Symbol.iterator;
for (const target of [u, Uint32Array.prototype, Object.getPrototypeOf(Uint32Array.prototype)]) {
  const prior = Object.getOwnPropertyDescriptor(target, key);
  console.log(Uint32Array.from(u).join());
  Object.defineProperty(target, key, {configurable: true, value: replacement});
  console.log(Uint32Array.from(u).join());
  if (prior) Object.defineProperty(target, key, prior);
  else delete target[key];
}
console.log(Uint32Array.from(u).join());
// The built-in iterator does not call an own values() or use a shadowing length.
const hidden = new Uint32Array([3, 5]);
const fail = () => { throw new Error("unexpected getter"); };
Object.defineProperty(hidden, "values", {get: fail});
Object.defineProperty(hidden, "length", {get: fail});
console.log(u.values === u[Symbol.iterator], Uint32Array.from(hidden).join(), Uint32Array.from(hidden, x => x + 1).join());
const mem = new WebAssembly.Memory({initial: 1, maximum: 2});
const detached = new Uint32Array(mem.buffer, 0, 3);
mem.grow(1);
try { console.log(Uint32Array.from(detached).length); }
catch (e) { console.log((e as Error).name); }
