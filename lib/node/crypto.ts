// node:crypto for v2: createHash / createHmac / hash (md5, sha1, sha224, sha256, sha384, sha512), randomBytes, randomFillSync,
// randomInt, randomUUID, getRandomValues, timingSafeEqual, getHashes, getCurves, getCiphers (the names of the ciphers
// internal/crypto_keys.ts's Cipheriv / Decipheriv handle), and argon2 / argon2Sync / createECDH (functions, as in Node, that
// say they are not here when called). The digests run natively (rt/tsn2_hash.h); the hash
// state lives in a Uint8Array this module holds. Strings are hashed as their bytes in the given encoding (default utf8, a lone
// surrogate as U+FFFD, as Node does), through Buffer.from.
//
// Not here yet (reported as not supported, never computed differently): the callback forms of randomBytes / randomFill /
// randomInt (they need the event loop), key derivation other than PBKDF2 and HKDF (Argon2), createECDH, and the digests Node
// has through OpenSSL that this file does not implement (sha3, shake, sm3, blake2, ripemd160, md4, md5-sha1, sha512-224/256).
import { Buffer } from "./buffer.ts";
import { Uint8Array, ArrayBuffer } from "./internal/bytes.ts";
import { DOMException } from "./internal/event_target.ts";
import { defineGlobal, defineGlobalGetter } from "./internal/globals.ts";
import {
  KeyObject, Sign, Verify, Cipheriv, Decipheriv, createPrivateKey, createPublicKey, createSecretKey, createSign, createVerify, sign, verify,
  generateKeyPairSync, generateKeyPair, createCipheriv, createDecipheriv, constants, secretBytes, diffieHellman, ciphers,
} from "./internal/crypto_keys.ts";
import { X509Base } from "./internal/x509.ts";
import { invalidArgType, codedError, codedTypeError, codedRangeError, outOfRange, describeReceived } from "./internal/errors.ts";

declare function __tsn2_unsupported(what: string): never;
declare function __tsn2_hash_ctx_size(): number;
declare function __tsn2_hash_outlen(algo: number): number;
declare function __tsn2_hash_init(ctx: unknown, algo: number): void;
declare function __tsn2_hash_update(ctx: unknown, data: unknown): void;
declare function __tsn2_hash_final(ctx: unknown, out: unknown): void;
declare function __tsn2_random_fill(view: unknown, offset: number, size: number): void;

// The ids rt/tsn2_hash.h uses (TSN2_HASH_*), and the names OpenSSL accepts for them (EVP_get_digestbyname's aliases, lower
// case); the first name of each list is the canonical one.
const DIGEST_NAMES: string[][] = [
  ["md5", "rsa-md5"],
  ["sha1", "sha-1", "sha1withrsaencryption", "rsa-sha1"],
  ["sha256", "sha-256", "sha2-256", "sha256withrsaencryption", "rsa-sha256"],
  ["sha224", "sha-224", "sha2-224", "sha224withrsaencryption", "rsa-sha224"],
  ["sha512", "sha-512", "sha2-512", "sha512withrsaencryption", "rsa-sha512"],
  ["sha384", "sha-384", "sha2-384", "sha384withrsaencryption", "rsa-sha384"],
];
const OTHER_DIGESTS: string[] = [
  "md4", "md5-sha1", "ripemd160", "rmd160", "ripemd", "ripemd-160", "sha512-224", "sha512-256", "sha3-224", "sha3-256",
  "sha3-384", "sha3-512", "shake128", "shake256", "sm3", "blake2b512", "blake2s256", "id-rsassa-pkcs1-v1_5-with-sha3-224",
  "id-rsassa-pkcs1-v1_5-with-sha3-256", "id-rsassa-pkcs1-v1_5-with-sha3-384", "id-rsassa-pkcs1-v1_5-with-sha3-512",
];

// Algorithm name -> id; -1 when Node knows it and this file does not implement it, -2 when it is unknown.
function algoId(algorithm: string): number {
  const a = algorithm.toLowerCase();
  for (let i = 0; i < DIGEST_NAMES.length; i++) if (DIGEST_NAMES[i].indexOf(a) !== -1) return i;
  if (OTHER_DIGESTS.indexOf(a) !== -1) return -1;
  return -2;
}

function notImplemented(what: string, algorithm: string): never {
  return __tsn2_unsupported(`crypto.${what} with the algorithm ${algorithm} (supported: md5, sha1, sha224, sha256, sha384, sha512)`);
}

// The bytes of data for update(): a string in an encoding, or a Buffer / TypedArray / DataView.
function dataBytes(data: unknown, encoding: unknown, name: string): Uint8Array {
  if (typeof data === "string") return Buffer.from(data, (encoding ?? "utf8") as string);
  if (ArrayBuffer.isView(data)) return data as Uint8Array;
  throw invalidArgType(name, "string or an instance of Buffer, TypedArray, or DataView", data);
}

function newCtx(id: number): Uint8Array {
  const ctx = new Uint8Array(__tsn2_hash_ctx_size());
  __tsn2_hash_init(ctx, id);
  return ctx;
}

function finish(ctx: Uint8Array, id: number): Buffer {
  const out = Buffer.alloc(__tsn2_hash_outlen(id));
  __tsn2_hash_final(ctx, out);
  return out;
}

function encodeDigest(bytes: Buffer, encoding: unknown): string | Buffer {
  if (encoding === undefined || encoding === "buffer") return bytes;
  return bytes.toString(encoding as string);
}

export class Hash {
  _id: number;
  _ctx: Uint8Array;
  _done: boolean;
  constructor(algorithm: string | number, options?: unknown) {
    if (typeof algorithm === "number") {
      this._id = algorithm;
    } else {
      if (typeof algorithm !== "string") throw invalidArgType("algorithm", "string", algorithm);
      const id = algoId(algorithm);
      if (id === -1) notImplemented("createHash", algorithm);
      if (id === -2) throw new Error("Digest method not supported");
      this._id = id;
    }
    if (options !== undefined && options !== null && (options as { outputLength?: unknown }).outputLength !== undefined) {
      __tsn2_unsupported("crypto.createHash with options.outputLength");
    }
    this._ctx = newCtx(this._id);
    this._done = false;
  }
  update(data: unknown, inputEncoding?: string): this {
    if (this._done) throw codedError("ERR_CRYPTO_HASH_FINALIZED", "Digest already called");
    __tsn2_hash_update(this._ctx, dataBytes(data, inputEncoding, "data"));
    return this;
  }
  digest(encoding?: string): any {
    if (this._done) throw codedError("ERR_CRYPTO_HASH_FINALIZED", "Digest already called");
    this._done = true;
    return encodeDigest(finish(this._ctx, this._id), encoding);
  }
  copy(options?: unknown): Hash {
    if (this._done) throw codedError("ERR_CRYPTO_HASH_FINALIZED", "Digest already called");
    const h = new Hash(this._id, options);
    h._ctx.set(this._ctx);
    return h;
  }
}

export function createHash(algorithm: string, options?: unknown): Hash {
  return new Hash(algorithm, options);
}

// crypto.hash(algorithm, data[, outputEncoding]) (Node 21.7+): a one-shot digest, hex by default.
export function hash(algorithm: string, data: unknown, outputEncoding: string = "hex"): any {
  if (typeof algorithm !== "string") throw invalidArgType("algorithm", "string", algorithm);
  if (typeof data !== "string" && !ArrayBuffer.isView(data)) {
    throw invalidArgType("data", "string or an instance of Buffer, TypedArray, or DataView", data);
  }
  return new Hash(algorithm).update(data).digest(outputEncoding);
}

// HMAC (RFC 2104): H((K ^ opad) || H((K ^ ipad) || msg)), a key longer than the block size replaced by its digest.
export class Hmac {
  _id: number;
  _inner: Uint8Array;
  _opad: Buffer;
  _done: boolean;
  constructor(algorithm: string, key: unknown, options?: unknown) {
    if (typeof algorithm !== "string") throw invalidArgType("hmac", "string", algorithm);
    // HMAC looks the digest up with EVP_get_digestbyname, which ignores trailing spaces (Node: "sha256 " works)
    let name = algorithm;
    while (name.length > 0 && name.charCodeAt(name.length - 1) === 32) name = name.slice(0, name.length - 1);
    const id = algoId(name);
    if (id === -1) notImplemented("createHmac", algorithm);
    if (id === -2) throw codedTypeError("ERR_CRYPTO_INVALID_DIGEST", "Invalid digest: " + algorithm);
    let k: Uint8Array;
    if (typeof key === "string") k = Buffer.from(key, "utf8");
    else if (ArrayBuffer.isView(key)) k = Buffer.from((key as Uint8Array).buffer, (key as Uint8Array).byteOffset, (key as Uint8Array).byteLength);
    else if (key instanceof ArrayBuffer) k = Buffer.from(key);
    else if (key instanceof KeyObject) k = secretBytes(key);
    else throw invalidArgType("key", "string or an instance of ArrayBuffer, Buffer, TypedArray, DataView, KeyObject, or CryptoKey", key);
    const block = id >= 4 ? 128 : 64;
    if (k.length > block) {
      const c = newCtx(id);
      __tsn2_hash_update(c, k);
      k = finish(c, id);
    }
    const ipad = Buffer.alloc(block);
    const opad = Buffer.alloc(block);
    for (let i = 0; i < block; i++) {
      const b = i < k.length ? k[i] : 0;
      ipad[i] = b ^ 0x36;
      opad[i] = b ^ 0x5c;
    }
    this._id = id;
    this._inner = newCtx(id);
    __tsn2_hash_update(this._inner, ipad);
    this._opad = opad;
    this._done = false;
  }
  update(data: unknown, inputEncoding?: string): this {
    if (this._done) throw codedError("ERR_CRYPTO_HASH_FINALIZED", "Digest already called");
    __tsn2_hash_update(this._inner, dataBytes(data, inputEncoding, "data"));
    return this;
  }
  // As in Node, a second digest() gives an empty result (Hash throws there).
  digest(encoding?: string): any {
    if (this._done) return encodeDigest(Buffer.alloc(0), encoding);
    this._done = true;
    const inner = finish(this._inner, this._id);
    const outer = newCtx(this._id);
    __tsn2_hash_update(outer, this._opad);
    __tsn2_hash_update(outer, inner);
    return encodeDigest(finish(outer, this._id), encoding);
  }
}

export function createHmac(algorithm: string, key: unknown, options?: unknown): Hmac {
  return new Hmac(algorithm, key, options);
}

// ---- PBKDF2 (RFC 8018) with the HMAC above: pbkdf2Sync, pbkdf2 (node-forge's pkcs5 uses them when they exist) ----
function pbkdf2Bytes(password: unknown, salt: unknown, iterations: unknown, keylen: unknown, digest: unknown): Buffer {
  if (typeof digest !== "string") throw invalidArgType("digest", "string", digest);
  const P = dataBytes(password, undefined, "password"), S = dataBytes(salt, undefined, "salt");
  if (typeof iterations !== "number") throw invalidArgType("iterations", "number", iterations);
  if (!(iterations >= 1 && iterations <= 2147483647) || Math.floor(iterations) !== iterations) throw outOfRange("iterations", ">= 1 && <= 2147483647", iterations);
  if (typeof keylen !== "number") throw invalidArgType("keylen", "number", keylen);
  if (!(keylen >= 0 && keylen <= 2147483647) || Math.floor(keylen) !== keylen) throw outOfRange("keylen", ">= 0 && <= 2147483647", keylen);
  const id = algoId(digest);
  if (id === -1) notImplemented("pbkdf2", digest);
  if (id === -2) throw codedTypeError("ERR_CRYPTO_INVALID_DIGEST", "Invalid digest: " + digest);
  // the HMAC key's two pads, hashed once: every HMAC of the loop starts from a copy of these states
  const block = id >= 4 ? 128 : 64;
  let k: Uint8Array = P;
  if (k.length > block) {
    const c = newCtx(id);
    __tsn2_hash_update(c, k);
    k = finish(c, id);
  }
  const ipad = Buffer.alloc(block), opad = Buffer.alloc(block);
  for (let i = 0; i < block; i++) {
    const b = i < k.length ? k[i] : 0;
    ipad[i] = b ^ 0x36;
    opad[i] = b ^ 0x5c;
  }
  const inner0 = newCtx(id), outer0 = newCtx(id);
  __tsn2_hash_update(inner0, ipad);
  __tsn2_hash_update(outer0, opad);
  const hmac = (data: Uint8Array, more: Uint8Array | null): Buffer => {
    const inner = new Uint8Array(inner0);
    __tsn2_hash_update(inner, data);
    if (more !== null) __tsn2_hash_update(inner, more);
    const outer = new Uint8Array(outer0);
    __tsn2_hash_update(outer, finish(inner, id));
    return finish(outer, id);
  };
  const hLen = __tsn2_hash_outlen(id);
  const out = Buffer.alloc(keylen);
  const counter = Buffer.alloc(4);
  for (let pos = 0, blockNo = 1; pos < keylen; pos += hLen, blockNo++) {
    counter[0] = blockNo >>> 24; counter[1] = (blockNo >>> 16) & 255; counter[2] = (blockNo >>> 8) & 255; counter[3] = blockNo & 255;
    let u = hmac(S, counter);
    const t = Buffer.from(u);
    for (let i = 1; i < iterations; i++) {
      u = hmac(u, null);
      for (let j = 0; j < hLen; j++) t[j] ^= u[j];
    }
    for (let j = 0; j < hLen && pos + j < keylen; j++) out[pos + j] = t[j];
  }
  return out;
}
export function pbkdf2Sync(password: unknown, salt: unknown, iterations: number, keylen: number, digest: string): Buffer {
  return pbkdf2Bytes(password, salt, iterations, keylen, digest);
}
export function pbkdf2(password: unknown, salt: unknown, iterations: number, keylen: number, digest: unknown, callback: unknown): void {
  if (typeof digest === "function") throw invalidArgType("digest", "string", undefined);
  if (typeof callback !== "function") throw invalidArgType("callback", "function", callback);
  const key = pbkdf2Bytes(password, salt, iterations, keylen, digest);   // (argument errors are thrown here, as in Node)
  setImmediate(() => (callback as (e: Error | null, k: Buffer) => void)(null, key));
}

// ---- HKDF (RFC 5869) with the same HMAC: hkdfSync, hkdf. The result is an ArrayBuffer, as in Node ----
function byteSource(v: unknown, name: string): Uint8Array {
  if (typeof v === "string") return Buffer.from(v, "utf8");
  if (ArrayBuffer.isView(v)) return new Uint8Array((v as Uint8Array).buffer, (v as Uint8Array).byteOffset, (v as Uint8Array).byteLength);
  if (v instanceof ArrayBuffer) return new Uint8Array(v);
  throw invalidArgType(name, "string or an instance of ArrayBuffer, TypedArray, DataView, or Buffer", v);
}
function hkdfArgs(digest: unknown, ikm: unknown, salt: unknown, info: unknown, keylen: unknown): () => ArrayBuffer {
  if (typeof digest !== "string") throw invalidArgType("digest", "string", digest);
  let key: Uint8Array;
  if (ikm instanceof KeyObject) key = secretBytes(ikm);
  else if (ikm instanceof ArrayBuffer) key = new Uint8Array(ikm);
  else if (typeof ikm === "string") key = Buffer.from(ikm, "utf8");
  else if (ArrayBuffer.isView(ikm)) key = new Uint8Array((ikm as Uint8Array).buffer, (ikm as Uint8Array).byteOffset, (ikm as Uint8Array).byteLength);
  else throw invalidArgType("ikm", "string or an instance of SecretKeyObject, ArrayBuffer, TypedArray, DataView, or Buffer", ikm);
  const S = byteSource(salt, "salt"), I = byteSource(info, "info");
  if (typeof keylen !== "number") throw invalidArgType("length", "number", keylen);
  if (Math.floor(keylen) !== keylen) throw outOfRange("length", "an integer", keylen);
  if (!(keylen >= 0 && keylen <= 9007199254740991)) throw outOfRange("length", ">= 0 && <= 9007199254740991", keylen);
  if (I.byteLength > 1024) throw outOfRange("info", "must not contain more than 1024 bytes", I.byteLength);
  const id = algoId(digest);
  if (id === -1) notImplemented("hkdf", digest);
  if (id === -2) throw codedTypeError("ERR_CRYPTO_INVALID_DIGEST", "Invalid digest: " + digest);
  const hLen = __tsn2_hash_outlen(id);
  if (keylen > 255 * hLen) throw codedRangeError("ERR_CRYPTO_INVALID_KEYLEN", "Invalid key length");
  const K = Uint8Array.from(key), Sc = Uint8Array.from(S), Ic = Uint8Array.from(I);
  return () => {
    if (keylen === 0) throw new Error("Deriving bits failed");   // (as Node's HKDF job)
    // extract: PRK = HMAC(salt, IKM) (an empty salt is hLen zero bytes: the same HMAC key); expand: T(i) = HMAC(PRK, T(i-1) || info || i)
    const prk = createHmac(digest as string, Sc).update(K).digest() as Buffer;
    const out = new ArrayBuffer(keylen), view = new Uint8Array(out);
    let t: Uint8Array = new Uint8Array(0);
    for (let pos = 0, i = 1; pos < keylen; pos += hLen, i++) {
      t = createHmac(digest as string, prk).update(t).update(Ic).update(Buffer.from([i])).digest() as Buffer;
      for (let j = 0; j < hLen && pos + j < keylen; j++) view[pos + j] = t[j];
    }
    prk.fill(0);
    return out;
  };
}
export function hkdfSync(digest: string, ikm: unknown, salt: unknown, info: unknown, keylen: number): ArrayBuffer {
  return hkdfArgs(digest, ikm, salt, info, keylen)();
}
export function hkdf(digest: string, ikm: unknown, salt: unknown, info: unknown, keylen: number, callback: unknown): void {
  const run = hkdfArgs(digest, ikm, salt, info, keylen);
  if (typeof callback !== "function") throw invalidArgType("callback", "function", callback);
  setImmediate(() => {
    let r: ArrayBuffer;
    try { r = run(); } catch (e) { (callback as (e: unknown) => void)(e); return; }
    (callback as (e: Error | null, k: ArrayBuffer) => void)(null, r);
  });
}

export function getHashes(): string[] {
  return ["md5", "sha1", "sha224", "sha256", "sha384", "sha512"];
}

export function getCiphers(): string[] {
  return ciphers();
}

declare function __tsn2_ossl_curve_names(): string;
export function getCurves(): string[] {
  const names = __tsn2_ossl_curve_names();
  return names === "" ? [] : names.split("\n").sort();
}

// ---- Argon2 (Node 24.7+): argon2(algorithm, parameters, callback) and argon2Sync(algorithm, parameters) ----
// Key derivation without a password-hashing primitive is not here (PBKDF2 and HKDF above are): these are functions, as in
// Node (a feature test looking for them finds them), and a program that derives with them gets the error rather than a
// key derived differently.
export function argon2(...args: unknown[]): never {
  __tsn2_unsupported("crypto.argon2 (Argon2 key derivation)");
}
export function argon2Sync(...args: unknown[]): never {
  __tsn2_unsupported("crypto.argon2Sync (Argon2 key derivation)");
}

// createECDH(curveName): Node's crypto.ECDH class. Its setPrivateKey has to derive the public key from a private scalar, which
// no primitive here does yet; the call says so (the import compiles, and a program that needs it fails loudly rather than with
// a key derived differently).
export function createECDH(...args: unknown[]): never {
  __tsn2_unsupported("crypto.createECDH");
}

// ---- randomness ----

function noCallback(name: string, callback: unknown): void {
  if (callback !== undefined) __tsn2_unsupported(`crypto.${name} with a callback`);
}

export function randomBytes(size: number, callback?: unknown): Buffer {
  noCallback("randomBytes", callback);
  if (typeof size !== "number") throw invalidArgType("size", "number", size);
  if (!(size >= 0 && size <= 2147483647)) throw outOfRange("size", ">= 0 && <= 2147483647", size);
  const b = Buffer.alloc(size);
  __tsn2_random_fill(b, 0, b.length);
  return b;
}
export const pseudoRandomBytes = randomBytes;

function viewOf(buf: unknown): Uint8Array {
  if (ArrayBuffer.isView(buf)) {
    const v = buf as Uint8Array;
    return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
  }
  if (buf instanceof ArrayBuffer) return new Uint8Array(buf);
  throw invalidArgType("buf", "an instance of ArrayBuffer or ArrayBufferView", buf);
}

// randomFillSync(buf[, offset[, size]]): offset and size count elements of buf (Node's assertOffset / assertSize).
export function randomFillSync<T>(buf: T, offset: number = 0, size?: number): T {
  const bytes = viewOf(buf);
  const elementSize = ArrayBuffer.isView(buf) ? ((buf as unknown as { BYTES_PER_ELEMENT?: number }).BYTES_PER_ELEMENT ?? 1) : 1;
  const length = bytes.length;
  if (typeof offset !== "number") throw invalidArgType("offset", "number", offset);
  const off = offset * elementSize;
  if (!(off >= 0 && off <= length)) throw outOfRange("offset", `>= 0 && <= ${length}`, offset);
  let n = length - off;
  if (size !== undefined) {
    if (typeof size !== "number") throw invalidArgType("size", "number", size);
    n = size * elementSize;
    if (!(n >= 0 && n + off <= length)) throw outOfRange("size + offset", `<= ${length}`, n + off);
  }
  if (n > 0) __tsn2_random_fill(bytes, off, n);
  return buf;
}

export function randomFill(buf: unknown, a?: unknown, b?: unknown, c?: unknown): void {
  __tsn2_unsupported("crypto.randomFill (callback form)");
}

// getRandomValues(typedArray): integer typed arrays only, at most 65536 bytes (Web Crypto).
export function getRandomValues<T>(array: T): T {
  if (!ArrayBuffer.isView(array)) throw invalidArgType("typedArray", "an instance of Int8Array, Int16Array, Int32Array, Uint8Array, Uint16Array, Uint32Array, Uint8ClampedArray, BigInt64Array, or BigUint64Array", array);
  const v = viewOf(array);
  if (v.length > 65536) {
    __tsn2_unsupported("crypto.getRandomValues over 65536 bytes (a QuotaExceededError DOMException)");
  }
  __tsn2_random_fill(v, 0, v.length);
  return array;
}

const RAND_MAX = 0xffffffffffff; // 2^48 - 1

function notSafeInteger(name: string, v: unknown): TypeError {
  return codedTypeError("ERR_INVALID_ARG_TYPE", `The "${name}" argument must be a safe integer. ${describeReceived(v)}`);
}

// How ERR_OUT_OF_RANGE shows an integer above 2^32 (addNumericalSeparator): digits grouped by three with "_".
function separated(n: number): string {
  let s = String(n);
  if (!Number.isInteger(n) || Math.abs(n) <= 4294967296) return s;
  const neg = s[0] === "-";
  if (neg) s = s.slice(1);
  let out = "";
  let i = s.length;
  for (; i >= 4; i -= 3) out = "_" + s.slice(i - 3, i) + out;
  return (neg ? "-" : "") + s.slice(0, i) + out;
}

function draw48(): number {
  const b = new Uint8Array(6);
  __tsn2_random_fill(b, 0, 6);
  let v = 0;
  for (let i = 0; i < 6; i++) v = v * 256 + b[i];
  return v;
}

// randomInt([min, ]max[, callback]): a uniform integer in [min, max), by rejection sampling of 48-bit draws as Node does.
export function randomInt(a: number, b?: unknown, c?: unknown): number {
  let min = 0;
  let max: unknown = a;
  let cb: unknown = undefined;
  if (typeof b === "undefined" || typeof b === "function") {
    cb = b;
  } else {
    min = a;
    max = b;
    cb = c;
  }
  noCallback("randomInt", cb);
  const minNotSpecified = typeof b === "undefined" || typeof b === "function";
  if (!Number.isSafeInteger(min)) throw notSafeInteger("min", min);
  if (!Number.isSafeInteger(max)) throw notSafeInteger("max", max);
  const hi = max as number;
  if (hi <= min) {
    throw codedRangeError("ERR_OUT_OF_RANGE", `The value of "max" is out of range. It must be greater than the value of "min" (${min}). Received ${separated(hi)}`);
  }
  const range = hi - min;
  if (!(range <= RAND_MAX)) {
    const name = minNotSpecified ? "max" : "max - min";
    throw codedRangeError("ERR_OUT_OF_RANGE", `The value of "${name}" is out of range. It must be <= ${RAND_MAX}. Received ${separated(range)}`);
  }
  const limit = RAND_MAX - (RAND_MAX % range);
  let x = draw48();
  while (x >= limit) x = draw48();
  return min + (x % range);
}

const HEX = "0123456789abcdef";

export function randomUUID(options?: unknown): string {
  const b = new Uint8Array(16);
  __tsn2_random_fill(b, 0, 16);
  b[6] = (b[6] & 0x0f) | 0x40;
  b[8] = (b[8] & 0x3f) | 0x80;
  let out = "";
  for (let i = 0; i < 16; i++) {
    if (i === 4 || i === 6 || i === 8 || i === 10) out += "-";
    out += HEX[b[i] >> 4] + HEX[b[i] & 15];
  }
  return out;
}

// Constant-time comparison (no early exit), as OpenSSL's CRYPTO_memcmp.
export function timingSafeEqual(a: unknown, b: unknown): boolean {
  const x = viewOf(a);
  const y = viewOf(b);
  if (x.length !== y.length) {
    throw codedRangeError("ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH", "Input buffers must have the same byte length");
  }
  let diff = 0;
  for (let i = 0; i < x.length; i++) diff = diff | (x[i] ^ y[i]);
  return diff === 0;
}

// ---- Web Crypto (crypto.webcrypto, the global `crypto`; lib/internal/crypto/webcrypto.js): getRandomValues, randomUUID and
// subtle.digest (SHA-1 / SHA-256 / SHA-384 / SHA-512). The other SubtleCrypto operations reject with a NotSupportedError
// DOMException saying "not supported yet" (they need keys, which net/'s C API does not have) ----
const WEB_DIGESTS: string[][] = [["SHA-1", "sha1"], ["SHA-256", "sha256"], ["SHA-384", "sha384"], ["SHA-512", "sha512"]];
// Node 24+ digests (SHA3-*, cSHAKE*): known names this file does not compute, refused rather than called unrecognized
const OTHER_WEB_DIGESTS: string[] = ["SHA3-256", "SHA3-384", "SHA3-512", "CSHAKE128", "CSHAKE256"];

function webNotSupported(what: string): Promise<never> {
  return Promise.reject(new DOMException("crypto.subtle." + what + " not supported yet", "NotSupportedError"));
}

export class SubtleCrypto {
  // digest(algorithm, data): algorithm is a name or { name }, matched case-insensitively; data a BufferSource, copied when
  // the call is made (as Node does), so later writes to it do not change the result
  digest(algorithm: unknown, data: unknown): Promise<ArrayBuffer> {
    try {
      if (arguments.length < 2) {
        throw codedTypeError("ERR_MISSING_ARGS", "The \"algorithm\" and \"data\" arguments must be specified");
      }
      const name = typeof algorithm === "object" && algorithm !== null ? (algorithm as { name?: unknown }).name : algorithm;
      if (typeof name !== "string") {
        throw codedTypeError("ERR_INVALID_ARG_TYPE", "Failed to execute 'digest' on 'SubtleCrypto': 1st argument is not a string or an object with a 'name' member");
      }
      if (!ArrayBuffer.isView(data) && !(data instanceof ArrayBuffer)) {
        throw codedTypeError("ERR_INVALID_ARG_TYPE", "Failed to execute 'digest' on 'SubtleCrypto': 2nd argument is not instance of ArrayBuffer, Buffer, TypedArray, or DataView.");
      }
      const upper = name.toUpperCase();
      let node = "";
      for (let i = 0; i < WEB_DIGESTS.length; i++) if (WEB_DIGESTS[i][0] === upper) node = WEB_DIGESTS[i][1];
      if (node === "") {
        if (OTHER_WEB_DIGESTS.indexOf(upper) !== -1) return webNotSupported("digest(\"" + name + "\")");
        throw new DOMException("Unrecognized algorithm name", "NotSupportedError");
      }
      const bytes = Buffer.from(viewOf(data));
      const out = createHash(node).update(bytes).digest() as Buffer;
      const ab = new ArrayBuffer(out.length);
      new Uint8Array(ab).set(out);
      return Promise.resolve(ab);
    } catch (e) {
      return Promise.reject(e);
    }
  }
  encrypt(...args: unknown[]): Promise<never> { return webNotSupported("encrypt"); }
  decrypt(...args: unknown[]): Promise<never> { return webNotSupported("decrypt"); }
  sign(...args: unknown[]): Promise<never> { return webNotSupported("sign"); }
  verify(...args: unknown[]): Promise<never> { return webNotSupported("verify"); }
  generateKey(...args: unknown[]): Promise<never> { return webNotSupported("generateKey"); }
  deriveKey(...args: unknown[]): Promise<never> { return webNotSupported("deriveKey"); }
  deriveBits(...args: unknown[]): Promise<never> { return webNotSupported("deriveBits"); }
  importKey(...args: unknown[]): Promise<never> { return webNotSupported("importKey"); }
  exportKey(...args: unknown[]): Promise<never> { return webNotSupported("exportKey"); }
  wrapKey(...args: unknown[]): Promise<never> { return webNotSupported("wrapKey"); }
  unwrapKey(...args: unknown[]): Promise<never> { return webNotSupported("unwrapKey"); }
  get [Symbol.toStringTag](): string { return "SubtleCrypto"; }
}

export const subtle = new SubtleCrypto();

export class Crypto {
  get subtle(): SubtleCrypto { return subtle; }
  getRandomValues<T>(array: T): T { return getRandomValues(array); }
  randomUUID(): string { return randomUUID(); }
  get [Symbol.toStringTag](): string { return "Crypto"; }
}

// crypto.webcrypto, and the global `crypto` (nodelib::GLOBALS): the same object, as in Node
export const webcrypto = new Crypto();
// Node: defineReplaceableLazyAttribute(globalThis, ..., ["crypto"], false): an enumerable getter, no setter
defineGlobalGetter("crypto", webcrypto);
defineGlobal("Crypto", Crypto);
defineGlobal("SubtleCrypto", SubtleCrypto);

// ---- keys, signatures, ciphers (internal/crypto_keys.ts) and certificates ----
export {
  KeyObject, Sign, Verify, Cipheriv, Decipheriv, createPrivateKey, createPublicKey, createSecretKey, createSign, createVerify, sign, verify,
  generateKeyPairSync, generateKeyPair, createCipheriv, createDecipheriv, constants, diffieHellman,
};
// (what the certificate's bytes give: internal/x509.ts; the rest of its members say not supported yet)
export class X509Certificate extends X509Base {
  constructor(buffer: unknown) {
    super(buffer, (algorithm, data) => createHash(algorithm).update(data).digest("hex") as string);
  }
}

export default {
  createHash: createHash, createHmac: createHmac, pbkdf2Sync: pbkdf2Sync, pbkdf2: pbkdf2, hkdfSync: hkdfSync, hkdf: hkdf, diffieHellman, hash: hash, Hash: Hash, Hmac: Hmac, getHashes: getHashes, getCiphers: getCiphers, getCurves: getCurves, argon2: argon2, argon2Sync: argon2Sync, createECDH: createECDH, randomBytes: randomBytes, pseudoRandomBytes: pseudoRandomBytes, randomFillSync: randomFillSync, randomFill: randomFill,
  getRandomValues: getRandomValues, randomInt: randomInt, randomUUID: randomUUID, timingSafeEqual: timingSafeEqual, webcrypto: webcrypto, subtle: subtle,
  KeyObject, createPrivateKey, createPublicKey, createSecretKey, Sign, Verify, createSign, createVerify, sign, verify,
  generateKeyPairSync, generateKeyPair, X509Certificate, Cipheriv, Decipheriv, createCipheriv, createDecipheriv, constants,
};
