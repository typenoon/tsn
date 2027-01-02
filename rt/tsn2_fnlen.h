// A function object's `length`: { writable: false, enumerable: false, configurable: true }, kept outside the slots (like
// `name`) in the high 16 bits of TsnFn2.flags until Object.defineProperty redefines it (then an own slot wins).
// User functions: the ln_ constant `link` defines (hir_args.rs fn_length); bound functions: target length - bound
// arguments; built-ins: the spec lengths below (0 when not listed).
#ifndef TSN2_FNLEN_H
#define TSN2_FNLEN_H

#define TSN2_FN_LEN_SHIFT 16
static inline uint32_t tsn2_fn_len(TsnFn2 *f) { return f->flags >> TSN2_FN_LEN_SHIFT; }
static inline void tsn2_fn_setlen(TsnFn2 *f, double n) {
  uint32_t k = n <= 0 || n != n ? 0 : n >= 65535 ? 65535 : (uint32_t)n;
  f->flags = (f->flags & ((1u << TSN2_FN_LEN_SHIFT) - 1)) | (k << TSN2_FN_LEN_SHIFT);
}
// the own data property descriptor of a function's virtual name / length (Object.getOwnPropertyDescriptor). Both are
// non-writable and configurable; sealing / freezing the function makes them non-configurable too (tsn2_integ.h).
TSN2_FNS TsnV tsn2_fn_virtual_desc(TsnObj2 *o, TsnStr2 *k) {
  static TsnStr2 *kv, *kw, *ke, *kc;
  if (!kv) { kv = tsn2_iname("value"); kw = tsn2_iname("writable"); ke = tsn2_iname("enumerable"); kc = tsn2_iname("configurable"); }
  TsnV v;   // made first: o is not used after an allocation
  if (k == tsn2_k_length) v = tsn2_num(tsn2_fn_len((TsnFn2 *)o));
  else { const char *nm = ((TsnFn2 *)o)->name; v = tsn2_sv(tsn2_str_utf8(nm ? nm : "", nm ? strlen(nm) : 0)); }
  TsnObj2 *d = tsn2_new_plain(4);
  tsn2_obj_addkey_p(d, kv, v); tsn2_obj_addkey_p(d, kw, TSN2_FALSE); tsn2_obj_addkey_p(d, ke, TSN2_FALSE);
  tsn2_obj_addkey_p(d, kc, o->hc->oflags & TSN2_HC_SEALED ? TSN2_FALSE : TSN2_TRUE);
  return tsn2_ov(d);
}

// built-in functions whose spec length is not 0: "Path.to.fn:length", resolved from the global object at start (a path
// a program does not have is skipped)
static const char *const tsn2_fnlen_table[] = {
  "parseInt:2", "parseFloat:1", "isNaN:1", "isFinite:1", "encodeURIComponent:1", "decodeURIComponent:1", "encodeURI:1",
  "decodeURI:1", "queueMicrotask:1", "setTimeout:2", "setInterval:2", "setImmediate:1", "clearTimeout:1", "clearInterval:1",
  "clearImmediate:1",
  "Object:1", "Function:1", "Array:1", "String:1", "Number:1", "Boolean:1", "Error:1", "TypeError:1", "RangeError:1",
  "SyntaxError:1", "ReferenceError:1", "EvalError:1", "URIError:1", "AggregateError:2", "Promise:1", "RegExp:2", "Date:7",
  "Proxy:2", "ArrayBuffer:1", "SharedArrayBuffer:1", "DataView:1", "BigInt:1", "WeakRef:1", "FinalizationRegistry:1",
  "Int8Array:3", "Uint8Array:3", "Uint8ClampedArray:3", "Int16Array:3", "Uint16Array:3", "Int32Array:3", "Uint32Array:3",
  "Float32Array:3", "Float64Array:3", "BigInt64Array:3", "BigUint64Array:3",
  "Object.assign:2", "Object.create:2", "Object.defineProperty:3", "Object.defineProperties:2", "Object.entries:1",
  "Object.freeze:1", "Object.fromEntries:1", "Object.getOwnPropertyDescriptor:2", "Object.getOwnPropertyDescriptors:1",
  "Object.getOwnPropertyNames:1", "Object.getOwnPropertySymbols:1", "Object.getPrototypeOf:1", "Object.is:2",
  "Object.isExtensible:1", "Object.isFrozen:1", "Object.isSealed:1", "Object.keys:1", "Object.preventExtensions:1",
  "Object.seal:1", "Object.setPrototypeOf:2", "Object.values:1", "Object.hasOwn:2", "Object.groupBy:2",
  "Object.prototype.hasOwnProperty:1", "Object.prototype.isPrototypeOf:1", "Object.prototype.propertyIsEnumerable:1",
  "Object.prototype.__defineGetter__:2", "Object.prototype.__defineSetter__:2", "Object.prototype.__lookupGetter__:1",
  "Object.prototype.__lookupSetter__:1",
  "Function.prototype.apply:2", "Function.prototype.bind:1", "Function.prototype.call:1",
  "Array.from:1", "Array.isArray:1",
  "Array.prototype.at:1", "Array.prototype.concat:1", "Array.prototype.copyWithin:2", "Array.prototype.every:1",
  "Array.prototype.fill:1", "Array.prototype.filter:1", "Array.prototype.find:1", "Array.prototype.findIndex:1",
  "Array.prototype.findLast:1", "Array.prototype.findLastIndex:1", "Array.prototype.flatMap:1", "Array.prototype.forEach:1",
  "Array.prototype.includes:1", "Array.prototype.indexOf:1", "Array.prototype.join:1", "Array.prototype.lastIndexOf:1",
  "Array.prototype.map:1", "Array.prototype.push:1", "Array.prototype.reduce:1", "Array.prototype.reduceRight:1",
  "Array.prototype.slice:2", "Array.prototype.some:1", "Array.prototype.sort:1", "Array.prototype.splice:2",
  "Array.prototype.toSorted:1", "Array.prototype.toSpliced:2", "Array.prototype.unshift:1", "Array.prototype.with:2",
  "String.fromCharCode:1", "String.fromCodePoint:1", "String.raw:1",
  "String.prototype.at:1", "String.prototype.charAt:1", "String.prototype.charCodeAt:1", "String.prototype.codePointAt:1",
  "String.prototype.concat:1", "String.prototype.endsWith:1", "String.prototype.includes:1", "String.prototype.indexOf:1",
  "String.prototype.lastIndexOf:1", "String.prototype.localeCompare:1", "String.prototype.match:1",
  "String.prototype.matchAll:1", "String.prototype.padEnd:1", "String.prototype.padStart:1", "String.prototype.repeat:1",
  "String.prototype.replace:2", "String.prototype.replaceAll:2", "String.prototype.search:1", "String.prototype.slice:2",
  "String.prototype.split:2", "String.prototype.startsWith:1", "String.prototype.substring:2", "String.prototype.substr:2",
  "Number.isFinite:1", "Number.isInteger:1", "Number.isNaN:1", "Number.isSafeInteger:1", "Number.parseFloat:1",
  "Number.parseInt:2", "Number.prototype.toExponential:1", "Number.prototype.toFixed:1", "Number.prototype.toPrecision:1",
  "Number.prototype.toString:1",
  "Math.abs:1", "Math.acos:1", "Math.acosh:1", "Math.asin:1", "Math.asinh:1", "Math.atan:1", "Math.atanh:1", "Math.atan2:2",
  "Math.cbrt:1", "Math.ceil:1", "Math.clz32:1", "Math.cos:1", "Math.cosh:1", "Math.exp:1", "Math.expm1:1", "Math.floor:1",
  "Math.fround:1", "Math.hypot:2", "Math.imul:2", "Math.log:1", "Math.log1p:1", "Math.log10:1", "Math.log2:1", "Math.max:2",
  "Math.min:2", "Math.pow:2", "Math.round:1", "Math.sign:1", "Math.sin:1", "Math.sinh:1", "Math.sqrt:1", "Math.tan:1",
  "Math.tanh:1", "Math.trunc:1",
  "JSON.parse:2", "JSON.stringify:3",
  "Map.groupBy:2", "Map.prototype.get:1", "Map.prototype.set:2", "Map.prototype.has:1", "Map.prototype.delete:1",
  "Map.prototype.forEach:1",
  "Set.prototype.add:1", "Set.prototype.has:1", "Set.prototype.delete:1", "Set.prototype.forEach:1",
  "Set.prototype.union:1", "Set.prototype.intersection:1", "Set.prototype.difference:1",
  "Set.prototype.symmetricDifference:1", "Set.prototype.isSubsetOf:1", "Set.prototype.isSupersetOf:1",
  "Set.prototype.isDisjointFrom:1",
  "WeakMap.prototype.get:1", "WeakMap.prototype.set:2", "WeakMap.prototype.has:1", "WeakMap.prototype.delete:1",
  "WeakSet.prototype.add:1", "WeakSet.prototype.has:1", "WeakSet.prototype.delete:1",
  "Promise.all:1", "Promise.allSettled:1", "Promise.any:1", "Promise.race:1", "Promise.reject:1", "Promise.resolve:1",
  "Promise.prototype.then:2", "Promise.prototype.catch:1", "Promise.prototype.finally:1",
  "Reflect.apply:3", "Reflect.construct:2", "Reflect.defineProperty:3", "Reflect.deleteProperty:2", "Reflect.get:2",
  "Reflect.getOwnPropertyDescriptor:2", "Reflect.getPrototypeOf:1", "Reflect.has:2", "Reflect.isExtensible:1",
  "Reflect.ownKeys:1", "Reflect.preventExtensions:1", "Reflect.set:3", "Reflect.setPrototypeOf:2",
  "Symbol.for:1", "Symbol.keyFor:1",
  "RegExp.escape:1", "RegExp.prototype.exec:1", "RegExp.prototype.test:1",
  "Date.UTC:7", "Date.parse:1", "Date.prototype.setDate:1", "Date.prototype.setFullYear:3", "Date.prototype.setHours:4",
  "Date.prototype.setMilliseconds:1", "Date.prototype.setMinutes:3", "Date.prototype.setMonth:2",
  "Date.prototype.setSeconds:2", "Date.prototype.setTime:1", "Date.prototype.setUTCDate:1",
  "Date.prototype.setUTCFullYear:3", "Date.prototype.setUTCHours:4", "Date.prototype.setUTCMilliseconds:1",
  "Date.prototype.setUTCMinutes:3", "Date.prototype.setUTCMonth:2", "Date.prototype.setUTCSeconds:2",
  "Date.prototype.toJSON:1",
  "Error.captureStackTrace:2", "Proxy.revocable:2", "BigInt.asIntN:2", "BigInt.asUintN:2", "ArrayBuffer.isView:1",
  "ArrayBuffer.prototype.slice:2",
  "Iterator.from:1", "Iterator.prototype.map:1", "Iterator.prototype.filter:1", "Iterator.prototype.take:1",
  "Iterator.prototype.drop:1", "Iterator.prototype.flatMap:1", "Iterator.prototype.reduce:1", "Iterator.prototype.forEach:1",
  "Iterator.prototype.some:1", "Iterator.prototype.every:1", "Iterator.prototype.find:1",
};
// run at start, after every built-in is installed (tsn2_start)
TSN2_FN TSN2_RCOLD void tsn2_fnlen_init(void) {
  for (size_t i = 0; i < sizeof tsn2_fnlen_table / sizeof tsn2_fnlen_table[0]; i++) {
    const char *e = tsn2_fnlen_table[i], *c = strchr(e, ':');
    TsnObj2 *o = tsn2_global; const char *p = e;
    if (!strncmp(e, "Function.prototype.", 19)) { o = tsn2_function_proto; p = e + 19; }   // (no global Function yet)
    while (o && p < c) {
      const char *q = memchr(p, '.', (size_t)(c - p)); if (!q) q = c;
      TsnStr2 *k = tsn2_intern_str(tsn2_str_utf8(p, (size_t)(q - p)));
      int j = tsn2_hc_find(o->hc, k);
      TsnV v = j >= 0 && !(tsn2_hc_attr(o->hc, (uint32_t)j) & TSN2_A_ACC) ? *tsn2_slot(o, (uint32_t)j) : TSN2_UNDEF;
      o = tsn2_isobj(v) ? tsn2_o(v) : NULL;
      p = q + 1;
    }
    if (o && o->hc->kind == TSN2_K_FUNC) tsn2_fn_setlen((TsnFn2 *)o, atoi(c + 1));
  }
}
#endif
