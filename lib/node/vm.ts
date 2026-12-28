// node:vm (v2 built-in module): Node 24's names (lib/vm.js). A tsn program has no JavaScript engine to compile code at
// run time. Contexts are real objects: createContext marks an object as a context, and with vm.constants.DONT_CONTEXTIFY
// it makes a new global object that carries the ECMAScript built-ins. tsn has a single realm, so these are the program's
// own built-ins (`ctx.Array === Array`, where Node creates a second realm). Code runs when the compiler saw its text: a
// string literal given to runInContext / runInNewContext / runInThisContext / new Script / createScript is compiled with
// the program (src/vmscripts.rs) and found here by its text. Code that is only `this` or one identifier runs whatever its
// text (internal/vm_scripts.ts simple): it is what jsdom runs to set up a window. Any other code throws
// ERR_TSN_UNSUPPORTED when its Script is made, as compileFunction and measureMemory do.
import { codedTypeError, describeReceived, invalidArgInstance, invalidArgType, invalidArgValue, outOfRange } from "./internal/errors.ts";
import { validateBoolean, validateObject, validateString } from "./internal/validators.ts";
import { globalObjects, scripts, simple } from "./internal/vm_scripts.ts";

declare function __tsn2_unsupported(what: string): never;

const contexts = new WeakSet<object>();
let defaultContextNameIndex = 1;

export const constants = Object.freeze({
  USE_MAIN_CONTEXT_DEFAULT_LOADER: Symbol("vm_dynamic_import_main_context_default"),
  DONT_CONTEXTIFY: Symbol("vm_context_no_contextify"),
});

function validateInt32(value: unknown, name: string): void {
  if (typeof value !== "number") throw invalidArgType(name, "number", value);
  if (!Number.isInteger(value)) throw outOfRange(name, "an integer", value);
  if (value < -2147483648 || value > 2147483647) throw outOfRange(name, ">= -2147483648 && <= 2147483647", value);
}

function validateUint32(value: unknown, name: string, positive: boolean): void {
  if (typeof value !== "number") throw invalidArgType(name, "number", value);
  if (!Number.isInteger(value)) throw outOfRange(name, "an integer", value);
  const min = positive ? 1 : 0;
  if (value < min || value > 4294967295) throw outOfRange(name, `>= ${min} && <= 4294967295`, value);
}

// validateObject(value, name, kValidateObjectAllowArray)
function validateObjectOrArray(value: unknown, name: string): void {
  if (value === null || typeof value !== "object") throw invalidArgType(name, "object", value);
}

// (Node's ERR_INVALID_ARG_TYPE for an expected name that is neither a type nor a class: "an vm.Context")
function validateContext(contextifiedObject: unknown): void {
  if (!isContext(contextifiedObject)) {
    throw codedTypeError("ERR_INVALID_ARG_TYPE", `The "contextifiedObject" argument must be an vm.Context. ${describeReceived(contextifiedObject)}`);
  }
}

function define(g: object, name: string, value: unknown, fixed: boolean): void {
  Object.defineProperty(g, name, { value, writable: !fixed, enumerable: false, configurable: !fixed });
}

// The global object of a new context (vm.constants.DONT_CONTEXTIFY): the ECMAScript globals V8 installs, as the same
// non-enumerable properties, holding this realm's built-ins. (Not there: the ones tsn does not have — Float16Array,
// Temporal, the disposable stacks — and Intl, Atomics, WebAssembly, whose modules a program loads only when it uses them,
// and console.)
function newGlobal(): object {
  const g = {};
  define(g, "Object", Object, false);
  define(g, "Function", Function, false);
  define(g, "Array", Array, false);
  define(g, "Number", Number, false);
  define(g, "parseFloat", parseFloat, false);
  define(g, "parseInt", parseInt, false);
  define(g, "Infinity", Infinity, true);
  define(g, "NaN", NaN, true);
  define(g, "undefined", undefined, true);
  define(g, "Boolean", Boolean, false);
  define(g, "String", String, false);
  define(g, "Symbol", Symbol, false);
  define(g, "Date", Date, false);
  define(g, "Promise", Promise, false);
  define(g, "RegExp", RegExp, false);
  define(g, "Error", Error, false);
  define(g, "AggregateError", AggregateError, false);
  define(g, "EvalError", EvalError, false);
  define(g, "RangeError", RangeError, false);
  define(g, "ReferenceError", ReferenceError, false);
  define(g, "SyntaxError", SyntaxError, false);
  define(g, "TypeError", TypeError, false);
  define(g, "URIError", URIError, false);
  define(g, "globalThis", g, false);
  define(g, "JSON", JSON, false);
  define(g, "Math", Math, false);
  define(g, "ArrayBuffer", ArrayBuffer, false);
  define(g, "Uint8Array", Uint8Array, false);
  define(g, "Int8Array", Int8Array, false);
  define(g, "Uint16Array", Uint16Array, false);
  define(g, "Int16Array", Int16Array, false);
  define(g, "Uint32Array", Uint32Array, false);
  define(g, "Int32Array", Int32Array, false);
  define(g, "BigUint64Array", BigUint64Array, false);
  define(g, "BigInt64Array", BigInt64Array, false);
  define(g, "Uint8ClampedArray", Uint8ClampedArray, false);
  define(g, "Float32Array", Float32Array, false);
  define(g, "Float64Array", Float64Array, false);
  define(g, "DataView", DataView, false);
  define(g, "Map", Map, false);
  define(g, "BigInt", BigInt, false);
  define(g, "Set", Set, false);
  define(g, "Iterator", Iterator, false);
  define(g, "WeakMap", WeakMap, false);
  define(g, "WeakSet", WeakSet, false);
  define(g, "Proxy", Proxy, false);
  define(g, "Reflect", Reflect, false);
  define(g, "FinalizationRegistry", FinalizationRegistry, false);
  define(g, "WeakRef", WeakRef, false);
  define(g, "decodeURI", decodeURI, false);
  define(g, "decodeURIComponent", decodeURIComponent, false);
  define(g, "encodeURI", encodeURI, false);
  define(g, "encodeURIComponent", encodeURIComponent, false);
  define(g, "escape", escape, false);
  define(g, "unescape", unescape, false);
  define(g, "eval", (globalThis as any).eval, false);
  define(g, "isFinite", isFinite, false);
  define(g, "isNaN", isNaN, false);
  define(g, "SharedArrayBuffer", SharedArrayBuffer, false);
  return g;
}

export function isContext(object: unknown): boolean {
  validateObjectOrArray(object, "object");
  return contexts.has(object as object);
}

export function createContext(contextObject: unknown = {}, options: unknown = {}): any {
  if (contextObject !== constants.DONT_CONTEXTIFY && isContext(contextObject)) return contextObject;
  validateObject(options, "options");
  const o = options as any;
  const name = o.name === undefined ? `VM Context ${defaultContextNameIndex++}` : o.name;
  validateString(name, "options.name");
  if (o.origin !== undefined) validateString(o.origin, "options.origin");
  const codeGeneration = o.codeGeneration;
  if (codeGeneration !== undefined) {
    validateObject(codeGeneration, "options.codeGeneration");
    validateBoolean(codeGeneration.strings === undefined ? true : codeGeneration.strings, "options.codeGeneration.strings");
    validateBoolean(codeGeneration.wasm === undefined ? true : codeGeneration.wasm, "options.codeGeneration.wasm");
  }
  const microtaskMode = o.microtaskMode;
  if (microtaskMode !== "afterEvaluate" && microtaskMode !== undefined) {
    throw invalidArgValue("options.microtaskMode", microtaskMode, "must be one of: 'afterEvaluate', undefined");
  }
  // (such a context has its own microtask queue, run to its end before each evaluation returns: tsn has one queue)
  if (microtaskMode === "afterEvaluate") __tsn2_unsupported("vm.createContext with microtaskMode 'afterEvaluate'");
  const context = contextObject === constants.DONT_CONTEXTIFY ? newGlobal() : (contextObject as object);
  contexts.add(context);
  if (context !== contextObject) globalObjects.add(context);
  return context;
}

// getContextOptions: the context options of runInNewContext's options
function contextOptions(options: unknown): object {
  if (!options) return {};
  const o = options as any;
  if (o.contextName !== undefined) validateString(o.contextName, "options.contextName");
  if (o.contextOrigin !== undefined) validateString(o.contextOrigin, "options.contextOrigin");
  let codeGeneration: object | undefined = undefined;
  if (o.contextCodeGeneration !== undefined) {
    validateObject(o.contextCodeGeneration, "options.contextCodeGeneration");
    const { strings, wasm } = o.contextCodeGeneration;
    if (strings !== undefined) validateBoolean(strings, "options.contextCodeGeneration.strings");
    if (wasm !== undefined) validateBoolean(wasm, "options.contextCodeGeneration.wasm");
    codeGeneration = { strings, wasm };
  }
  if (o.microtaskMode !== undefined) validateString(o.microtaskMode, "options.microtaskMode");
  return { name: o.contextName, origin: o.contextOrigin, codeGeneration, microtaskMode: o.microtaskMode };
}

// getRunInContextArgs: the options of a run (a timeout and SIGINT cannot stop a tsn script: they are only validated)
function validateRunOptions(options: unknown): void {
  if (options === undefined) return;
  validateObject(options, "options");
  const o = options as any;
  if (o.timeout !== undefined) validateUint32(o.timeout, "options.timeout", true);
  validateBoolean(o.displayErrors === undefined ? true : o.displayErrors, "options.displayErrors");
  validateBoolean(o.breakOnSigint === undefined ? false : o.breakOnSigint, "options.breakOnSigint");
}

export class Script {
  #run: (context: object, own: boolean) => unknown;   // own: the context is the program's global object
  constructor(code: unknown, options: unknown = {}) {
    const text = `${code}`;
    let o: any = options;
    if (typeof options === "string") o = { filename: options };
    else validateObject(options, "options");
    validateString(o.filename === undefined ? "evalmachine.<anonymous>" : o.filename, "options.filename");
    validateInt32(o.lineOffset === undefined ? 0 : o.lineOffset, "options.lineOffset");
    validateInt32(o.columnOffset === undefined ? 0 : o.columnOffset, "options.columnOffset");
    if (o.cachedData !== undefined && !ArrayBuffer.isView(o.cachedData)) {
      throw invalidArgInstance("options.cachedData", "Buffer, TypedArray, or DataView", o.cachedData);
    }
    validateBoolean(o.produceCachedData === undefined ? false : o.produceCachedData, "options.produceCachedData");
    const run = scripts.get(text) ?? simple(text);
    if (run === undefined) __tsn2_unsupported("vm.Script of code that is neither `this` or one identifier nor a string literal tsn could compile (run-time JavaScript compilation)");
    this.#run = run;
  }
  runInThisContext(options?: unknown): unknown {
    validateRunOptions(options);
    return this.#run(globalThis, true);
  }
  runInContext(contextifiedObject: unknown, options?: unknown): unknown {
    validateContext(contextifiedObject);
    validateRunOptions(options);
    return this.#run(contextifiedObject as object, false);
  }
  runInNewContext(contextObject?: unknown, options?: unknown): unknown {
    const context = createContext(contextObject, contextOptions(options));
    return this.runInContext(context, options);
  }
  createCachedData(): never {
    __tsn2_unsupported("vm.Script.prototype.createCachedData");
  }
}

export function createScript(code: unknown, options?: unknown): Script {
  return new Script(code, options);
}

export function runInContext(code: unknown, contextifiedObject: unknown, options?: unknown): unknown {
  validateContext(contextifiedObject);
  return createScript(code, options).runInContext(contextifiedObject, typeof options === "string" ? undefined : options);
}

export function runInNewContext(code: unknown, contextObject?: unknown, options?: unknown): unknown {
  const o = typeof options === "string" ? { filename: options } : options;
  const context = createContext(contextObject, contextOptions(o));
  return createScript(code, o).runInContext(context, o);
}

export function runInThisContext(code: unknown, options?: unknown): unknown {
  const o = typeof options === "string" ? { filename: options } : options;
  return createScript(code, o).runInThisContext(o);
}

export function compileFunction(code: string, params?: unknown, options?: unknown): never {
  __tsn2_unsupported("vm.compileFunction (run-time JavaScript compilation)");
}
export function measureMemory(options?: unknown): never {
  __tsn2_unsupported("vm.measureMemory");
}
export default {
  Script, createContext, createScript, runInContext, runInNewContext, runInThisContext, isContext, compileFunction, measureMemory, constants,
};
