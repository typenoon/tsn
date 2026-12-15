// The scripts node:vm can run (lib/node/vm.ts). A tsn program has no JavaScript engine, so the compiler compiles the code
// it can see: a string literal given to vm.runInContext / runInNewContext / runInThisContext / new vm.Script /
// vm.createScript. src/vmscripts.rs turns each one into a function of the context's global object and generates a module
// (imported from here as "tsn:vm-scripts") that registers it under its exact text before the program runs.
import { ecmaGlobals } from "./globals.ts";

declare function __tsn2_unsupported(what: string): never;

export const scripts = new Map<string, (context: object) => unknown>();

export function register(code: string, run: (context: object) => unknown): void {
  scripts.set(code, run);
}

// src/vmscripts.rs BUILTINS: a free name the context does not have reads the program's built-in of that name. A table,
// not globalThis[name]: reaching the global object by a computed name installs every built-in (src/compile.rs dyn_global).
let builtinTable: Map<string, unknown> | undefined;
function builtins(): Map<string, unknown> {
  return (builtinTable ??= new Map<string, unknown>([
    ["AggregateError", AggregateError], ["Array", Array], ["ArrayBuffer", ArrayBuffer], ["BigInt", BigInt],
    ["BigInt64Array", BigInt64Array], ["BigUint64Array", BigUint64Array], ["Boolean", Boolean], ["DataView", DataView],
    ["Date", Date], ["Error", Error], ["EvalError", EvalError], ["FinalizationRegistry", FinalizationRegistry],
    ["Float32Array", Float32Array], ["Float64Array", Float64Array], ["Function", Function], ["Infinity", Infinity],
    ["Int16Array", Int16Array], ["Int32Array", Int32Array], ["Int8Array", Int8Array], ["Iterator", Iterator], ["JSON", JSON],
    ["Map", Map], ["Math", Math], ["NaN", NaN], ["Number", Number], ["Object", Object], ["Promise", Promise], ["Proxy", Proxy],
    ["RangeError", RangeError], ["ReferenceError", ReferenceError], ["Reflect", Reflect], ["RegExp", RegExp], ["Set", Set], ["SharedArrayBuffer", SharedArrayBuffer],
    ["String", String], ["Symbol", Symbol], ["SyntaxError", SyntaxError], ["TypeError", TypeError], ["URIError", URIError],
    ["Uint16Array", Uint16Array], ["Uint32Array", Uint32Array], ["Uint8Array", Uint8Array], ["Uint8ClampedArray", Uint8ClampedArray],
    ["WeakMap", WeakMap], ["WeakRef", WeakRef], ["WeakSet", WeakSet], ["decodeURI", decodeURI],
    ["decodeURIComponent", decodeURIComponent], ["encodeURI", encodeURI], ["encodeURIComponent", encodeURIComponent],
    ["escape", escape], ["eval", (globalThis as any).eval], ["isFinite", isFinite], ["isNaN", isNaN], ["parseFloat", parseFloat],
    ["parseInt", parseInt], ["undefined", undefined], ["unescape", unescape],
  ]));
}

// The reserved words: not names in a script (in sloppy code the strict-only ones — let, static, yield, … — are names)
const notNames = new Set([
  "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "enum", "export",
  "extends", "false", "finally", "for", "function", "if", "import", "in", "instanceof", "new", "null", "return", "super",
  "switch", "throw", "true", "try", "typeof", "var", "void", "while", "with",
]);

const identifier = /^\s*([\p{ID_Start}$_][\p{ID_Continue}$\u200C\u200D]*)\s*;?\s*$/u;

// The script of code when its text is no more than `this` or one identifier (white space and a `;` around it), which
// needs no compiler: `this` is the context; `undefined` is undefined (V8 reads the global's own, whatever the context
// object has); another name reads as a free name of a compiled script does (src/hir_vm.rs) — the context's property (own
// or inherited), else `globalThis` is the context and a built-in (or `eval`: a read, not a direct eval) is the program's
// (Intl, Atomics, WebAssembly: when the program has them, internal/globals.ts ecmaGlobals), else a ReferenceError. jsdom
// reads each global of a new window so: vm.runInContext(globalName, window). undefined for any other code.
// A name that the program's own global object does not have (runInThisContext) is ERR_TSN_UNSUPPORTED, not a
// ReferenceError: tsn puts a global there (URL, fetch, Buffer, Intl, …) only when the program names it.
export function simple(code: string): ((context: object, own: boolean) => unknown) | undefined {
  const m = identifier.exec(code);
  if (m === null) return undefined;
  const name = m[1];
  if (name === "this") return (context) => context;
  if (name === "undefined") return () => undefined;
  if (notNames.has(name)) return undefined;
  return (context, own) => {
    if (name in context) return (context as any)[name];
    if (name === "globalThis") return context;
    const b = builtins();
    if (b.has(name)) return b.get(name);
    for (const g of ecmaGlobals) if (g.name === name) return g.value;
    if (own) __tsn2_unsupported(`vm: ${name} in code known only at run time, run in this context (tsn has a global only when the program names it)`);
    throw new ReferenceError(`${name} is not defined`);
  };
}
