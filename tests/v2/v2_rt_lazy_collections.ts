export {};
// No backing table until the first entry. Iterators can already exist.
const m = new Map<any, any>(), s = new Set<any>();
const mi = m.keys(), si = s.values(), done = s.entries();
m.clear(); s.clear();
console.log(done.next().done, m.size, s.size, m.get("x"), m.has("x"), s.has("x"), m.delete("x"), s.delete("x"));
console.log(new Map(m).size, new Set(s).size, [...m].length, [...s].length);
const obj = { id: 1 };
m.set(obj, "obj"); s.add(obj);
console.log(mi.next().value === obj, si.next().value === obj, done.next().done);
m.delete(obj); s.delete(obj);
m.set(-0, "zero").set(NaN, "nan").set(NaN, "new");
s.add(-0).add(NaN).add(NaN);
console.log(1 / mi.next().value, 1 / si.next().value, m.get(0), m.get(NaN), s.has(0), s.has(NaN));
m.clear(); s.clear();
m.set("x", 1); s.add("x");
console.log(mi.next().value, si.next().value, mi.next().done, si.next().done);

// Copy bulk entries and exercise the generic insertion path.
const mc = new Map(new Map([[obj, 7]])), sc = new Set(new Set([obj]));
console.log(mc.get(obj), sc.has(obj), new Map([]).size, new Set([]).size);
const fresh = new Map<object, number>();
mc.forEach((v, k) => {
  fresh.set(k, v + 1);
  fresh.forEach((n, o) => { if (o === obj) fresh.set(o, n + 1); });
});
console.log(fresh.get(obj));
// The weak collections share the table but keep their own key and GC rules.
const wm = new WeakMap<object, object>(), ws = new WeakSet<object>();
console.log(wm.get(obj), wm.has(obj), wm.delete(obj), ws.has(obj), ws.delete(obj));
try { wm.set(0 as any, obj); } catch (e) { console.log(e instanceof TypeError); }
try { ws.add("x" as any); } catch (e) { console.log(e instanceof TypeError); }
wm.set(obj, fresh); ws.add(obj);
const keys: object[] = [];
for (let i = 0; i < 36; i++) {
  const key = { i };
  keys.push(key);
  wm.set(key, obj); ws.add(key); m.set(key, i); s.add(key);
}
let hits = 0;
for (const k of keys) {
  if (wm.get(k) === obj && ws.has(k) && m.get(k) === hits && s.has(k)) hits++;
}
console.log(hits, wm.get(obj) === fresh, ws.has(obj), wm.delete(obj), ws.delete(obj));
