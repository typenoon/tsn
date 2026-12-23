import events, { EventEmitter, listenerCount } from "node:events";
import { listenerCount as bare } from "events";

const desc = Object.getOwnPropertyDescriptor(EventEmitter, "listenerCount")!;
console.log("identity", events === EventEmitter, listenerCount === EventEmitter.listenerCount, bare === listenerCount, desc.value === listenerCount);
console.log("descriptor", desc.enumerable, desc.configurable, desc.writable, Object.keys(events).includes("listenerCount"));
console.log("signature", listenerCount.name, listenerCount.length);
const load = Object.getOwnPropertyDescriptor(process, "getBuiltinModule")!.value;
const dynamic: any = Reflect.apply(load, process, ["node:events"]);
console.log("dynamic", dynamic === events, dynamic.listenerCount === listenerCount);

const ee = new EventEmitter();
const sym = Symbol("tick");
function tick() {}
function other() {}
ee.on(sym, tick).on(sym, tick).once(sym, tick).on(sym, other);
console.log("listeners", listenerCount(ee, sym), ee.listenerCount(sym, tick), EventEmitter.listenerCount(ee, "tick"));
console.log("apply", Reflect.apply(desc.value, {}, [ee, sym, tick]), Reflect.apply(dynamic.listenerCount, null, [ee, sym]));
ee.emit(sym);
console.log("once", bare(ee, sym), ee.listenerCount(sym, tick));
ee.removeListener(sym, tick);
console.log("remove", events.listenerCount(ee, sym), ee.listenerCount(sym, tick));
const custom = { at: 21, listenerCount(name: string) { return this.at + name.length; } };
console.log("custom", listenerCount(custom as any, "xx"));

const target = new EventTarget();
target.addEventListener("2", tick);
target.addEventListener("2", tick);
target.addEventListener("2", tick, { capture: true });
target.addEventListener("2", other, { once: true });
console.log("target", listenerCount(target, "2"), EventEmitter.listenerCount(target, "other"), Reflect.apply(desc.value, null, [target, 2]));
target.dispatchEvent(new Event("2"));
console.log("dispatch", events.listenerCount(target, "2"));
target.removeEventListener("2", tick, { capture: true });
console.log("capture", bare(target, "2"));
const ctrl = new AbortController();
const signal = ctrl.signal;
signal.addEventListener("abort", tick);
signal.addEventListener("abort", other, { once: true });
console.log("signal", listenerCount(signal, "abort"));
ctrl.abort();
console.log("aborted", EventEmitter.listenerCount(signal, "abort"));
signal.removeEventListener("abort", tick);
console.log("removed", events.listenerCount(signal, "abort"));

for (const value of [undefined, null, 10, "s", Symbol("s"), {}, { listenerCount: 7 }]) {
  try {
    console.log("unexpected", listenerCount(value as any, "x"));
  } catch (e: any) {
    console.log("error", e.name, e.code, e.message);
  }
}
