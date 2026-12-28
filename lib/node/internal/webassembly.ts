// The WebAssembly namespace. Modules are translated to C when the program is compiled (src/wasm.rs finds them in the
// program's byte constants): new WebAssembly.Module(bytes) looks those bytes up (rt/tsn2_wasm.h). Bytes the compiler
// did not see are a CompileError saying so; a module using SIMD is a CompileError too, so a program that ships a second
// build without SIMD takes it. Not here: compileStreaming / instantiateStreaming (they reject), Tag / Exception /
// promising / Suspending (absent), externref tables and globals. Memories, tables and globals live until the program ends.
import { defineEcmaGlobal } from "./globals.ts";

declare function __tsn2_wasm_init(runtimeError: unknown): void;
declare function __tsn2_wasm_find(bytes: unknown): number | string | undefined;
declare function __tsn2_wasm_imports(def: number): any[];
declare function __tsn2_wasm_exports(def: number): any[];
declare function __tsn2_wasm_new(def: number): number;
declare function __tsn2_wasm_link(inst: number, k: number, v: unknown, plain: boolean): string;
declare function __tsn2_wasm_run(inst: number): void;
declare function __tsn2_wasm_export(inst: number, k: number): any;
declare function __tsn2_wasm_mem_new(min: number, max: number): number;
declare function __tsn2_wasm_mem_buffer(h: number): any;
declare function __tsn2_wasm_mem_max(h: number): number;
declare function __tsn2_wasm_mem_grow(h: number, n: number): number;
declare function __tsn2_wasm_table_new(min: number, max: number): number;
declare function __tsn2_wasm_table_len(h: number): number;
declare function __tsn2_wasm_table_get(h: number, i: number): any;
declare function __tsn2_wasm_table_set(h: number, i: number, v: unknown): void;
declare function __tsn2_wasm_table_grow(h: number, n: number, v: unknown): number;
declare function __tsn2_wasm_is_fn(v: unknown): boolean;
declare function __tsn2_wasm_global_new(t: number, mut: boolean, v: unknown): number;
declare function __tsn2_wasm_global_get(h: number): any;
declare function __tsn2_wasm_global_mut(h: number): boolean;
declare function __tsn2_wasm_global_set(h: number, v: unknown): void;
declare function __tsn2_ab_len(ab: unknown): number;
declare function __tsn2_is_ab(v: unknown): boolean;

class CompileError extends Error {}
class LinkError extends Error {}
class RuntimeError extends Error {}
for (const C of [CompileError, LinkError, RuntimeError]) {
  Object.defineProperty(C.prototype, "name", { value: C.name, writable: true, enumerable: false, configurable: true });
  Object.defineProperty(C.prototype, "message", { value: "", writable: true, enumerable: false, configurable: true });
}
__tsn2_wasm_init(RuntimeError);

const NONE = 4294967295;
const KINDS = ["function", "table", "memory", "global"];
// the handle (an address, rt/tsn2_wasm.h) behind each object, and the one object for a handle
const handles = new WeakMap<object, number>();
const byHandle = new Map<number, any>();
const exported = new WeakMap<object, any>();

function isObject(v: unknown): boolean {
  return (typeof v === "object" && v !== null) || typeof v === "function";
}
function handleOf(o: any, C: any, what: string): number {
  const h = isObject(o) && o instanceof C ? handles.get(o) : undefined;
  if (h === undefined) throw new TypeError(what + ": Receiver is not a WebAssembly." + C.name);
  return h;
}
function wrap(C: any, h: number): any {
  let o = byHandle.get(h);
  if (o === undefined) {
    o = Object.create(C.prototype);
    handles.set(o, h);
    byHandle.set(h, o);
  }
  return o;
}
function adopt(o: object, h: number): void {
  handles.set(o, h);
  byHandle.set(h, o);
}

function hex(b: Uint8Array): string {
  let s = "";
  for (let i = 0; i < b.length && i < 4; i++) s += (i ? " " : "") + (b[i] < 16 ? "0" : "") + b[i].toString(16);
  return s;
}
// the first bytes of a BufferSource
function head(source: any): Uint8Array {
  return __tsn2_is_ab(source) ? new Uint8Array(source, 0, Math.min(8, __tsn2_ab_len(source))) : new Uint8Array(source.buffer, source.byteOffset, Math.min(8, source.byteLength));
}
// the translated module for these bytes, or a throw
function find(source: unknown, what: string): number {
  const r = __tsn2_wasm_find(source);
  if (r === undefined) throw new TypeError(what + ": Argument 0 must be a buffer source");
  if (typeof r === "string") throw new CompileError(what + ": not supported: " + r);
  if (r > 0) return r;
  if (r === -1) throw new CompileError(what + ": not supported: a WebAssembly module using SIMD");
  const b = head(source);
  if (b.length === 0) throw new CompileError(what + ": BufferSource argument is empty");
  if (b.length < 4) throw new CompileError(what + ": expected 4 bytes, fell off end @+0");
  if (hex(b) !== "00 61 73 6d") throw new CompileError(what + ": expected magic word 00 61 73 6d, found " + hex(b) + " @+0");
  if (r === -2) throw new CompileError(what + ": invalid WebAssembly module");
  throw new CompileError(what + ": not supported: WebAssembly module not known at build time");
}

class Module {
  constructor(bytes: unknown) {
    handles.set(this, find(bytes, "WebAssembly.Module()"));
  }
  static imports(module: unknown): any[] {
    const d = __tsn2_wasm_imports(moduleHandle(module, "WebAssembly.Module.imports()"));
    const out: any[] = [];
    for (let i = 0; i < d.length; i += 3) out.push({ module: d[i], name: d[i + 1], kind: KINDS[d[i + 2]] });
    return out;
  }
  static exports(module: unknown): any[] {
    const d = __tsn2_wasm_exports(moduleHandle(module, "WebAssembly.Module.exports()"));
    const out: any[] = [];
    for (let i = 0; i < d.length; i += 2) out.push({ name: d[i], kind: KINDS[d[i + 1]] });
    return out;
  }
  static customSections(module: unknown, name?: unknown): any[] {
    moduleHandle(module, "WebAssembly.Module.customSections()");
    throw new Error("not supported: WebAssembly.Module.customSections");
  }
}
function moduleHandle(m: any, what: string): number {
  const h = isObject(m) && m instanceof Module ? handles.get(m) : undefined;
  if (h === undefined) throw new TypeError(what + ": Argument 0 must be a WebAssembly.Module");
  return h;
}

function instantiateModule(self: object, def: number, imports: any, what: string): void {
  const im = __tsn2_wasm_imports(def);
  if (im.length > 0 && !isObject(imports)) throw new TypeError(what + ": Imports argument must be present and must be an object");
  const inst = __tsn2_wasm_new(def);
  for (let i = 0; i < im.length; i += 3) {
    const k = i / 3;
    const at = what + ": Import #" + k + ' "' + im[i] + '"';
    const m = imports[im[i]];
    if (!isObject(m)) throw new TypeError(at + ": module is not an object or function");
    const v = m[im[i + 1]];
    const here = at + ' "' + im[i + 1] + '": ';
    let x: unknown = v;
    let plain = false;
    switch (im[i + 2]) {
      case 0:
        if (typeof v !== "function") throw new LinkError(here + "function import requires a callable");
        break;
      case 1:
        if (!(v instanceof Table)) throw new LinkError(here + "table import requires a WebAssembly.Table");
        x = handles.get(v as any);
        break;
      case 2:
        if (!(v instanceof Memory)) throw new LinkError(here + "memory import must be a WebAssembly.Memory object");
        x = handles.get(v as any);
        break;
      default:
        if (v instanceof Global) x = handles.get(v as any);
        else plain = true;
    }
    const bad = __tsn2_wasm_link(inst, k, x, plain);
    if (bad !== "") throw new LinkError((bad.startsWith("table import ") ? what + ": " : here) + bad);
  }
  // (V8's exception for a segment that does not fit names the call; a trap of the start function does not)
  try {
    __tsn2_wasm_run(inst);
  } catch (e: any) {
    if (e instanceof RuntimeError && e.message.startsWith("data segment ")) throw new RuntimeError(what + ": " + e.message);
    throw e;
  }
  const ex = __tsn2_wasm_exports(def);
  const out: any = Object.create(null);
  for (let i = 0; i < ex.length; i += 2) {
    const v = __tsn2_wasm_export(inst, i / 2);
    const kind = ex[i + 1];
    out[ex[i]] = kind === 0 ? v : wrap(kind === 1 ? Table : kind === 2 ? Memory : Global, v);
  }
  exported.set(self, Object.freeze(out));
}

class Instance {
  constructor(module: unknown, imports?: unknown) {
    const def = moduleHandle(module, "WebAssembly.Instance()");
    if (imports !== undefined && !isObject(imports)) throw new TypeError("WebAssembly.Instance(): Argument 1 must be an object");
    instantiateModule(this, def, imports, "WebAssembly.Instance()");
  }
  get exports(): any {
    const e = isObject(this) ? exported.get(this) : undefined;
    if (e === undefined) throw new TypeError("WebAssembly.Instance.exports(): Receiver is not a WebAssembly.Instance");
    return e;
  }
}

// an unsigned 32-bit argument
function u32(v: unknown, what: string): number {
  const n = Number(v);
  if (!Number.isFinite(n)) throw new TypeError(what + " must be convertible to a valid number");
  const t = Math.trunc(n);
  if (t < 0) throw new TypeError(what + " must be non-negative");
  if (t > NONE) throw new TypeError(what + " must be in the unsigned long range");
  return t;
}
// a limit of a descriptor: an unsigned 32-bit integer in [lo, hi]
function limit(v: unknown, what: string, name: string, lo: number, hi: number): number {
  const at = what + ": Property '" + name + "'";
  const n = u32(v, at);
  if (n < lo) throw new RangeError(at + ": value " + n + " is below the lower bound " + lo);
  if (n > hi) throw new RangeError(at + ": value " + n + " is above the upper bound " + hi);
  return n;
}
// [initial, maximum] of a memory or table descriptor
function limits(d: any, what: string, cap: number): number[] {
  const init = d.initial;
  const max = d.maximum;
  if (init === undefined) throw new TypeError(what + ": Property 'initial' is required");
  const i = limit(init, what, "initial", 0, cap);
  return [i, max === undefined ? NONE : limit(max, what, "maximum", i, cap === 65536 ? cap : NONE)];
}

class Memory {
  constructor(descriptor: unknown) {
    const what = "WebAssembly.Memory()";
    if (!isObject(descriptor)) throw new TypeError(what + ": Argument 0 must be a memory descriptor");
    const d: any = descriptor;
    if (d.shared) throw new Error("not supported: a shared WebAssembly.Memory");
    if (d.index !== undefined || d.address !== undefined) throw new Error("not supported: a 64-bit WebAssembly.Memory");
    const l = limits(d, what, 65536);
    const h = __tsn2_wasm_mem_new(l[0], l[1]);
    if (h === 0) throw new RangeError(what + ": could not allocate memory");
    adopt(this, h);
  }
  get buffer(): any {
    return __tsn2_wasm_mem_buffer(handleOf(this, Memory, "WebAssembly.Memory.buffer"));
  }
  grow(delta: unknown): number {
    const h = handleOf(this, Memory, "WebAssembly.Memory.grow()");
    const n = u32(delta, "WebAssembly.Memory.grow(): Argument 0");
    const have = __tsn2_ab_len(__tsn2_wasm_mem_buffer(h)) / 65536;
    const max = __tsn2_wasm_mem_max(h);
    if (max !== NONE && have + n > max) throw new RangeError("WebAssembly.Memory.grow(): Maximum memory size exceeded");
    const r = __tsn2_wasm_mem_grow(h, n);
    if (r < 0) throw new RangeError("WebAssembly.Memory.grow(): Unable to grow instance memory");
    return r;
  }
}

// a value for a table element: null / undefined or a wasm function
function element(v: unknown, what: string, end: string = ""): void {
  if (v !== null && v !== undefined && !__tsn2_wasm_is_fn(v)) throw new TypeError(what + "function-typed object must be null (if nullable) or a Wasm function object" + end);
}
class Table {
  constructor(descriptor: unknown, init?: unknown) {
    const what = "WebAssembly.Table()";
    if (!isObject(descriptor)) throw new TypeError(what + ": Argument 0 must be a table descriptor");
    const d: any = descriptor;
    const e = String(d.element);
    if (e === "externref") throw new Error("not supported: a WebAssembly.Table of externref");
    if (e !== "anyfunc") throw new TypeError(what + ": Descriptor property 'element' must be a WebAssembly reference type");
    const l = limits(d, what, 10000000);
    element(init, what + ": Argument 2 must be undefined or a value of type compatible with the type of the new table: ", ".");
    const h = __tsn2_wasm_table_new(l[0], l[1]);
    if (init !== null && init !== undefined) for (let i = 0; i < l[0]; i++) __tsn2_wasm_table_set(h, i, init);
    adopt(this, h);
  }
  get length(): number {
    return __tsn2_wasm_table_len(handleOf(this, Table, "WebAssembly.Table.length"));
  }
  get(index: unknown): any {
    const h = handleOf(this, Table, "WebAssembly.Table.get()");
    const i = u32(index, "WebAssembly.Table.get(): Argument 0");
    if (i >= __tsn2_wasm_table_len(h)) throw new RangeError("WebAssembly.Table.get(): invalid address " + i + " in funcref table of size " + __tsn2_wasm_table_len(h));
    return __tsn2_wasm_table_get(h, i);
  }
  set(index: unknown, value?: unknown): void {
    const h = handleOf(this, Table, "WebAssembly.Table.set()");
    const i = u32(index, "WebAssembly.Table.set(): Argument 0");
    if (i >= __tsn2_wasm_table_len(h)) throw new RangeError("WebAssembly.Table.set(): invalid address " + i + " in funcref table of size " + __tsn2_wasm_table_len(h));
    element(value, "WebAssembly.Table.set(): Argument 1 is invalid for table: ");
    __tsn2_wasm_table_set(h, i, value);
  }
  grow(delta: unknown, init?: unknown): number {
    const h = handleOf(this, Table, "WebAssembly.Table.grow()");
    const n = u32(delta, "WebAssembly.Table.grow(): Argument 0");
    element(init, "WebAssembly.Table.grow(): Argument 1 is invalid: ");
    const r = __tsn2_wasm_table_grow(h, n, init);
    if (r < 0) throw new RangeError("WebAssembly.Table.grow(): failed to grow table by " + n);
    return r;
  }
}

const VALUE_TYPES: any = { i32: 105, i64: 106, f32: 102, f64: 100, anyfunc: 114 };
class Global {
  constructor(descriptor: unknown, value?: unknown) {
    const what = "WebAssembly.Global()";
    if (!isObject(descriptor)) throw new TypeError(what + ": Argument 0 must be a global descriptor");
    const d: any = descriptor;
    const mutable = !!d.mutable;
    const name = String(d.value);
    if (name === "externref" || name === "v128") throw new Error("not supported: a WebAssembly.Global of " + name);
    const t = Object.hasOwn(VALUE_TYPES, name) ? VALUE_TYPES[name] : 0;
    if (t === 0) throw new TypeError(what + ": Descriptor property 'value' must be a WebAssembly type");
    let v: any = value;
    if (v === undefined) v = t === 106 ? 0n : t === 114 ? null : 0;
    if (t === 114 && v !== null && !__tsn2_wasm_is_fn(v)) throw new TypeError(what + ": The value of funcref globals must be null or an exported function");
    adopt(this, __tsn2_wasm_global_new(t, mutable, v));
  }
  get value(): any {
    return __tsn2_wasm_global_get(handleOf(this, Global, "get WebAssembly.Global.value)"));
  }
  set value(v: any) {
    const h = handleOf(this, Global, "set WebAssembly.Global.value)");
    if (!__tsn2_wasm_global_mut(h)) throw new TypeError("set WebAssembly.Global.value): Can't set the value of an immutable global.");
    __tsn2_wasm_global_set(h, v);
  }
  valueOf(): any {
    return __tsn2_wasm_global_get(handleOf(this, Global, "WebAssembly.Global.valueOf()"));
  }
}

// the asynchronous functions answer from a later turn of the event loop, as V8's compilation tasks do
function later<T>(f: () => T): Promise<T> {
  return new Promise((resolve, reject) => {
    setImmediate(() => {
      try {
        resolve(f());
      } catch (e) {
        reject(e);
      }
    });
  });
}
function moduleOf(def: number): any {
  const m = Object.create(Module.prototype);
  handles.set(m, def);
  return m;
}
function instanceOf(def: number, imports: unknown): any {
  const o = Object.create(Instance.prototype);
  instantiateModule(o, def, imports, "WebAssembly.instantiate()");
  return o;
}
function isModule(v: unknown): boolean {
  return isObject(v) && (v as any) instanceof Module && handles.has(v as any);
}
const functions: any = {
  compile(bytes: unknown): Promise<any> {
    let def = 0;
    try {
      def = find(bytes, "WebAssembly.compile()");
    } catch (e) {
      if (e instanceof TypeError) return Promise.reject(e);
      return later(() => { throw e; });
    }
    return later(() => moduleOf(def));
  },
  validate(bytes: unknown): boolean {
    try {
      find(bytes, "WebAssembly.validate()");
      return true;
    } catch (e: any) {
      if (e instanceof CompileError && !e.message.endsWith("not known at build time")) return false;
      throw e;
    }
  },
  instantiate(source: unknown, imports?: unknown): Promise<any> {
    if (imports !== undefined && !isObject(imports)) return Promise.reject(new TypeError("WebAssembly.instantiate(): Argument 1 must be an object"));
    if (isModule(source)) {
      const def = handles.get(source as any) as number;
      return later(() => instanceOf(def, imports));
    }
    let def = 0;
    try {
      def = find(source, "WebAssembly.instantiate()");
    } catch (e) {
      if (e instanceof TypeError) return Promise.reject(e);
      return later(() => { throw e; });
    }
    return later(() => ({ module: moduleOf(def), instance: instanceOf(def, imports) }));
  },
  compileStreaming(source: unknown): Promise<any> {
    return Promise.reject(new Error("not supported: WebAssembly.compileStreaming"));
  },
  instantiateStreaming(source: unknown, imports?: unknown): Promise<any> {
    return Promise.reject(new Error("not supported: WebAssembly.instantiateStreaming"));
  },
};

export const WebAssembly: any = {};
function put(o: any, k: any, v: unknown, writable: boolean): void {
  Object.defineProperty(o, k, { value: v, writable: writable, enumerable: false, configurable: true });
}
for (const k of Object.keys(functions)) WebAssembly[k] = functions[k];
for (const C of [Module, Instance, Table, Memory, Global]) {
  put(WebAssembly, C.name, C, true);
  for (const k of Object.getOwnPropertyNames(C.prototype)) if (k !== "constructor") Object.defineProperty(C.prototype, k, { enumerable: true });
  put(C.prototype, Symbol.toStringTag, "WebAssembly." + C.name, false);
}
for (const C of [CompileError, LinkError, RuntimeError]) put(WebAssembly, C.name, C, true);
put(WebAssembly, Symbol.toStringTag, "WebAssembly", false);
defineEcmaGlobal("WebAssembly", WebAssembly);
