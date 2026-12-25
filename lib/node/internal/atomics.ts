// The Atomics namespace object. v2 runs one agent, so every operation is the plain read-modify-write on the element;
// on a non-shared typed array wait / waitAsync throw V8's "not a shared typed array" TypeError. Over a
// SharedArrayBuffer: wait answers "not-equal", or sleeps out a finite timeout ("timed-out": no other agent can notify);
// an unbounded wait on equal values would block forever (refused); waitAsync settles the same way without blocking;
// notify wakes no one (0).
import { Int8Array, Uint8Array, Int16Array, Uint16Array, Int32Array, Uint32Array, BigInt64Array, BigUint64Array } from "./bytes.ts";
import { defineEcmaGlobal } from "./globals.ts";

declare function __tsn2_is_view(v: unknown): boolean;
declare function __tsn2_ta_ek(v: unknown): number;
declare function __tsn2_ta_buffer(v: unknown): unknown;
declare function __tsn2_is_sab(v: unknown): boolean;
declare function __tsn2_sleep_ms(ms: number): void;
declare function __tsn2_unsupported(what: string): never;
function isShared(ta: unknown): boolean {
  return __tsn2_is_sab(__tsn2_ta_buffer(ta));
}
// the common steps of wait / waitAsync: [index, element value equals, timeout in ms]
function waitArgs(ta: unknown, index: unknown, value: unknown, timeout: unknown): [boolean, number] {
  const ek = integerKind(ta, true);
  if (!isShared(ta)) throw new TypeError(tag(ta) + " is not a shared typed array.");
  const i = accessIndex(ta, index);
  const v = ek === 9 ? BigInt.asIntN(64, BigInt(value as any)) : (Number(value) | 0);
  let t = timeout === undefined ? Infinity : Number(timeout);
  if (t !== t) t = Infinity;
  if (t < 0) t = 0;
  return [(ta as any)[i] === v, t];
}

// element kinds (internal/bytes.ts): 0 Int8, 1 Uint8, 3 Int16, 4 Uint16, 5 Int32, 6 Uint32, 9 BigInt64, 10 BigUint64
const CTORS: any[] = [Int8Array, Uint8Array, undefined, Int16Array, Uint16Array, Int32Array, Uint32Array, undefined, undefined, BigInt64Array, BigUint64Array];

function tag(v: unknown): string {
  return Object.prototype.toString.call(v);
}
// ValidateIntegerTypedArray: the element kind
function integerKind(ta: unknown, waitable: boolean): number {
  const ek = __tsn2_is_view(ta) ? __tsn2_ta_ek(ta) : -1;
  if (waitable) {
    if (ek !== 5 && ek !== 9) throw new TypeError(tag(ta) + " is not an int32 or BigInt64 typed array.");
  } else if (ek < 0 || ek >= CTORS.length || CTORS[ek] === undefined) {
    throw new TypeError(tag(ta) + " is not an integer typed array.");
  }
  return ek;
}
function toIntegerOrInfinity(v: unknown): number {
  const n = Number(v);
  return n !== n ? 0 : Math.trunc(n) + 0;
}
// ValidateAtomicAccess: ToIndex, then within the length
function accessIndex(ta: any, index: unknown): number {
  const i = toIntegerOrInfinity(index);
  if (i < 0 || i > Number.MAX_SAFE_INTEGER || i >= ta.length) throw new RangeError("Invalid atomic access index");
  return i;
}
// the value operand: ToBigInt for the 64-bit kinds, ToIntegerOrInfinity otherwise
function operand(ek: number, v: unknown): any {
  return ek >= 9 ? BigInt(v as any) : toIntegerOrInfinity(v);
}
// v as the element type would store it (the raw-bytes value the spec's operations compare / combine)
function asElement(ek: number, v: any): any {
  const t = new CTORS[ek](1);
  t[0] = ek >= 9 ? v : isFinite(v) ? v : 0;
  return t[0];
}
function rmw(ta: unknown, index: unknown, value: unknown, op: (old: any, v: any) => any): any {
  const ek = integerKind(ta, false);
  const a: any = ta;
  const i = accessIndex(a, index);
  const v = asElement(ek, operand(ek, value));
  const old = a[i];
  a[i] = op(old, v);
  return old;
}

export const Atomics: any = {};
const methods: Record<string, Function> = {
  load(ta: unknown, index: unknown): any {
    integerKind(ta, false);
    return (ta as any)[accessIndex(ta, index)];
  },
  store(ta: unknown, index: unknown, value: unknown): any {
    const ek = integerKind(ta, false);
    const i = accessIndex(ta, index);
    const v = operand(ek, value);
    (ta as any)[i] = ek >= 9 ? v : isFinite(v) ? v : 0;
    return v;
  },
  add(ta: unknown, index: unknown, value: unknown): any { return rmw(ta, index, value, (o, v) => o + v); },
  sub(ta: unknown, index: unknown, value: unknown): any { return rmw(ta, index, value, (o, v) => o - v); },
  and(ta: unknown, index: unknown, value: unknown): any { return rmw(ta, index, value, (o, v) => o & v); },
  or(ta: unknown, index: unknown, value: unknown): any { return rmw(ta, index, value, (o, v) => o | v); },
  xor(ta: unknown, index: unknown, value: unknown): any { return rmw(ta, index, value, (o, v) => o ^ v); },
  exchange(ta: unknown, index: unknown, value: unknown): any { return rmw(ta, index, value, (_o, v) => v); },
  compareExchange(ta: unknown, index: unknown, expected: unknown, replacement: unknown): any {
    const ek = integerKind(ta, false);
    const a: any = ta;
    const i = accessIndex(a, index);
    const e = asElement(ek, operand(ek, expected));
    const r = asElement(ek, operand(ek, replacement));
    const old = a[i];
    if (old === e) a[i] = r;
    return old;
  },
  isLockFree(size: unknown): boolean {
    const n = toIntegerOrInfinity(size);
    return n === 1 || n === 2 || n === 4 || n === 8;
  },
  wait(ta: unknown, index: unknown, value: unknown, timeout?: unknown): string {
    const [equal, t] = waitArgs(ta, index, value, timeout);
    if (!equal) return "not-equal";
    if (t === Infinity) __tsn2_unsupported("Atomics.wait without a timeout on the only thread (it would block forever)");
    __tsn2_sleep_ms(t);
    return "timed-out";
  },
  waitAsync(ta: unknown, index: unknown, value: unknown, timeout?: unknown): any {
    const [equal, t] = waitArgs(ta, index, value, timeout);
    if (!equal) return { async: false, value: "not-equal" };
    if (t === 0) return { async: false, value: "timed-out" };
    // V8's timeout task does not keep Node's process alive: an unref'd timer
    const p = t === Infinity ? new Promise<string>(() => {}) : new Promise<string>((res) => {
      const tm: any = setTimeout(() => res("timed-out"), t);
      if (tm !== null && typeof tm === "object" && typeof tm.unref === "function") tm.unref();
    });
    return { async: true, value: p };
  },
  notify(ta: unknown, index: unknown, count?: unknown): number {
    integerKind(ta, true);
    accessIndex(ta, index);
    if (count !== undefined) toIntegerOrInfinity(count);
    return 0;
  },
};
for (const k of Object.keys(methods)) {
  Object.defineProperty(Atomics, k, { value: methods[k], writable: true, enumerable: false, configurable: true });
}
Object.defineProperty(Atomics, Symbol.toStringTag, { value: "Atomics", writable: false, enumerable: false, configurable: true });
defineEcmaGlobal("Atomics", Atomics);
