// node:vm contexts, and the code that runs in them without a compiler (lib/node/vm.ts, lib/node/internal/vm_scripts.ts):
// `this` or one identifier, whatever its text comes from. jsdom sets up a window so.
import * as vm from "node:vm";

const show = (f: () => unknown) => {
  try {
    console.log(f());
  } catch (e: any) {
    console.log("throws", e.name, e.code, e.message);
  }
};

// contexts
const sandbox: any = { a: 2, list: [1, 2, 3] };
console.log(vm.isContext(sandbox), vm.createContext(sandbox) === sandbox, vm.isContext(sandbox), vm.createContext(sandbox) === sandbox);
console.log(vm.isContext([]), vm.isContext({}), vm.isContext(vm.createContext()), vm.isContext(vm.createContext([] as any)));
show(() => vm.isContext(5 as any));
show(() => vm.isContext(null as any));
show(() => vm.createContext(7 as any));
show(() => vm.runInContext("a", {}));

// a global object for a new context
const g: any = vm.createContext(vm.constants.DONT_CONTEXTIFY);
console.log(vm.isContext(g), g.globalThis === g, typeof g.Array, typeof g.Uint8Array, typeof g.SharedArrayBuffer, Object.keys(g).length, "Math" in g);
console.log(Object.getOwnPropertyDescriptor(g, "Array")!.enumerable, Object.getOwnPropertyDescriptor(g, "NaN")!.writable);
console.log(vm.createContext(vm.constants.DONT_CONTEXTIFY) !== g);
g.custom = 3;

// `this` or one identifier: the context's property, else a built-in, else a ReferenceError
const label = (r: unknown) => (r === g ? "the context" : typeof r === "function" ? `function ${(r as Function).name}` : r);
for (const code of ["this", "Object", " Math ;\n", "custom", "globalThis", "undefined", "NaN", "eval", "nope", "process", "let", "await", "ün"]) {
  show(() => label(vm.runInContext(code, g)));
}
for (const name of ["Object", "Array", "JSON", "Promise", "parseInt", "Symbol", "WeakRef", "SharedArrayBuffer", "globalThis", "eval"]) {
  console.log(name, vm.runInContext(name, g) === g[name]);
}
const inherited: any = vm.createContext(Object.create({ fromProto: "proto" }));
inherited.own = 1;
for (const code of ["own", "fromProto", "Math", "process", "this"]) show(() => label(vm.runInContext(code, inherited)));
const shadowing: any = vm.createContext({ undefined: 5, NaN: "not NaN", Math: "mine" });
for (const code of ["undefined", "NaN", "Math"]) show(() => vm.runInContext(code, shadowing));
let reads = 0;
const getter: any = vm.createContext({ get counted() { return ++reads; } });
console.log(vm.runInContext("counted", getter), vm.runInContext("counted", getter), reads);

// Script, createScript, runInNewContext, runInThisContext
const script = new vm.Script("count");
const c1: any = vm.createContext({ count: 1 });
console.log(script.runInContext(c1), script.runInNewContext({ count: 10 }));
c1.count++;
console.log(script.runInContext(c1), (vm as any).createScript("count").runInContext(c1), vm.runInNewContext("p", { p: 5 }));
show(() => vm.runInNewContext("p"));
(globalThis as any).shared = 41;
console.log(vm.runInThisContext("shared"), new vm.Script("shared", "file.js").runInThisContext(), vm.runInThisContext("this") === globalThis);

// option errors
show(() => vm.createContext({}, { microtaskMode: "later" } as any));
show(() => vm.runInNewContext("a", {}, { microtaskMode: "later" } as any));
show(() => vm.createContext({}, { name: 1 } as any));
show(() => vm.runInNewContext("p", { p: 1 }, { contextName: 2 } as any));
show(() => new vm.Script("a", { lineOffset: 1.5 } as any));
show(() => new vm.Script("a", { filename: 3 } as any));
show(() => new vm.Script("a", 5 as any));
show(() => vm.runInContext("a", sandbox, { timeout: 0 }));
show(() => vm.runInContext("a", sandbox, { displayErrors: "yes" } as any));
show(() => script.runInContext({}));
