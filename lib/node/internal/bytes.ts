import { defineGlobal } from "./globals.ts";
// ArrayBuffer, the typed arrays, DataView, TextEncoder / TextDecoder for v2 (ECMA-262 §25.1, §23.2, §25.3; WHATWG
// Encoding). Objects are of the runtime kind TSN2_K_BYTES / TSN2_K_ABUF (rt/tsn2_bytes.h): the natives create them with
// the [[Prototype]] of new.target, and indexed access goes through the generic [[Get]] / [[Set]] slow path by kind.
// Methods are written here in TypeScript over `this[i]` / `this.length`.
// Element kinds (EK): 0 Int8, 1 Uint8, 2 Uint8Clamped, 3 Int16, 4 Uint16, 5 Int32, 6 Uint32, 7 Float32, 8 Float64,
// 9 BigInt64, 10 BigUint64, 11 DataView.
declare function __tsn2_ab_new(nt: unknown, len: unknown): any;
declare function __tsn2_ab_len(ab: unknown): number;
declare function __tsn2_ab_slice(ab: unknown, begin: number, end: number): any;
declare function __tsn2_ab_detached(ab: unknown): boolean;
declare function __tsn2_is_ab(v: unknown): boolean;
declare function __tsn2_sab_new(nt: unknown, len: unknown): any;
declare function __tsn2_sab_len(ab: unknown): number;
declare function __tsn2_anyab_len(ab: unknown): number;
declare function __tsn2_ta_new(nt: unknown, ek: number, a: unknown, b: unknown, c: unknown): any;
declare function __tsn2_ta_view(nt: unknown, ek: number, ab: unknown, byteOffset: number, len: number): any;
declare function __tsn2_ta_plain_from(v: unknown, values: unknown): boolean;
declare function __tsn2_ta_len_init(f: unknown): void;
declare function __tsn2_ta_len(v: unknown): number;
declare function __tsn2_ta_off(v: unknown): number;
declare function __tsn2_ta_buffer(v: unknown): any;
declare function __tsn2_ta_ek(v: unknown): number;
declare function __tsn2_is_view(v: unknown): boolean;
declare function __tsn2_ta_set(dst: unknown, src: unknown, offset: number): void;
declare function __tsn2_ta_copy_within(v: unknown, target: number, start: number, end: number): void;
declare function __tsn2_ta_fill(v: unknown, value: unknown, start: number, end: number): void;
declare function __tsn2_dv_get(v: unknown, byteOffset: unknown, ek: number, le: unknown): any;
declare function __tsn2_dv_set(v: unknown, byteOffset: unknown, ek: number, value: unknown, le: unknown): void;
declare function __tsn2_utf8_encode(nt: unknown, s: string): any;
declare function __tsn2_utf8_encode_into(s: string, dst: unknown): number[];
declare function __tsn2_bytes_init(abProto: unknown): void;
declare function __tsn2_dv_init(dvProto: unknown): void;
declare function __tsn2_blen_init(taf: unknown, dvf: unknown): void;
declare function __tsn2_bytes_copy(dst: unknown, ds: number, src: unknown, ss: number, se: number): number;
declare function __tsn2_mark_native(f: unknown): void;
declare function __tsn2_decode(v: unknown, enc: string, fatal: boolean, bom: boolean): string;

function truncIndex(value: unknown): number {
  // Math.trunc preserves -0, but an index must map both -0 and NaN to +0.
  return Math.trunc(Number(value)) || 0;
}

function relIndex(rel: unknown, len: number, dflt: number): number {
  if (rel === undefined) return dflt;
  const n = truncIndex(rel);
  if (n < 0) return Math.max(len + n, 0);
  return Math.min(n, len);
}

export class ArrayBuffer {
  constructor(length?: number) {
    return __tsn2_ab_new(new.target, length);
  }
  get byteLength(): number {
    return __tsn2_ab_len(this);
  }
  get maxByteLength(): number {
    return __tsn2_ab_len(this);
  }
  get resizable(): boolean {
    return false;
  }
  get detached(): boolean {
    return __tsn2_ab_detached(this);
  }
  slice(begin?: number, end?: number): ArrayBuffer {
    const len = __tsn2_ab_len(this);
    const b = relIndex(begin, len, 0);
    const e = relIndex(end, len, len);
    return __tsn2_ab_slice(this, b, Math.max(e, b));
  }
  static isView(v: unknown): boolean {
    return __tsn2_is_view(v);
  }
}

Object.defineProperty(ArrayBuffer.prototype, Symbol.toStringTag, { value: "ArrayBuffer", writable: false, enumerable: false, configurable: true });
// the runtime gives every ArrayBuffer it creates for a view this prototype
__tsn2_bytes_init(ArrayBuffer.prototype);

// SharedArrayBuffer: ArrayBuffer storage marked shared (rt/tsn2_bytes.h). v2 runs one agent, so sharing changes no
// result; typed arrays and DataViews over it work as over an ArrayBuffer, and Atomics.wait / notify accept them.
export class SharedArrayBuffer {
  constructor(length?: number) {
    return __tsn2_sab_new(new.target, length);
  }
  get byteLength(): number {
    return __tsn2_sab_len(this);
  }
  get maxByteLength(): number {
    return __tsn2_sab_len(this);
  }
  get growable(): boolean {
    __tsn2_sab_len(this);
    return false;
  }
  slice(begin?: number, end?: number): SharedArrayBuffer {
    const len = __tsn2_sab_len(this);
    const b = relIndex(begin, len, 0);
    const e = relIndex(end, len, len);
    return __tsn2_ab_slice(this, b, Math.max(e, b));
  }
}
Object.defineProperty(SharedArrayBuffer.prototype, Symbol.toStringTag, { value: "SharedArrayBuffer", writable: false, enumerable: false, configurable: true });

// iterables that are not arrays / array buffers / typed arrays: their values first (TypedArray ( object ) step 6)
export function taSource(a: unknown): unknown {
  if (a !== null && typeof a === "object" && !Array.isArray(a) && !__tsn2_is_ab(a) && !__tsn2_is_view(a)) {
    const it = (a as any)[Symbol.iterator];
    if (typeof it === "function") return Array.from(a as Iterable<unknown>);
  }
  return a;
}
// %TypedArray%: not constructible by itself
export class TypedArray {
  constructor(ek: number, a: unknown, b: unknown, c: unknown) {
    return __tsn2_ta_new(new.target, ek, taSource(a), b, c);
  }
  // %TypedArray%.from / %TypedArray%.of (inherited by every typed array constructor; `this` is the one called)
  static from(source: unknown, mapfn?: unknown, thisArg?: unknown): any {
    const C: any = this;
    if (typeof C !== "function") throw new TypeError(plainText(C) + " is not a constructor");
    if (mapfn !== undefined && typeof mapfn !== "function") throw new TypeError(typedText(mapfn) + " is not a function");
    // With the ordinary iterator and an intrinsic same-kind target, no user code can
    // observe the intermediate list. Copy the view (including NaN payloads) directly.
    if (mapfn === undefined && __tsn2_is_view(source)) {
      const ek = __tsn2_ta_ek(source);
      if (ek < 9 && C === NUMERIC_CTORS[ek] && __tsn2_ta_plain_from(source, taValuesMethod))
        return __tsn2_ta_new(C, ek, source, undefined, undefined);
    }
    const vals = Array.from(source as ArrayLike<unknown>);   // iterable or array-like; V8's message for null / undefined
    const r = new C(vals.length);
    for (let i = 0; i < vals.length; i++) r[i] = mapfn === undefined ? vals[i] : (mapfn as Function).call(thisArg, vals[i], i);
    return r;
  }
  static of(...items: unknown[]): any {
    const C: any = this;
    if (typeof C !== "function") throw new TypeError(plainText(C) + " is not a constructor");
    const r = new C(items.length);
    // a typed array long enough (every built-in constructor's result): one native copy, the same conversions in the same order
    // as a store per item (`Uint8Array.of(a, b, ...)` with 16 arguments is how uuid makes every parsed id)
    if (__tsn2_is_view(r) && __tsn2_ta_len(r) >= items.length) {
      __tsn2_ta_set(r, items, 0);
      return r;
    }
    for (let i = 0; i < items.length; i++) r[i] = items[i];
    return r;
  }
  [index: number]: any;
  get length(): number {
    return __tsn2_ta_len(this);
  }
  get byteLength(): number {
    return __tsn2_ta_len(this) * bytesPerElement(__tsn2_ta_ek(this));
  }
  get byteOffset(): number {
    return __tsn2_ta_off(this);
  }
  get buffer(): ArrayBuffer {
    return __tsn2_ta_buffer(this);
  }
  at(index: number): any {
    const len = this.length;
    let k = Math.trunc(Number(index));
    if (k !== k) k = 0;
    if (k < 0) k += len;
    return k < 0 || k >= len ? undefined : this[k];
  }
  copyWithin(target: number, start: number, end?: number): this {
    const len = this.length;
    const to = relIndex(target, len, 0);
    const from = relIndex(start, len, 0);
    const fin = relIndex(end, len, len);
    const count = Math.min(fin - from, len - to);
    if (count > 0) __tsn2_ta_copy_within(this, to, from, from + count);
    return this;
  }
  every(fn: (v: any, i: number, a: any) => unknown, thisArg?: unknown): boolean {
    for (let i = 0; i < this.length; i++) if (!fn.call(thisArg, this[i], i, this)) return false;
    return true;
  }
  some(fn: (v: any, i: number, a: any) => unknown, thisArg?: unknown): boolean {
    for (let i = 0; i < this.length; i++) if (fn.call(thisArg, this[i], i, this)) return true;
    return false;
  }
  fill(value: unknown, start?: number, end?: number): this {
    const len = this.length;
    const ek = __tsn2_ta_ek(this);
    const v = ek === 9 || ek === 10 ? value : Number(value);   // (BigInt elements: the runtime refuses them for now)
    __tsn2_ta_fill(this, v, relIndex(start, len, 0), relIndex(end, len, len));
    return this;
  }
  filter(fn: (v: any, i: number, a: any) => unknown, thisArg?: unknown): any {
    const kept: unknown[] = [];
    for (let i = 0; i < this.length; i++) if (fn.call(thisArg, this[i], i, this)) kept.push(this[i]);
    return __tsn2_ta_new(speciesOf(this), __tsn2_ta_ek(this), kept, undefined, undefined);
  }
  find(fn: (v: any, i: number, a: any) => unknown, thisArg?: unknown): any {
    for (let i = 0; i < this.length; i++) if (fn.call(thisArg, this[i], i, this)) return this[i];
    return undefined;
  }
  findIndex(fn: (v: any, i: number, a: any) => unknown, thisArg?: unknown): number {
    for (let i = 0; i < this.length; i++) if (fn.call(thisArg, this[i], i, this)) return i;
    return -1;
  }
  findLast(fn: (v: any, i: number, a: any) => unknown, thisArg?: unknown): any {
    for (let i = this.length - 1; i >= 0; i--) if (fn.call(thisArg, this[i], i, this)) return this[i];
    return undefined;
  }
  findLastIndex(fn: (v: any, i: number, a: any) => unknown, thisArg?: unknown): number {
    for (let i = this.length - 1; i >= 0; i--) if (fn.call(thisArg, this[i], i, this)) return i;
    return -1;
  }
  forEach(fn: (v: any, i: number, a: any) => void, thisArg?: unknown): void {
    for (let i = 0; i < this.length; i++) fn.call(thisArg, this[i], i, this);
  }
  includes(search: unknown, fromIndex?: number): boolean {
    const len = this.length;
    for (let i = relIndex(fromIndex, len, 0); i < len; i++) {
      const v = this[i];
      if (v === search || (v !== v && search !== search)) return true;
    }
    return false;
  }
  indexOf(search: unknown, fromIndex?: number): number {
    const len = this.length;
    for (let i = relIndex(fromIndex, len, 0); i < len; i++) if (this[i] === search) return i;
    return -1;
  }
  lastIndexOf(search: unknown, fromIndex?: number): number {
    const len = this.length;
    let k = fromIndex === undefined ? len - 1 : truncIndex(fromIndex);
    if (k < 0) k += len;
    for (let i = Math.min(k, len - 1); i >= 0; i--) if (this[i] === search) return i;
    return -1;
  }
  join(sep?: string): string {
    if (!__tsn2_is_view(this) || __tsn2_ta_ek(this) === 11) {
      throw new TypeError("Method %TypedArray%.prototype.join called on incompatible receiver");
    }
    if (__tsn2_ab_detached(__tsn2_ta_buffer(this))) {
      throw new TypeError("Cannot perform %TypedArray%.prototype.join on a detached ArrayBuffer");
    }
    // Snapshot the internal length before ToString can mutate or detach the view.
    const len = __tsn2_ta_len(this);
    const s = sep === undefined ? "," : `${sep}`;
    let out = "";
    for (let i = 0; i < len; i++) {
      if (i > 0) out += s;
      const value = this[i];
      if (value !== undefined) out += String(value);
    }
    return out;
  }
  map(fn: (v: any, i: number, a: any) => unknown, thisArg?: unknown): any {
    const len = this.length;
    const r = __tsn2_ta_new(speciesOf(this), __tsn2_ta_ek(this), len, undefined, undefined);
    for (let i = 0; i < len; i++) r[i] = fn.call(thisArg, this[i], i, this);
    return r;
  }
  reduce(fn: (acc: any, v: any, i: number, a: any) => any, ...init: any[]): any {
    const len = this.length;
    let i = 0;
    let acc: any;
    if (init.length > 0) acc = init[0];
    else {
      if (len === 0) throw new TypeError("Reduce of empty array with no initial value");
      acc = this[0];
      i = 1;
    }
    for (; i < len; i++) acc = fn(acc, this[i], i, this);
    return acc;
  }
  reduceRight(fn: (acc: any, v: any, i: number, a: any) => any, ...init: any[]): any {
    let i = this.length - 1;
    let acc: any;
    if (init.length > 0) acc = init[0];
    else {
      if (i < 0) throw new TypeError("Reduce of empty array with no initial value");
      acc = this[i];
      i--;
    }
    for (; i >= 0; i--) acc = fn(acc, this[i], i, this);
    return acc;
  }
  reverse(): this {
    for (let i = 0, j = this.length - 1; i < j; i++, j--) {
      const t = this[i];
      this[i] = this[j];
      this[j] = t;
    }
    return this;
  }
  set(source: unknown, offset?: number): void {
    let off = offset === undefined ? 0 : Math.trunc(Number(offset));
    if (off !== off) off = 0;
    if (off < 0) throw new RangeError("offset is out of bounds");
    __tsn2_ta_set(this, source, off);
  }
  slice(start?: number, end?: number): any {
    const len = this.length;
    const s = relIndex(start, len, 0);
    const e = relIndex(end, len, len);
    const n = Math.max(e - s, 0);
    const ek = __tsn2_ta_ek(this);
    const r = __tsn2_ta_new(speciesOf(this), ek, n, undefined, undefined);
    if (n > 0) {
      if (__tsn2_is_view(r) && __tsn2_ta_ek(r) === ek) {
        const bpe = bytesPerElement(ek);
        __tsn2_bytes_copy(r, 0, this, s * bpe, e * bpe);
      } else {
        for (let i = 0; i < n; i++) r[i] = this[s + i];
      }
    }
    return r;
  }
  sort(cmp?: (a: any, b: any) => number): this {
    const vals: any[] = [];
    for (let i = 0; i < this.length; i++) vals.push(this[i]);
    vals.sort(cmp === undefined ? defaultCompare : cmp);
    for (let i = 0; i < vals.length; i++) this[i] = vals[i];
    return this;
  }
  subarray(begin?: number, end?: number): any {
    const len = this.length;
    const b = relIndex(begin, len, 0);
    const e = relIndex(end, len, len);
    const ek = __tsn2_ta_ek(this);
    return __tsn2_ta_view(speciesOf(this), ek, __tsn2_ta_buffer(this), __tsn2_ta_off(this) + b * bytesPerElement(ek), Math.max(e - b, 0));
  }
  toReversed(): any {
    return this.slice().reverse();
  }
  toSorted(cmp?: (a: any, b: any) => number): any {
    return this.slice().sort(cmp);
  }
  with(index: number, value: unknown): any {
    const len = this.length;
    let k = Math.trunc(Number(index));
    if (k < 0) k += len;
    if (!(k >= 0 && k < len)) throw new RangeError("Invalid typed array index");
    const r = this.slice();
    r[k] = value;
    return r;
  }
  toLocaleString(): string {
    return this.join(",");
  }
  toString(): string {
    return this.join(",");
  }
  // (generator functions outside the class: v2 has no generator methods yet)
  entries(): IterableIterator<[number, any]> {
    return taEntries(this);
  }
  keys(): IterableIterator<number> {
    return taKeys(this);
  }
  values(): IterableIterator<any> {
    if (!__tsn2_is_view(this) || __tsn2_ta_ek(this) === 11) throw new TypeError("Method %TypedArray%.prototype.values called on incompatible receiver");
    if (__tsn2_ab_detached(__tsn2_ta_buffer(this))) throw new TypeError("Cannot perform %TypedArray%.prototype.values on a detached ArrayBuffer");
    return taValues(this);
  }
  get [Symbol.toStringTag](): string | undefined {
    return __tsn2_is_view(this) ? EK_NAMES[__tsn2_ta_ek(this)] : undefined;   // not a typed array: undefined, no throw (bson calls it on every value)
  }
}

// @@iterator is an alias for the original values function. A later assignment
// to .values (or a getter on an instance) does not change iteration.
const taValuesMethod = TypedArray.prototype.values;
Object.defineProperty(TypedArray.prototype, Symbol.iterator, { value: taValuesMethod, writable: true, configurable: true });

// the runtime reads `length` itself where this getter is what it would call
__tsn2_ta_len_init(Object.getOwnPropertyDescriptor(TypedArray.prototype, "length")!.get);

function defaultCompare(a: any, b: any): number {
  if (a !== a) return b !== b ? 0 : 1;
  if (b !== b) return -1;
  if (a < b) return -1;
  if (a > b) return 1;
  if (a === 0 && b === 0) return Object.is(a, -0) ? (Object.is(b, -0) ? 0 : -1) : Object.is(b, -0) ? 1 : 0;
  return 0;
}

// V8's renderings of a value in TypeError messages ("5 is not a constructor", "number 5 is not a function")
function plainText(v: unknown): string {
  if (v !== null && typeof v === "object") {
    const p = Object.getPrototypeOf(v);
    const n = p !== null && typeof p.constructor === "function" ? p.constructor.name : "";
    return "#<" + (n || "Object") + ">";
  }
  return typeof v === "symbol" ? v.toString() : String(v);
}
function typedText(v: unknown): string {
  if (v === undefined) return "undefined";
  if (v === null) return "object null";
  const t = typeof v;
  if (t === "string") return 'string "' + String(v) + '"';
  if (t === "object" || t === "function") return t;
  if (t === "symbol") return "symbol";
  if (t === "bigint") return "bigint";
  return t + " " + String(v);
}

const EK_NAMES = ["Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array", "Uint16Array", "Int32Array", "Uint32Array", "Float32Array", "Float64Array", "BigInt64Array", "BigUint64Array"];
const EK_SIZES = [1, 1, 1, 2, 2, 4, 4, 4, 8, 8, 8, 1];
export function bytesPerElement(ek: number): number {
  return EK_SIZES[ek];
}
// the constructor that typed array methods creating a new array use (TypedArraySpeciesCreate, without @@species)
function speciesOf(v: any): unknown {
  return v.constructor;
}

export class Int8Array extends TypedArray {
  static BYTES_PER_ELEMENT = 1;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 0, taSource(a), b, c);
  }
}
export class Uint8Array extends TypedArray {
  static BYTES_PER_ELEMENT = 1;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 1, taSource(a), b, c);
  }
}
export class Uint8ClampedArray extends TypedArray {
  static BYTES_PER_ELEMENT = 1;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 2, taSource(a), b, c);
  }
}
export class Int16Array extends TypedArray {
  static BYTES_PER_ELEMENT = 2;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 3, taSource(a), b, c);
  }
}
export class Uint16Array extends TypedArray {
  static BYTES_PER_ELEMENT = 2;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 4, taSource(a), b, c);
  }
}
export class Int32Array extends TypedArray {
  static BYTES_PER_ELEMENT = 4;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 5, taSource(a), b, c);
  }
}
export class Uint32Array extends TypedArray {
  static BYTES_PER_ELEMENT = 4;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 6, taSource(a), b, c);
  }
}
export class Float32Array extends TypedArray {
  static BYTES_PER_ELEMENT = 4;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 7, taSource(a), b, c);
  }
}
export class Float64Array extends TypedArray {
  static BYTES_PER_ELEMENT = 8;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 8, taSource(a), b, c);
  }
}
export class BigInt64Array extends TypedArray {
  static BYTES_PER_ELEMENT = 8;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 9, taSource(a), b, c);
  }
}
export class BigUint64Array extends TypedArray {
  static BYTES_PER_ELEMENT = 8;
  // @ts-ignore (no super())
  constructor(a?: any, b?: any, c?: any) {
    return __tsn2_ta_new(new.target, 10, taSource(a), b, c);
  }
}

// Module-private identities, independent of global rebinding and prototype writes.
const NUMERIC_CTORS: unknown[] = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array];

// BYTES_PER_ELEMENT: a read-only, non-enumerable property of each constructor and of its prototype
for (const C of [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array]) {
  const d = { value: C.BYTES_PER_ELEMENT, writable: false, enumerable: false, configurable: false };
  Object.defineProperty(C, "BYTES_PER_ELEMENT", d);
  Object.defineProperty(C.prototype, "BYTES_PER_ELEMENT", d);
}

export class DataView {
  constructor(buffer: unknown, byteOffset?: number, byteLength?: number) {
    if (!__tsn2_is_ab(buffer)) throw new TypeError("First argument to DataView constructor must be an ArrayBuffer");
    const len = __tsn2_anyab_len(buffer);
    let off = byteOffset === undefined ? 0 : Math.trunc(Number(byteOffset));
    if (off !== off) off = 0;
    if (off < 0 || off > len) throw new RangeError(`Start offset ${off} is outside the bounds of the buffer`);
    let n = byteLength === undefined ? len - off : Math.trunc(Number(byteLength));
    if (n !== n) n = 0;
    if (n < 0 || off + n > len) throw new RangeError(`Invalid DataView length ${n}`);
    return __tsn2_ta_view(new.target, 11, buffer, off, n);
  }
  get buffer(): ArrayBuffer {
    return __tsn2_ta_buffer(this);
  }
  get byteLength(): number {
    return __tsn2_ta_len(this);
  }
  get byteOffset(): number {
    return __tsn2_ta_off(this);
  }
  getInt8(o: number): number {
    return __tsn2_dv_get(this, o, 0, false);
  }
  getUint8(o: number): number {
    return __tsn2_dv_get(this, o, 1, false);
  }
  getInt16(o: number, le?: boolean): number {
    return __tsn2_dv_get(this, o, 3, le);
  }
  getUint16(o: number, le?: boolean): number {
    return __tsn2_dv_get(this, o, 4, le);
  }
  getInt32(o: number, le?: boolean): number {
    return __tsn2_dv_get(this, o, 5, le);
  }
  getUint32(o: number, le?: boolean): number {
    return __tsn2_dv_get(this, o, 6, le);
  }
  getFloat32(o: number, le?: boolean): number {
    return __tsn2_dv_get(this, o, 7, le);
  }
  getFloat64(o: number, le?: boolean): number {
    return __tsn2_dv_get(this, o, 8, le);
  }
  getBigInt64(o: number, le?: boolean): bigint {
    return __tsn2_dv_get(this, o, 9, le);
  }
  getBigUint64(o: number, le?: boolean): bigint {
    return __tsn2_dv_get(this, o, 10, le);
  }
  setInt8(o: number, v: number): void {
    __tsn2_dv_set(this, o, 0, v, false);
  }
  setUint8(o: number, v: number): void {
    __tsn2_dv_set(this, o, 1, v, false);
  }
  setInt16(o: number, v: number, le?: boolean): void {
    __tsn2_dv_set(this, o, 3, v, le);
  }
  setUint16(o: number, v: number, le?: boolean): void {
    __tsn2_dv_set(this, o, 4, v, le);
  }
  setInt32(o: number, v: number, le?: boolean): void {
    __tsn2_dv_set(this, o, 5, v, le);
  }
  setUint32(o: number, v: number, le?: boolean): void {
    __tsn2_dv_set(this, o, 6, v, le);
  }
  setFloat32(o: number, v: number, le?: boolean): void {
    __tsn2_dv_set(this, o, 7, v, le);
  }
  setFloat64(o: number, v: number, le?: boolean): void {
    __tsn2_dv_set(this, o, 8, v, le);
  }
  setBigInt64(o: number, v: bigint, le?: boolean): void {
    __tsn2_dv_set(this, o, 9, v, le);
  }
  setBigUint64(o: number, v: bigint, le?: boolean): void {
    __tsn2_dv_set(this, o, 10, v, le);
  }
}
Object.defineProperty(DataView.prototype, Symbol.toStringTag, { value: "DataView", writable: false, enumerable: false, configurable: true });
__tsn2_dv_init(DataView.prototype);
__tsn2_blen_init(Object.getOwnPropertyDescriptor(TypedArray.prototype, "byteLength")!.get, Object.getOwnPropertyDescriptor(DataView.prototype, "byteLength")!.get);

export class TextEncoder {
  get encoding(): string {
    return "utf-8";
  }
  encode(input?: string): Uint8Array {
    return __tsn2_utf8_encode(Uint8Array, input === undefined ? "" : String(input));
  }
  encodeInto(src: string, dest: Uint8Array): { read: number; written: number } {
    const r = __tsn2_utf8_encode_into(String(src), dest);
    return { read: r[0], written: r[1] };
  }
}

const DECODER_LABELS: Record<string, string> = {
  "utf-8": "utf-8", utf8: "utf-8", "unicode-1-1-utf-8": "utf-8",
  "utf-16le": "utf-16le", "utf-16": "utf-16le", ucs2: "utf-16le", "ucs-2": "utf-16le", "csunicode": "utf-16le", "iso-10646-ucs-2": "utf-16le", unicode: "utf-16le", unicodefeff: "utf-16le",
  "utf-16be": "utf-16be", unicodefffe: "utf-16be",
  latin1: "windows-1252", "iso-8859-1": "windows-1252", ascii: "windows-1252", "us-ascii": "windows-1252", "windows-1252": "windows-1252",
};

export class TextDecoder {
  #enc: string;
  #fatal: boolean;
  #ignoreBOM: boolean;
  constructor(label?: string, options?: { fatal?: boolean; ignoreBOM?: boolean }) {
    if (label === undefined && options === undefined) {
      this.#enc = "utf-8";
      this.#fatal = false;
      this.#ignoreBOM = false;
      return;
    }
    const l = label === undefined ? "utf-8" : String(label).trim().toLowerCase();
    const e = DECODER_LABELS[l];
    if (e === undefined) {
      const err = new RangeError(`The "${label}" encoding is not supported`);
      (err as unknown as { code: string }).code = "ERR_ENCODING_NOT_SUPPORTED";
      throw err;
    }
    this.#enc = e;
    this.#fatal = options !== undefined && options.fatal === true;
    this.#ignoreBOM = options !== undefined && options.ignoreBOM === true;
  }
  get encoding(): string {
    return this.#enc;
  }
  get fatal(): boolean {
    return this.#fatal;
  }
  get ignoreBOM(): boolean {
    return this.#ignoreBOM;
  }
  // stream: true keeps an incomplete trailing sequence for the next call (and the BOM is only looked for at the start of
  // the stream); a call without it flushes, then the decoder starts over
  decode(input?: unknown, options?: { stream?: boolean }): string {
    const stream = options !== undefined && options !== null && options.stream === true;
    const pend = this.#pending;
    if (input === undefined && (pend === undefined || pend.length === 0)) {
      this.#pending = undefined;
      if (!stream) this.#bomDone = false;
      return "";
    }
    if ((pend === undefined || pend.length === 0) && this.#enc === "utf-8" && __tsn2_is_view(input) && __tsn2_ta_ek(input) === 1) {
      this.#pending = undefined;
      const t = input as Uint8Array;
      const n = t.length;
      if (n === 0) {
        if (!stream) this.#bomDone = false;
        return "";
      }
      const tail = stream ? incompleteTail(t, "utf-8") : 0;
      if (tail === 0) {
        let out = "";
        try {
          out = __tsn2_decode(t, "utf-8", this.#fatal, !this.#ignoreBOM && !this.#bomDone);
        } catch (e) {
          this.#bomDone = false;
          throw e;
        }
        this.#bomDone = stream;
        return out;
      }
    }
    let v: Uint8Array;
    if (input === undefined) v = new Uint8Array(0);
    else if (__tsn2_is_ab(input)) v = new Uint8Array(input as ArrayBuffer);
    else if (__tsn2_is_view(input)) {
      const t = input as Uint8Array;
      v = __tsn2_ta_ek(t) === 1 ? t : new Uint8Array(t.buffer, t.byteOffset, t.byteLength);
    } else {
      const err = new TypeError(`The "input" argument must be an instance of ArrayBuffer or ArrayBufferView.`);
      (err as unknown as { code: string }).code = "ERR_INVALID_ARG_TYPE";
      throw err;
    }
    if (pend !== undefined && pend.length > 0) {
      const all = new Uint8Array(pend.length + v.length);
      all.set(pend, 0);
      all.set(v, pend.length);
      v = all;
    }
    this.#pending = undefined;
    // utf-16be: decoded as utf-16le from a copy with each pair of bytes swapped (the bytes kept for the next call are the input's)
    const be = this.#enc === "utf-16be";
    let w = v;
    if (be) {
      w = new Uint8Array(v.length);
      const even = v.length & ~1;
      for (let i = 0; i < even; i += 2) { w[i] = v[i + 1]; w[i + 1] = v[i]; }
      if (even < v.length) w[even] = v[even];
    }
    const enc = be ? "utf-16le" : this.#enc;
    let cut = v.length;
    if (stream) {
      cut = v.length - incompleteTail(w, enc);
      if (cut < v.length) this.#pending = v.slice(cut);
    }
    const body = cut < w.length ? w.subarray(0, cut) : w;
    let out = "";
    try {
      if (body.length > 0) out = __tsn2_decode(body, enc, this.#fatal, !this.#ignoreBOM && !this.#bomDone);
    } catch (e) {
      if (be && e instanceof TypeError) e.message = e.message.replace("utf-16le", "utf-16be");
      this.#bomDone = false;   // a fatal error ends the stream: the next call starts over (BOM included)
      throw e;
    }
    if (stream) {
      if (body.length > 0) this.#bomDone = true;
    } else this.#bomDone = false;
    return out;
  }
  #pending: Uint8Array | undefined = undefined;
  #bomDone = false;
}

// The number of bytes at the end of v that start a character not complete yet (kept by a streaming TextDecoder)
function incompleteTail(v: Uint8Array, enc: string): number {
  const n = v.length;
  if (enc === "utf-16le") {
    if (n % 2 === 1) {
      if (n >= 3) { const u = v[n - 3] | (v[n - 2] << 8); if (u >= 0xd800 && u <= 0xdbff) return 3; }
      return 1;
    }
    if (n >= 2) { const u = v[n - 2] | (v[n - 1] << 8); if (u >= 0xd800 && u <= 0xdbff) return 2; }
    return 0;
  }
  if (enc !== "utf-8") return 0;
  for (let k = 1; k <= 3 && k <= n; k++) {
    const b = v[n - k];
    if ((b & 0xc0) === 0x80) continue;  // a continuation byte: look further back for the lead
    const need = b >= 0xc2 && b <= 0xdf ? 2 : b >= 0xe0 && b <= 0xef ? 3 : b >= 0xf0 && b <= 0xf4 ? 4 : 1;
    return need > k ? k : 0;
  }
  return 0;
}

// The typed-array iterators (live: each step reads the current length and element)
function* taEntries(t: { length: number; [i: number]: any }): IterableIterator<[number, any]> {
  for (let i = 0; i < t.length; i++) yield [i, t[i]];
}
function* taKeys(t: { length: number }): IterableIterator<number> {
  for (let i = 0; i < t.length; i++) yield i;
}
function* taValues(t: { length: number; [i: number]: any }): IterableIterator<any> {
  // %ArrayIteratorPrototype%.next reads the internal length of a typed array.
  for (let i = 0; i < __tsn2_ta_len(t); i++) yield t[i];
}
// the globals this module implements (nodelib::GLOBALS) on the global object
for (const [k, v] of [["ArrayBuffer", ArrayBuffer], ["SharedArrayBuffer", SharedArrayBuffer], ["Int8Array", Int8Array], ["Uint8Array", Uint8Array], ["Uint8ClampedArray", Uint8ClampedArray], ["Int16Array", Int16Array], ["Uint16Array", Uint16Array], ["Int32Array", Int32Array], ["Uint32Array", Uint32Array], ["Float32Array", Float32Array], ["Float64Array", Float64Array], ["BigInt64Array", BigInt64Array], ["BigUint64Array", BigUint64Array], ["DataView", DataView], ["TextEncoder", TextEncoder], ["TextDecoder", TextDecoder]] as [string, unknown][]) defineGlobal(k, v);
// V8's intrinsics among them: Function.prototype.toString gives "function Name() { [native code] }" (TextEncoder /
// TextDecoder are JavaScript in Node: their source text)
for (const f of [ArrayBuffer, SharedArrayBuffer, TypedArray, Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array, DataView] as unknown[]) __tsn2_mark_native(f);
