// Enumerate only in Node. tsn may expose virtual property tables that differ
// from the values actually read by JavaScript expressions.
const roots = `
  Object Function Boolean Symbol Number BigInt Math Date String RegExp
  Array Map Set WeakMap WeakSet WeakRef FinalizationRegistry
  ArrayBuffer SharedArrayBuffer DataView Atomics
  Uint8Array Uint8ClampedArray Int8Array Uint16Array Int16Array
  Uint32Array Int32Array BigUint64Array BigInt64Array
  Float16Array Float32Array Float64Array
  Error AggregateError EvalError RangeError ReferenceError SyntaxError
  TypeError URIError SuppressedError
  JSON Promise Reflect Proxy Iterator DisposableStack AsyncDisposableStack Intl
`.trim().split(/\s+/);

const paths = new Set([
  "isFinite", "isNaN", "parseFloat", "parseInt", "decodeURI",
  "decodeURIComponent", "encodeURI", "encodeURIComponent",
]);
const skip = new Set([
  "length", "name", "prototype", "constructor",
  "Error.captureStackTrace", "Error.prepareStackTrace", "Error.stackTraceLimit",
]);

function collect(path, owner) {
  for (const key of Object.getOwnPropertyNames(owner)) {
    const member = path + "." + key;
    if (skip.has(key) || skip.has(member)) continue;
    // Accessors may require a branded receiver, e.g. Map.prototype.size.
    const desc = Object.getOwnPropertyDescriptor(owner, key);
    if (!Object.hasOwn(desc, "value")) continue;
    if (!/^[a-zA-Z_$][\w$]*$/.test(key)) throw Error(member);
    paths.add(member);
  }
}

for (const name of roots) {
  const value = globalThis[name];
  paths.add(name);
  collect(name, value);
  if (value.prototype) collect(name + ".prototype", value.prototype);
}
// Exercise shared %TypedArray% methods via one concrete constructor.
collect("Uint8Array", Object.getPrototypeOf(Uint8Array));
collect("Uint8Array.prototype", Object.getPrototypeOf(Uint8Array.prototype));
console.log(JSON.stringify([...paths].sort()));
