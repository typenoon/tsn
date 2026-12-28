// The scripts node:vm can run (lib/node/vm.ts). A tsn program has no JavaScript engine, so the compiler compiles the code
// it can see: a string literal given to vm.runInContext / runInNewContext / runInThisContext / new vm.Script /
// vm.createScript. src/vmscripts.rs turns each one into a function of the context's global object and generates a module
// (imported from here as "tsn:vm-scripts") that registers it under its exact text before the program runs. Of any other
// text only `this` or one identifier runs (`simple`).
import { ecmaGlobals } from "./globals.ts";

declare function __tsn2_unsupported(what: string): never;

type Run = (context: object, own: boolean) => unknown;   // own: the context is the program's own global object

export const scripts = new Map<string, Run>();

export function register(code: string, script: (context: object, free: (name: string, how: number) => unknown) => unknown): void {
  scripts.set(code, (context, own) => script(context, (name, how) => free(context, own, name, how)));
}

// The global objects made for a context (vm.constants.DONT_CONTEXTIFY): a `var` is a property there, as it is of the
// program's own global object. Of a contextified object it is one once it has a value: V8 keeps the declaration on the
// global object behind it, which `declared` stands for.
export const globalObjects = new WeakSet<object>();
const declared = new WeakMap<object, Set<string>>();

// A name that a script uses and its context does not have, nor is it a built-in the compiler knows. `how`: 0 a read, 1
// typeof, 2 a store in strict code, 3 the declaration of a `var` or function, 4 a property of the global object
// (`globalThis.Math`; the answer is that object); + 8 when Node's main context has a global of that name
// (src/vmscripts.rs `how`).
function free(context: object, own: boolean, name: string, how: number): unknown {
  const kind = how % 8;
  if (kind === 4) {
    // (one of Node's main context only, or in every V8 context)
    if (own || how < 8) __tsn2_unsupported(`vm: the global ${name} as a property of the global object`);
    return context;
  }
  if (kind === 3) {
    if (name in context || lacks(own, name, how)) return undefined;
    if (own || globalObjects.has(context)) {
      Object.defineProperty(context, name, { value: undefined, writable: true, enumerable: true, configurable: false });
      return undefined;
    }
    let names = declared.get(context);
    if (names === undefined) declared.set(context, (names = new Set()));
    names.add(name);
    return undefined;
  }
  if (declared.get(context)?.has(name)) return undefined;
  if (lacks(own, name, how)) __tsn2_unsupported(`vm: the global ${name}, which this program does not have,`);
  if (kind === 1) return undefined;
  throw new ReferenceError(`${name} is not defined`);
}

// Node has the global and tsn does not
function lacks(own: boolean, name: string, how: number): boolean {
  return (own && how >= 8) || lacking.test(name);
}

// src/vmscripts.rs BUILTINS: a name the context does not have reads the program's built-in of that name. A table, not globalThis[name]: reaching the
// global object by a computed name installs every built-in (src/compile.rs dyn_global).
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

// The globals of every V8 context that tsn does not have, or has only in a program that uses them (Intl, Atomics,
// WebAssembly: their last letters are bracketed because the whole name here would load the module into every program).
const lacking = /^(?:console|Float16Array|SuppressedError|(?:Async)?DisposableStack|Int[l]|Atomic[s]|WebAssembl[y])$/;

// The script of code when its text is no more than `this` or one identifier (white space and a `;` around it), which
// needs no compiler: `this` is the context; `undefined` is undefined (V8 reads the global's own, whatever the context
// object has); another name reads the context's property (own or inherited), else `globalThis` is the context and a
// built-in (or `eval`: a read, not a direct eval) is the program's (Intl, Atomics, WebAssembly: when the program has them,
// internal/globals.ts ecmaGlobals), else a ReferenceError. jsdom reads each global of a new window so:
// vm.runInContext(globalName, window). undefined for any other code.
// Where Node has a value and tsn does not, the answer is ERR_TSN_UNSUPPORTED, not a ReferenceError (`free`): the names in
// `lacking`, and any name that the program's own global object does not have (runInThisContext: tsn puts a global there —
// URL, fetch, Buffer, … — only when the program names it).
export function simple(code: string): Run | undefined {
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
    return free(context, own, name, 8);
  };
}
