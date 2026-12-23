// tsn-env: TSN2_GC_OLD_MIN=1M TSN2_GC_NURSERY=64K
// Finished sync frames need no pre-pinning. A return that yields in finally is still suspended.
type Read = () => number;
function* values(i: number): Generator<Read, Read, unknown> {
  const box = { n: i };
  const read = () => box.n;
  try {
    yield read;
    box.n += 1;
    return read;
  } finally {
    box.n += 2;
    yield read;
    box.n += 4;
  }
}
function churn(): number {
  let total = 0;
  for (let i = 0; i < 2048; i++) {
    const s = [i, i + 1, i + 2].join("/");
    total += s.length;
  }
  return total;
}
const keep: ReturnType<typeof values>[] = [];
const reads: Read[] = [];
const extra = () => -1;
for (let i = 0; i < 96; i++) {
  const it = values(i);
  keep.push(it);
  reads.push(it.next().value);
  const mid = i % 2 ? it.return(extra) : it.next();
  if (mid.done || mid.value() !== i + (i % 2 ? 2 : 3)) throw Error("not suspended");
  if (i % 3 === 0) it.next();
}
let sum = churn();
for (let i = 0; i < keep.length; i++) {
  const it = keep[i];
  const end = it.next();
  if (!end.done) throw Error("still suspended");
  if (i % 3 !== 0) sum += end.value();
  // Own properties remain visible and traced after completion.
  Object.defineProperty(it, "read", { value: reads[i] });
}
reads.length = 0;
sum += churn();
for (let i = 0; i < keep.length; i++) {
  const it = keep[i];
  if (!it.next().done || it.return(extra).value !== extra) throw Error("resumed");
  const e = { index: i };
  try { it.throw(e); throw Error("did not throw"); } catch (x) { if (x !== e) throw x; }
  const value = (it as any).read();
  if (value !== i + (i % 2 ? 6 : 7)) throw Error("bad capture");
  sum += value;
}
console.log("done", keep.length, sum);
