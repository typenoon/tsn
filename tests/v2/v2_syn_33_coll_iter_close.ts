// IteratorClose uses the iterator's current return method on abrupt exit.
// The record closes once; a later for-of can still reuse the iterator.
const map = new Map<number, number>([[1, 10], [2, 20], [3, 30]]);
const set = new Set([4, 5, 6]);
function first(it: any) {
  for (const x of it) return x;
  return "empty";
}
function check(label: string, make: () => any) {
  const events: string[] = [];
  const it = make();
  function close(this: any) {
    events.push(this === it ? "close" : "bad this");
    return {};
  }
  it.return = close;
  for (const x of it) { events.push("break" + x); break; }
  for (const x of it) {
    Object.defineProperty(it, "return", {
      configurable: true,
      get() {
        events.push(this === it ? "get" : "bad getter");
        return close;
      },
    });
    events.push("late" + x);
    break;
  }
  events.push("return" + first(it), first(it));

  const full = make();
  Object.defineProperty(full, "return", { get() { throw new Error("exhausted"); } });
  for (const x of full) events.push("all" + x);

  const changed = make();
  changed.return = () => { throw new Error("stale"); };
  for (const x of changed) {
    changed.return = null;
    break;
  }
  for (const x of changed) {
    changed.return = function (this: any) {
      events.push(this === changed ? "added" : "bad this");
      return {};
    };
    break;
  }
  for (const x of changed) { delete changed.return; break; }
  console.log(label, events.join(","));

  const errors: string[] = [];
  for (const mode of ["getter", "call", "primitive", "noncallable"]) {
    for (const exit of ["break", "return", "throw"]) {
      const bad = make();
      Object.defineProperty(bad, "return", {
        get() {
          errors.push(this === bad ? "get" : "bad getter");
          if (mode === "getter") throw new Error("getter");
          if (mode === "noncallable") return 7;
          return function (this: any) {
            errors.push(this === bad ? "call" : "bad this");
            if (mode === "call") throw new Error("call");
            return 7;
          };
        },
      });
      try {
        if (exit === "return") first(bad);
        else for (const x of bad) {
          if (exit === "throw") throw new Error("body");
          break;
        }
        errors.push("miss");
      } catch (e) {
        errors.push(e instanceof TypeError ? "TypeError" : (e as Error).message);
      }
    }
  }
  console.log(label, errors.join(","));
}
check("map", () => map.keys());
check("set", () => set.values());

for (const it of [map.entries(), set.entries()] as any[]) {
  let count = 0;
  it.return = () => { count++; return {}; };
  for (const [k, v] of it) { console.log("pair", k, v); break; }
  const [next] = it;
  console.log("reused", next.join(","), count);
}

// A getter added during a direct .keys() loop can retain the frame iterator beyond the call.
let saved: any;
const proto = Object.getPrototypeOf(map.keys());
function stop(m: Map<number, number>, install: boolean) {
  for (const x of m.keys()) {
    if (install) Object.defineProperty(proto, "return", {
      configurable: true,
      get() {
        saved = this;
        return function (this: any) { console.log("same", this === saved); return {}; };
      },
    });
    break;
  }
}
stop(map, false);
stop(map, true);
delete proto.return;
stop(new Map([[9, 0]]), false);
console.log("saved", saved?.next().value);
export {};

// A callable Proxy also implements return. Its receiver is the iterator.
const proxied = map.keys() as any;
proxied.return = new Proxy(function () { throw Error("missing apply"); }, {
  apply(_target, receiver, args) {
    console.log("proxy", receiver === proxied, args.length);
    return {};
  },
});
for (const x of proxied) break;

// The frame copy must keep the original position across clear and reinsertion.
const fresh = new Map<number, number>([[41, 0], [42, 0]]);
stop(fresh, true);
delete proto.return;
fresh.clear();
fresh.set(43, 0);
console.log("reset", saved?.next().value);

// Close the iterator selected by @@iterator. Capture next once at entry.
// When next itself throws, the close method on that iterator must not run.
function redirected(this: any) {
  const other: any = set.keys();
  other.return = function (this: any) { console.log("close selected", this === other); return {}; };
  return other;
}
function customized() {
  const it = map.keys() as any;
  it.return = () => { console.log("close original"); return {}; };
  return it;
}
const moved = customized();
moved[Symbol.iterator] = new Proxy(redirected, {});
console.log("redirected", first(moved));
const customNext = customized();
customNext.next = new Proxy(() => ({ value: 71, done: false }), {});
console.log("next", first(customNext));
customNext.next = () => { throw Error("stop"); };
try { first(customNext); } catch (e) { console.log((e as Error).message); }
const customMap: any = new Map<number, number>([[8, 0]]);
Object.defineProperty(customMap, Symbol.iterator, { get() { console.log("get iterator"); return redirected; } });
console.log("map", first(customMap));

function fromKeys(m: Map<number, number>) {
  for (const x of m.keys()) return x;
}
console.log("before", fromKeys(map));
const oldNext = proto.next;
const oldIter = Object.getOwnPropertyDescriptor(proto, Symbol.iterator);
try {
  proto.next = () => ({ value: 72, done: false });
  console.log("new next", fromKeys(map));
  proto.next = oldNext;
  Object.defineProperty(proto, Symbol.iterator, { value: redirected, configurable: true });
  console.log("new iterator", fromKeys(map));
} finally {
  proto.next = oldNext;
  if (oldIter) Object.defineProperty(proto, Symbol.iterator, oldIter);
  else delete proto[Symbol.iterator];
}
console.log("after", fromKeys(map));

// Both iterator prototypes inherit the same self-selector from Iterator.prototype.
console.log("inherited", Object.hasOwn(proto, Symbol.iterator),
  Object.hasOwn(Object.getPrototypeOf(set.keys()), Symbol.iterator),
  map.keys()[Symbol.iterator] === (set.keys() as any)[Symbol.iterator]);

// Keep one iteration site hot across plain writes to existing factory slots.
// A replacement can select a Set iterator with its own close method.
function headKey(m: Map<number, number>) {
  for (const k of m.keys()) if (k > 0) return k;
  return -1;
}
function headValue(m: Map<number, number>) {
  for (const v of m.values()) if (v > 0) return v;
  return -1;
}
const oldKeys = Map.prototype.keys;
const oldValues = Map.prototype.values;
let closed = 0;
function selectSet() {
  const other: any = set.values();
  other.return = () => { closed++; return {}; };
  return other;
}
for (let i = 0; i < 7; i++) {
  if (i === 2) {
    Reflect.set(Map.prototype, "keys", selectSet);
    Reflect.set(Map.prototype, "values", selectSet);
  } else if (i === 4) {
    Reflect.set(Map.prototype, "keys", oldValues);
    Reflect.set(Map.prototype, "values", oldKeys);
  } else if (i === 6) {
    (Map.prototype as any).keys = oldKeys;
    (Map.prototype as any).values = oldValues;
  }
  console.log("methods", headKey(map), headValue(map), closed);
}
