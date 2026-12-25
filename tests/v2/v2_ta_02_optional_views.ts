export {};
// Skipping a view is legal. An actual access on a missing view must
// resume at that instruction without repeating earlier stores.
function fill(ids: Uint32Array, src: Float32Array, acc: Float32Array, out?: Float32Array | null) {
  let total = 0;
  for (let i = 0; i < ids.length; i++) {
    const j = ids[i] * 3;
    const v = src[j] + src[j + 1] + src[j + 2];
    total += v;
    acc[i] += v;
    if (v < 0) out![i] = v;
  }
  return total;
}

function read(ids: Uint32Array, acc: Float32Array, src?: Float64Array | null) {
  let total = 0;
  for (let i = 0; i < ids.length; i++) {
    const j = ids[i];
    acc[i] += j;
    if (j === 1) total += src![j];
  }
  return total;
}

function size(ids: Uint32Array, acc: Float32Array, src?: Float64Array | null) {
  let total = 0;
  for (let i = 0; i < ids.length; i++) {
    const j = ids[i];
    acc[i] += j;
    if (j === 1) total += src!.length + src![j];
  }
  return total;
}

const ids = new Uint32Array([0, 1, 2]);
const dst = new Float32Array(3);
const acc = new Float32Array(3);
for (const x of [3, -3]) {
  const src = new Float32Array([1, 1, 1, x, x, x, 7, 8, 9]);
  for (const out of [dst, undefined, null, new Float32Array(0), new Float32Array(1)]) {
    acc.fill(0);
    try { console.log(fill(ids, src, acc, out)); } catch (e) { console.log(e instanceof TypeError); }
    console.log(acc.join(), out?.join());
  }
}
for (const src of [new Float64Array([2, 4]), new Float64Array(0), null, undefined]) {
  for (const keys of [new Uint32Array([2, 0]), ids]) {
    acc.fill(0);
    try { console.log(read(keys, acc, src)); } catch (e) { console.log(e instanceof TypeError); }
    console.log(acc.join());
    acc.fill(0);
    try { console.log(size(keys, acc, src)); } catch (e) { console.log(e instanceof TypeError); }
    console.log(acc.join());
  }
}
