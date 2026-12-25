export {};

function scatter(ids: Uint32Array, src: Float32Array, out: Float32Array) {
  let total = 0;
  for (let j = 0; j < ids.length; j += 3) {
    const a = ids[j] * 3, b = ids[j + 1] * 3, c = ids[j + 2] * 3;
    const r = 1 / (src[b] - src[c]);
    if (!Number.isFinite(r)) continue;
    total += a;
    out[b] += r;
    out[a] += r; // a miss here must not repeat the previous store
  }
  return total;
}

const src = new Float32Array([5, 0, 0, 1, 0, 0, 3]);
// Wide products must neither change sign nor wrap to a valid destination.
const ids = new Uint32Array([1, 0, 2, 0, 1, 1, 0xffffffff, 0, 2, 0x55555556, 0, 2, 2, 1, 0]);
for (const n of [0, 1, 2, 3, 13, 14, 15]) {
  const part = ids.subarray(0, n);
  const out = new Float32Array(7);
  console.log(scatter(part, src, out), out.join());
  if (n % 3) {
    const j = n - n % 3;
    console.log(part[j + 1], part[j + 2], part[j + 1] * 3, part[j + 2] * 3);
  }
}

// Indexed operations use the view's internal bounds, even with a shadowed
// length. Growing the memory detaches the old view, including its offset.
const mem = new WebAssembly.Memory({ initial: 1, maximum: 2 });
const dst = new Float32Array(mem.buffer, 4, 7);
Object.defineProperty(dst, "length", { value: 1 });
console.log(scatter(ids, src, dst), dst.length, dst[3]);
mem.grow(1);
console.log(scatter(ids, src, dst), dst.length, dst[3]);
