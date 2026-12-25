export {};
const g = new Intl.Segmenter("en");
const w = new Intl.Segmenter("en", { granularity: "word" });

function fields(src: Iterable<any>) {
  const values: string[] = [];
  for (const { segment } of src) values.push(segment);
  return values.join("|");
}
function direct(src: Iterable<any>) {
  let n = 0;
  for (const row of src) n += row.segment.length;
  return n;
}
function* projected(src: Iterable<any>) {
  for (const { segment } of src) yield segment;
}
for (const s of ["", "ab", "e\u0301🫶🏽x", "can't stop!", "a\ud800b", "👩‍👩‍👧‍👦🇺🇸"]) {
  for (const seg of [g, w]) {
    const src = seg.segment(s);
    console.log(JSON.stringify(fields(src)), direct(src), JSON.stringify([...projected(src)]));
  }
}

// Public next and escaping values are fresh even if the iterator is reused.
const src = g.segment("abcd");
const it = src[Symbol.iterator]();
const a = it.next(), b = it.next();
console.log(a === b, a.value === b.value, JSON.stringify(a.value), JSON.stringify(b.value));
for (const { segment } of it as any) { console.log(segment); break; }
console.log(JSON.stringify(it.next()), it.next() === it.next());
const kept: any[] = [];
for (const x of src) kept.push(x);
kept[0].segment = "changed";
console.log(kept[0] === kept[1], fields(kept), fields(src));
console.log(JSON.stringify([...w.segment("a b")]));

// Changing next before GetIterator, or during it, obeys the cached method.
const patched: any = g.segment("ab")[Symbol.iterator]();
const orig = patched.next;
let calls = 0;
patched.next = function() {
  calls++;
  this.next = () => { throw Error("must not read next again"); };
  const r = orig.call(this);
  if (!r.done) r.value.segment += "!";
  return r;
};
console.log(fields(patched), calls);
const events: string[] = [];
const other: any = {
  [Symbol.iterator]() { return this; },
  next() { return { done: false, value: { get segment() { events.push("get"); throw Error("field"); } } }; },
  return() { events.push("close"); return {}; },
};
try { fields(other); } catch (e) { console.log((e as Error).message, events.join(",")); }
console.log(fields([{ segment: "x" }, { segment: "z" }]), fields(["s", "t"]));
