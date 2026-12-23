// node:stream for v2: lib/classes/stream.ts (v1's port of Node's streams) adapted to the v2 lib (dynamic objects: `this._write =
// options.write` and typeof argument checks work as in Node; "did the user provide _final" is `userMethod`, an own or subclass
// method that differs from the base class's placeholder). Comments marked `tsn:` are v1's and still describe this file.
//
// Node.js streams, ported from the Node v24.21.0 sources (https://github.com/nodejs/node/tree/v24.21.0/lib/internal/streams).
// License: MIT (Copyright Joyent, Inc. and other Node contributors; full text in Node's LICENSE file; the per-file license
// notices are reproduced at the start of the readable.js / writable.js / duplex.js / transform.js / passthrough.js sections).
//
// Porting rules: logic, functions and state bits correspond one-to-one to the original (function names, variable names and
// comments are kept); only constructs tsn cannot compile are minimally rewritten, each marked `// tsn:` with the reason.
// This one file contains, in order (each section names its source file): internal/errors (the codes used here),
//   internal/streams/utils.js, state.js, legacy.js, destroy.js, end-of-stream.js, readable.js, writable.js, duplex.js,
//   transform.js, passthrough.js, from.js, pipeline.js, add-abort-signal.js,
//   plus the module-level functions of lib/stream.js and lib/stream/promises.js (exported by lib/node/stream.ts, lib/node/stream/promises.ts).
// The last section ("tsn: streams on file descriptors") is not ported: it stands in for Node's C++ layer (pipe_wrap /
// tty_wrap / fs reads and writes) on top of rt/tsn_proc.h natives, for child process stdio, fs.createReadStream / createWriteStream and process.stdin / stdout.
//
// Rewrites that apply throughout (not repeated at each site):
//   - tsn: `state[kState]` (a symbol-keyed bitmap) is the field `state.state`; `state[kXxxValue]` is the field `state.xxxValue`.
//   - tsn: `process.nextTick(fn, a, b)` is kept as is (the compiler supports nextTick with arguments, see src/codegen/nexttick.rs).
//   - tsn: the `debug(...)` calls (only print with NODE_DEBUG=stream) are dropped.
//   - tsn: "did the user provide this method" checks (`typeof stream._final === 'function'`, `stream._writev != null`,
//     `this._construct != null`) are `userMethod(stream, "Stream", "_final")`: in tsn a class always has the method in
//     its method table, so this asks whether that slot still holds Stream's placeholder, or an options function was attached to the instance (src/codegen/hasmeth.rs).
//   - tsn: duck-typing checks on "streams" (`typeof obj.write === 'function'` etc.) are class checks here; every stream
//     descends from Stream, and _readableState / _writableState are Stream fields (null when absent).
//   - tsn: chunks are `unknown` (Buffer, string, anything in object mode); `chunk.length` is written chunkLength(chunk).
//   - tsn: `cb.call(stream, …)` / `ReflectApply(cb, stream, …)` on callbacks are plain calls (tsn callbacks do not receive `this`).
import { EventEmitter, __streamEventSlots } from "../events.ts";
import { StringDecoder } from "../string_decoder.ts";
import { Buffer } from "../buffer.ts";
import { codedError, codedTypeError, codedRangeError, validateAbortSignal } from "./errors.ts";

declare function __tsn2_unsupported(what: string): never;
declare function __tsn2_inspect(v: unknown): string;

type Listener = (...args: any[]) => void;
function inspectString(s: string): string {
  return __tsn2_inspect(s);
}
// v1's NodeError / NodeTypeError / NodeRangeError(code, message)
function NodeError(code: string, message: string): Error {
  return codedError(code, message);
}
function NodeTypeError(code: string, message: string): TypeError {
  return codedTypeError(code, message);
}
function NodeRangeError(code: string, message: string): RangeError {
  return codedRangeError(code, message);
}
// v1's __tsn_has_method(obj, "Stream" | "Transform", m): the method the stream has is not the class's placeholder
function userMethod(obj: object, base: "Stream" | "Transform", m: string): boolean {
  const proto = (base === "Stream" ? Stream.prototype : Transform.prototype) as unknown as Record<string, unknown>;
  const f = (obj as Record<string, unknown>)[m];
  return typeof f === "function" && f !== proto[m];
}

// ---------------------------------------------------------------------------------------------------------------
// internal/errors (only the codes the streams use; messages are identical to Node's)
// ---------------------------------------------------------------------------------------------------------------

// Node's determineSpecificType (the "Received …" part of ERR_INVALID_ARG_TYPE).
function determineSpecificType(value: unknown): string {
  if (value === null) return "null";
  if (value === undefined) return "undefined";
  if (typeof value === "function") return "function";
  if (typeof value === "object") {
    if (value instanceof Buffer) return "an instance of Buffer";
    if (value instanceof Uint8Array) return "an instance of Uint8Array";
    if (value instanceof Error) return "an instance of " + value.name;
    if (Array.isArray(value)) return "an instance of Array";
    return "an instance of Object";
  }
  if (typeof value === "string") {
    let s = value;
    if (s.length > 28) s = s.slice(0, 25) + "...";
    return "type string (" + inspectString(s) + ")";
  }
  if (typeof value === "number") return "type number (" + (value === 0 && 1 / value < 0 ? "-0" : String(value)) + ")";
  if (typeof value === "boolean") return "type boolean (" + String(value) + ")";
  if (typeof value === "bigint") return "type bigint (" + String(value) + "n)";
  return "type " + typeof value;
}

// ERR_INVALID_ARG_TYPE: entries of `expected` starting lower-case are type names, upper-case ones class names (Node's formatting rules).
function formatExpected(expected: string[]): string {
  const types: string[] = [];
  const instances: string[] = [];
  for (const e of expected) {
    if (e.charCodeAt(0) >= 97) types.push(e);
    else instances.push(e);
  }
  const list = (a: string[]): string => {
    if (a.length === 1) return a[0];
    if (a.length === 2) return a[0] + " or " + a[1];
    return a.slice(0, a.length - 1).join(", ") + ", or " + a[a.length - 1];
  };
  let msg = "";
  if (types.length > 0) {
    msg += (types.length > 1 ? "one of type " : "of type ") + list(types);
    if (instances.length > 0) msg += " or ";
  }
  if (instances.length > 0) msg += "an instance of " + list(instances);
  return msg;
}

function ERR_INVALID_ARG_TYPE(name: string, expected: string[], actual: unknown): TypeError {
  const kind = name.endsWith(" argument") ? "" : name.includes(".") ? " property" : " argument";
  return NodeTypeError("ERR_INVALID_ARG_TYPE",
    'The "' + name + '"' + kind + " must be " + formatExpected(expected) + ". Received " + determineSpecificType(actual));
}
function ERR_INVALID_ARG_VALUE(name: string, value: unknown): TypeError {
  let shown: string;
  if (typeof value === "string") shown = inspectString(value);
  else if (typeof value === "number") shown = String(value);
  else if (value === null) shown = "null";
  else if (value === undefined) shown = "undefined";
  else if (typeof value === "boolean") shown = String(value);
  else shown = "[object]";
  const kind = name.includes(".") ? "property" : "argument";
  return NodeTypeError("ERR_INVALID_ARG_VALUE", "The " + kind + " '" + name + "' is invalid. Received " + shown);
}
function ERR_METHOD_NOT_IMPLEMENTED(m: string): Error {
  return NodeError("ERR_METHOD_NOT_IMPLEMENTED", "The " + m + " method is not implemented");
}
function ERR_MULTIPLE_CALLBACK(): Error {
  return NodeError("ERR_MULTIPLE_CALLBACK", "Callback called multiple times");
}
function ERR_OUT_OF_RANGE(name: string, range: string, received: number): RangeError {
  return NodeRangeError("ERR_OUT_OF_RANGE",
    'The value of "' + name + '" is out of range. It must be ' + range + ". Received " + addNumericalSeparator(String(received)));
}
function addNumericalSeparator(val: string): string {
  let res = "";
  let i = val.length;
  const start = val[0] === "-" ? 1 : 0;
  for (; i >= start + 4; i -= 3) res = "_" + val.slice(i - 3, i) + res;
  return val.slice(0, i) + res;
}
function ERR_STREAM_ALREADY_FINISHED(m: string): Error {
  return NodeError("ERR_STREAM_ALREADY_FINISHED", "Cannot call " + m + " after a stream was finished");
}
function ERR_STREAM_CANNOT_PIPE(): Error {
  return NodeError("ERR_STREAM_CANNOT_PIPE", "Cannot pipe, not readable");
}
function ERR_STREAM_DESTROYED(m: string): Error {
  return NodeError("ERR_STREAM_DESTROYED", "Cannot call " + m + " after a stream was destroyed");
}
function ERR_STREAM_NULL_VALUES(): TypeError {
  return NodeTypeError("ERR_STREAM_NULL_VALUES", "May not write null values to stream");
}
function ERR_STREAM_PREMATURE_CLOSE(): Error {
  return NodeError("ERR_STREAM_PREMATURE_CLOSE", "Premature close");
}
function ERR_STREAM_PUSH_AFTER_EOF(): Error {
  return NodeError("ERR_STREAM_PUSH_AFTER_EOF", "stream.push() after EOF");
}
function ERR_STREAM_UNSHIFT_AFTER_END_EVENT(): Error {
  return NodeError("ERR_STREAM_UNSHIFT_AFTER_END_EVENT", "stream.unshift() after end event");
}
function ERR_STREAM_WRITE_AFTER_END(): Error {
  return NodeError("ERR_STREAM_WRITE_AFTER_END", "write after end");
}
function ERR_STREAM_UNABLE_TO_PIPE(): Error {
  return NodeError("ERR_STREAM_UNABLE_TO_PIPE", "Cannot pipe to a closed or destroyed stream");
}
function ERR_UNKNOWN_ENCODING(enc: string): TypeError {
  return NodeTypeError("ERR_UNKNOWN_ENCODING", "Unknown encoding: " + enc);
}
function ERR_MISSING_ARGS(name: string): TypeError {
  return NodeTypeError("ERR_MISSING_ARGS", 'The "' + name + '" argument must be specified');
}
function ERR_INVALID_RETURN_VALUE(input: string, name: string, value: unknown): TypeError {
  let type: string;
  if (value === null) type = "null";
  else if (value === undefined) type = "undefined";
  else if (typeof value === "object") type = "an instance of Object";
  else type = "type " + typeof value;
  return NodeTypeError("ERR_INVALID_RETURN_VALUE",
    "Expected " + input + ' to be returned from the "' + name + '" function but got ' + type + ".");
}

// Node's AbortError (internal/errors.js): name "AbortError", code "ABORT_ERR".
export class StreamAbortError extends Error {
  code: string = "ABORT_ERR";
  constructor(message?: string, cause?: unknown) {
    super(message ?? "The operation was aborted");
    this.name = "AbortError";
    // tsn: the original passes `options` (with cause) to super; here cause is set only when given
    if (cause !== undefined) this.cause = cause;
  }
}

// aggregateTwoErrors (internal/errors.js): when both errors exist and differ, combine them into an AggregateError.
function aggregateTwoErrors(innerError: Error | null | undefined, outerError: Error | null | undefined): Error | null | undefined {
  if (innerError && outerError && innerError !== outerError) {
    const outer = outerError as Error & { errors?: unknown[]; code?: unknown };
    if (Array.isArray(outer.errors)) {
      // If `outerError` is already an `AggregateError`.
      outer.errors.push(innerError);
      return outerError;
    }
    const err = new AggregateError([outerError, innerError], outerError.message) as AggregateError & { code?: unknown };
    err.code = outer.code;
    return err;
  }
  return innerError || outerError;
}

function errCode(e: unknown): string | undefined {
  if (e === null || typeof e !== "object") return undefined;
  const c = (e as { code?: unknown }).code;
  return typeof c === "string" ? c : undefined;
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/utils.js
// ---------------------------------------------------------------------------------------------------------------

const kObjectMode = 1 << 0;
const kErrorEmitted = 1 << 1;
const kAutoDestroy = 1 << 2;
const kEmitClose = 1 << 3;
const kDestroyed = 1 << 4;
const kClosed = 1 << 5;
const kCloseEmitted = 1 << 6;
const kErrored = 1 << 7;
const kConstructed = 1 << 8;

const kIsDestroyed = Symbol("kIsDestroyed");
const kIsClosedPromise = Symbol.for("nodejs.webstream.isClosedPromise");
const kIsReadable = Symbol.for("nodejs.stream.readable");
const kIsErrored = Symbol.for("nodejs.stream.errored");
const kIsDisturbed = Symbol.for("nodejs.stream.disturbed");

function removeListener(emitter: any, event: string, fn: Listener): void {
  if (typeof emitter.removeListener === "function") {
    emitter.removeListener(event, fn);
  } else if (typeof emitter.off === "function") {
    emitter.off(event, fn);
  }
}

function listenerCount(emitter: any, event: string): number {
  if (typeof emitter.listenerCount === "function") {
    return emitter.listenerCount(event);
  }
  if (typeof emitter.listeners === "function") {
    return emitter.listeners(event).length;
  }
  return 0;
}

export function isReadableNodeStream(obj: any, strict: boolean = false): boolean {
  return !!(
    obj &&
    typeof obj.pipe === "function" &&
    typeof obj.on === "function" &&
    (
      !strict ||
      (typeof obj.pause === "function" && typeof obj.resume === "function")
    ) &&
    (!obj._writableState || obj._readableState?.readable !== false) && // Duplex
    (!obj._writableState || obj._readableState) // Writable has .pipe.
  );
}

export function isWritableNodeStream(obj: any): boolean {
  return !!(
    obj &&
    typeof obj.write === "function" &&
    typeof obj.on === "function" &&
    (!obj._readableState || obj._writableState?.writable !== false) // Duplex
  );
}

function isDuplexNodeStream(obj: any): boolean {
  return !!(
    obj &&
    (typeof obj.pipe === "function" && obj._readableState) &&
    typeof obj.on === "function" &&
    typeof obj.write === "function"
  );
}

export function isNodeStream(obj: any): boolean {
  return !!(
    obj && (
      obj._readableState ||
      obj._writableState ||
      (typeof obj.write === "function" && typeof obj.on === "function") ||
      (typeof obj.pipe === "function" && typeof obj.on === "function")
    )
  );
}

export function isWebStream(obj: any): boolean {
  if (!obj || typeof obj !== "object") return false;
  if (obj[kIsClosedPromise] !== undefined) return true;
  return !!(obj.readable && obj.readable[kIsClosedPromise] !== undefined &&
    obj.writable && obj.writable[kIsClosedPromise] !== undefined);
}

export function isIterable(obj: any, isAsync?: boolean): boolean {
  if (obj == null) return false;
  if (isAsync === true) return typeof obj[Symbol.asyncIterator] === "function";
  if (isAsync === false) return typeof obj[Symbol.iterator] === "function";
  return typeof obj[Symbol.asyncIterator] === "function" ||
    typeof obj[Symbol.iterator] === "function";
}

function isDestroyed(stream: any): boolean {
  if (!isNodeStream(stream)) return false;
  const wState = stream._writableState;
  const rState = stream._readableState;
  const state = wState || rState;
  return !!(stream.destroyed || stream[kIsDestroyed] || state?.destroyed);
}

function isWritableEnded(stream: any): boolean | null {
  if (!isWritableNodeStream(stream)) return null;
  if (stream.writableEnded === true) return true;
  const wState = stream._writableState;
  if (wState?.errored) return false;
  if (typeof wState?.ended !== "boolean") return null;
  return wState.ended;
}

function isWritableFinished(stream: any, strict?: boolean): boolean | null {
  if (!isWritableNodeStream(stream)) return null;
  if (stream.writableFinished === true) return true;
  const wState = stream._writableState;
  if (wState?.errored) return false;
  if (typeof wState?.finished !== "boolean") return null;
  return !!(
    wState.finished ||
    (strict === false && wState.ended === true && wState.length === 0)
  );
}

function isReadableEnded(stream: any): boolean | null {
  if (!isReadableNodeStream(stream)) return null;
  if (stream.readableEnded === true) return true;
  const rState = stream._readableState;
  if (!rState || rState.errored) return false;
  if (typeof rState?.ended !== "boolean") return null;
  return rState.ended;
}

function isReadableFinished(stream: any, strict?: boolean): boolean | null {
  if (!isReadableNodeStream(stream)) return null;
  const rState = stream._readableState;
  if (rState?.errored) return false;
  if (typeof rState?.endEmitted !== "boolean") return null;
  return !!(
    rState.endEmitted ||
    (strict === false && rState.ended === true && rState.length === 0)
  );
}

function isReadable(stream: any): boolean | null {
  if (stream && stream[kIsReadable] != null) return stream[kIsReadable];
  if (typeof stream?.readable !== "boolean") return null;
  if (isDestroyed(stream)) return false;
  return isReadableNodeStream(stream) &&
    stream.readable &&
    !isReadableFinished(stream);
}

function isWritable(stream: any): boolean | null {
  if (typeof stream?.writable !== "boolean") return null;
  if (isDestroyed(stream)) return false;
  return isWritableNodeStream(stream) &&
    stream.writable &&
    !isWritableEnded(stream);
}

function isFinished(stream: any, opts?: { readable?: boolean; writable?: boolean }): boolean | null {
  if (!isNodeStream(stream)) {
    return null;
  }

  if (isDestroyed(stream)) {
    return true;
  }

  if (opts?.readable !== false && isReadable(stream)) {
    return false;
  }

  if (opts?.writable !== false && isWritable(stream)) {
    return false;
  }

  return true;
}

function isWritableErrored(stream: any): Error | null {
  if (!isNodeStream(stream)) {
    return null;
  }
  if (stream.writableErrored) {
    return stream.writableErrored;
  }
  return stream._writableState?.errored ?? null;
}

function isReadableErrored(stream: any): Error | null {
  if (!isNodeStream(stream)) {
    return null;
  }
  if (stream.readableErrored) {
    return stream.readableErrored;
  }
  return stream._readableState?.errored ?? null;
}

function isClosed(stream: any): boolean | null {
  if (!isNodeStream(stream)) {
    return null;
  }

  if (typeof stream.closed === "boolean") {
    return stream.closed;
  }

  const wState = stream._writableState;
  const rState = stream._readableState;

  if (
    typeof wState?.closed === "boolean" ||
    typeof rState?.closed === "boolean"
  ) {
    return !!(wState?.closed || rState?.closed);
  }

  if (typeof stream._closed === "boolean" && typeof stream.__closedProp === "function" && stream.__closedProp() !== null) {
    return stream._closed;
  }

  return null;
}

function willEmitClose(stream: any): boolean | null {
  if (!isNodeStream(stream)) return null;

  const wState = stream._writableState;
  const rState = stream._readableState;
  const state = wState || rState;

  return (!state && typeof stream.__isServerResponse === "function" && stream.__isServerResponse()) || !!(
    state?.autoDestroy &&
    state.emitClose &&
    state.closed === false
  );
}

function isErrored(stream: any): boolean {
  if (!stream) return false;
  if (stream[kIsErrored] != null) return !!stream[kIsErrored];
  const r = stream._readableState;
  const w = stream._writableState;
  return !!(
    stream.readableErrored ??
    stream.writableErrored ??
    r?.errorEmitted ??
    w?.errorEmitted ??
    r?.errored ??
    w?.errored
  );
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/state.js
// ---------------------------------------------------------------------------------------------------------------

// TODO (fix): For some reason Windows CI fails with bigger hwm.
let defaultHighWaterMarkBytes = 64 * 1024;
let defaultHighWaterMarkObjectMode = 16;

function highWaterMarkFrom(options: DuplexOptions, isDuplex: boolean, duplexKey: string): number | null {
  // tsn: original `options[duplexKey]` (string-keyed read); there are only these two keys
  return options.highWaterMark != null ? options.highWaterMark :
    isDuplex ? (duplexKey === "readableHighWaterMark" ? options.readableHighWaterMark ?? null : options.writableHighWaterMark ?? null) : null;
}

export function __getDefaultHighWaterMark(objectMode: boolean): number {
  return objectMode ? defaultHighWaterMarkObjectMode : defaultHighWaterMarkBytes;
}

export function __setDefaultHighWaterMark(objectMode: boolean, value: number): void {
  if (!Number.isInteger(value) || value < 0) {
    throw ERR_OUT_OF_RANGE("value", ">= 0 && <= 9007199254740991", value);
  }
  if (objectMode) {
    defaultHighWaterMarkObjectMode = value;
  } else {
    defaultHighWaterMarkBytes = value;
  }
}

function getHighWaterMark(objectMode: boolean, options: DuplexOptions, duplexKey: string, isDuplex: boolean): number {
  // tsn: the original's first parameter is the state; only its objectMode is used
  const hwm = highWaterMarkFrom(options, isDuplex, duplexKey);
  if (hwm != null) {
    if (!Number.isInteger(hwm) || hwm < 0) {
      const name = isDuplex ? `options.${duplexKey}` : "options.highWaterMark";
      throw ERR_INVALID_ARG_VALUE(name, hwm);
    }
    return Math.floor(hwm);
  }

  // Default value
  return __getDefaultHighWaterMark(objectMode);
}

// ---------------------------------------------------------------------------------------------------------------
// Options (the same-named @types/node interfaces map here)
// ---------------------------------------------------------------------------------------------------------------

export type StreamCallback = (error?: Error | null) => void;
export type TransformCallback = (error?: Error | null, data?: unknown) => void;

// tsn: these @types/node interfaces are generic (`this` is T); here `this` is a plain stream type and the Readable / Writable
// options are all in this one interface (the compiler matches fields by name; missing fields are undefined).
export interface DuplexOptions {
  emitClose?: boolean;
  highWaterMark?: number;
  objectMode?: boolean;
  autoDestroy?: boolean;
  signal?: AbortSignal;
  encoding?: string;
  decodeStrings?: boolean;
  defaultEncoding?: string;
  allowHalfOpen?: boolean;
  readableObjectMode?: boolean;
  writableObjectMode?: boolean;
  readableHighWaterMark?: number;
  writableHighWaterMark?: number;
  readable?: boolean;
  writable?: boolean;
  construct?: (this: Stream, callback: StreamCallback) => void;
  destroy?: (this: Stream, error: Error | null, callback: StreamCallback) => void;
  read?: (this: Readable, size: number) => void;
  write?: (this: Stream, chunk: unknown, encoding: string, callback: StreamCallback) => void;
  writev?: (this: Stream, chunks: WritevChunk[], callback: StreamCallback) => void;
  final?: (this: Stream, callback: StreamCallback) => void;
  transform?: (this: Transform, chunk: unknown, encoding: string, callback: TransformCallback) => void;
  flush?: (this: Transform, callback: TransformCallback) => void;
}
export type ReadableOptions = DuplexOptions;
export type WritableOptions = DuplexOptions;
export type TransformOptions = DuplexOptions;

// One item handed to _writev (@types/node: { chunk: any; encoding: BufferEncoding }).
// tsn: the original hands _writev the buffered request objects themselves (with callback); here new two-field objects are made
export type WritevChunk = { chunk: unknown; encoding: string };

// One buffered write (the original's object literal { chunk, encoding, callback }; callback null is the original's nop)
export class WriteReq {
  chunk: unknown;
  encoding: string;
  callback: StreamCallback | null;
  constructor(chunk: unknown, encoding: string, callback: StreamCallback | null) {
    this.chunk = chunk;
    this.encoding = encoding;
    this.callback = callback;
  }
}

// tsn: the original's `chunk.length` (Buffer or string)
function chunkLength(chunk: unknown): number {
  if (typeof chunk === "string") return chunk.length;
  if (chunk instanceof Uint8Array) return chunk.length;
  return 0;
}

// tsn: Buffer.isEncoding (the compiler has no such builtin static yet): accepts what Node's normalizeEncoding accepts, case-insensitively
function bufferIsEncoding(enc: string): boolean {
  switch (enc.toLowerCase()) {
    case "utf8": case "utf-8": case "ucs2": case "ucs-2": case "utf16le": case "utf-16le": case "latin1": case "binary":
    case "base64": case "base64url": case "hex": case "ascii":
      return true;
  }
  return false;
}

function isArrayBufferView(chunk: unknown): boolean {
  return ArrayBuffer.isView(chunk);
}

// Stream._uint8ArrayToBuffer
function uint8ArrayToBuffer(chunk: unknown): Buffer {
  const v = chunk as ArrayBufferView;
  return Buffer.from(v.buffer, v.byteOffset, v.byteLength);
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/legacy.js
// ---------------------------------------------------------------------------------------------------------------

// tsn: destroy.js uses two internal symbol-named events, kDestroy and kConstruct (once / emit / listenerCount on the stream).
//      Here they are two listener lists on Stream (__kDestroy / __kConstruct): same once-semantics, and no dependency on
//      events.ts's symbol table being initialized (process.stdin is created while the process module initializes).

// tsn: the original Stream is just EventEmitter plus pipe. The duck-typing in Readable / Writable and destroy.js's accesses
// to `self._readableState` / `self._writableState` / `self._destroy` need static types in tsn, so they live on Stream:
// the two state fields (null for the absent side), placeholders for the user-overridable methods (Writable's _write /
// _writev / _final, _construct, _destroy), and __has* / __*Prop for the duck-typing checks.
export class Stream extends EventEmitter {
  declare _readableState: ReadableState | null;
  declare _writableState: WritableState | null;
  // original stream[kIsDestroyed] (the mark destroyer() puts on streams without `destroyed`)
  declare __isDestroyedMark: boolean;
  // original dest._isStdio (process.stdout / stderr)
  declare _isStdio: boolean;
  // destroy.js's kDestroy / kConstruct events (see above)
  declare __kDestroy: ((err?: Error | null) => void)[] | null;
  declare __kConstruct: (() => void)[] | null;

  constructor(opts?: DuplexOptions) {
    super();
    initStream(this);
  }

  // Methods users may override. These on Stream are placeholders: callers ask __tsn_has_method first.
  _construct(callback: StreamCallback): void {}
  _write(chunk: unknown, encoding: string, cb: StreamCallback): void {
    Writable_prototype__write(this, chunk, encoding, cb);
  }
  _writev(chunks: WritevChunk[], cb: StreamCallback): void {}
  _final(callback: StreamCallback): void {}
  // Readable.prototype._destroy / Writable.prototype._destroy (identical)
  _destroy(err: Error | null, cb: StreamCallback): void {
    cb(err);
  }

  // Duck-typing checks (see the utils.js section)
  __hasPipe(): boolean { return true; }
  __hasPauseResume(): boolean { return false; }
  __hasWrite(): boolean { return false; }
  __readableProp(): boolean | null { return null; }
  __writableProp(): boolean | null { return null; }
  __closedProp(): boolean | null { return null; }
  __isServerResponse(): boolean { return false; }
  // original isServerRequest / isRequest (used by destroyer): overridden once the http classes are ported
  __isServerRequest(): boolean { return false; }
  // original eos's `stream.req && stream.aborted` and `typeof stream.aborted === 'boolean'` (http's IncomingMessage)
  __eosReqAborted(): boolean { return false; }
  // original Readable.pipe's dest.write(chunk) / dest.writableNeedDrain, endReadableNT's stream.allowHalfOpen (undefined → null)
  __write(chunk: unknown): boolean {
    throw new TypeError("dest.write is not a function");
  }
  __writableNeedDrain(): boolean { return false; }
  __allowHalfOpen(): boolean | null { return null; }
  __hasAborted(): boolean { return false; }

  get destroyed(): boolean { return false; }
  set destroyed(v: boolean) {}
  get writableEnded(): boolean { return false; }
  get writableFinished(): boolean { return false; }
  get readableEnded(): boolean { return false; }
  get readableDidRead(): boolean { return false; }
  get readableAborted(): boolean { return false; }

  destroy(err?: Error | null, cb?: StreamCallback): Stream {
    return destroy(this, err, cb);
  }
  // original Writable's end; Duplex's endWritableNT calls it from the Readable side
  end(): Stream { return this; }

  // tsn: generic so that `a.pipe(b).pipe(c)` keeps b's class (the original returns dest itself)
  pipe<T>(dest: T, options?: { end?: boolean }): T {
    Stream_prototype_pipe(this, dest, options);
    return dest;
  }
}

function Stream_prototype_pipe(source: any, dest: any, options?: { end?: boolean }): any {
  // tsn: this pipe is only used by "legacy" streams (Streams that are not Readable); Readable has its own pipe
  function ondata(...a: unknown[]): void {
    if (dest.writable && dest.write(a[0]) === false && typeof source.pause === "function") {
      source.pause();
    }
  }

  source.on("data", ondata);

  function ondrain(...a: unknown[]): void {
    if (source.readable && typeof source.resume === "function") {
      source.resume();
    }
  }

  dest.on("drain", ondrain);

  // If the 'end' option is not supplied, dest.end() will be called when
  // source gets the 'end' or 'close' events.  Only dest.end() once.
  if (!dest._isStdio && (!options || options.end !== false)) {
    source.on("end", onend);
    source.on("close", onclose);
  }

  let didOnEnd = false;
  function onend(...a: unknown[]): void {
    if (didOnEnd) return;
    didOnEnd = true;

    dest.end();
  }


  function onclose(...a: unknown[]): void {
    if (didOnEnd) return;
    didOnEnd = true;

    if (typeof dest.destroy === "function") dest.destroy();
  }

  // Don't leave dangling pipes when there are errors.
  // tsn: the original onerror uses `this` (the stream emitting the error); here source and dest get one each
  function onerrorFor(self: any): Listener {
    return (...a: unknown[]) => {
      cleanup();
      // If we removed the last error handler, trigger an unhandled error event.
      if (listenerCount(self, "error") === 0) {
        self.emit("error", a[0]);
      }
    };
  }
  const onerrorSrc = onerrorFor(source);
  const onerrorDest = onerrorFor(dest);

  prependListener(source, "error", onerrorSrc);
  prependListener(dest, "error", onerrorDest);

  // Remove all the event listeners that were added.
  function cleanup(...a: unknown[]): void {
    removeListener(source, "data", ondata);
    removeListener(dest, "drain", ondrain);

    removeListener(source, "end", onend);
    removeListener(source, "close", onclose);

    removeListener(source, "error", onerrorSrc);
    removeListener(dest, "error", onerrorDest);

    removeListener(source, "end", cleanup);
    removeListener(source, "close", cleanup);

    removeListener(dest, "close", cleanup);
  }

  source.on("end", cleanup);
  source.on("close", cleanup);

  dest.on("close", cleanup);
  dest.emit("pipe", source);

  // Allow for unix-like usage: A.pipe(B).pipe(C)
  return dest;
}

function prependListener(emitter: any, event: string, fn: Listener): void {
  if (typeof emitter.prependListener === "function") {
    emitter.prependListener(event, fn);
    return;
  }
  if (!emitter._events || !emitter._events[event]) {
    emitter.on(event, fn);
  } else if (Array.isArray(emitter._events[event])) {
    emitter._events[event].unshift(fn);
  } else {
    emitter._events[event] = [fn, emitter._events[event]];
  }
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/destroy.js
// ---------------------------------------------------------------------------------------------------------------

function checkError(err: Error | null | undefined, w: WritableState | null, r: ReadableState | null): void {
  if (err) {
    // tsn: the original's `err.stack;` (avoids a V8 leak) is dropped

    if (w && !w.errored) {
      w.errored = err;
    }
    if (r && !r.errored) {
      r.errored = err;
    }
  }
}

// Backwards compat. cb() is undocumented and unused in core but
// unfortunately might be used by modules.
// tsn: the original is `function destroy(err, cb)` installed on the prototypes (`this` is the stream); here `this` is the first parameter
function destroy(self: Stream, err?: Error | null, cb?: StreamCallback): Stream {
  const r = self._readableState;
  const w = self._writableState;
  // With duplex streams we use the writable side for state.
  const s = (w || r) as ReadableState | WritableState;

  if (
    (w && (w.state & kDestroyed) !== 0) ||
    (r && (r.state & kDestroyed) !== 0)
  ) {
    if (typeof cb === "function") {
      cb();
    }

    return self;
  }


  // We set destroyed to true before firing error callbacks in order
  // to make it re-entrance safe in case destroy() is called within callbacks
  checkError(err, w, r);

  if (w) {
    w.state |= kDestroyed;
  }
  if (r) {
    r.state |= kDestroyed;
  }

  // If still constructing then defer calling _destroy.
  if ((s.state & kConstructed) === 0) {
    // this.once(kDestroy, function(er) { ... })
    (self.__kDestroy ??= []).push((er?: Error | null) => {
      _destroy(self, aggregateTwoErrors(er, err), cb);
    });
  } else {
    _destroy(self, err, cb);
  }

  return self;
}

function _destroy(self: Stream, err: Error | null | undefined, cb: StreamCallback | undefined): void {
  let called = false;

  function onDestroy(err?: Error | null): void {
    if (called) {
      return;
    }
    called = true;

    const r = self._readableState;
    const w = self._writableState;

    checkError(err, w, r);

    if (w) {
      w.state |= kClosed;
    }
    if (r) {
      r.state |= kClosed;
    }

    if (typeof cb === "function") {
      cb(err);
    }

    if (err) {
      process.nextTick(emitErrorCloseNT, self, err);
    } else {
      process.nextTick(emitCloseNT, self);
    }
  }
  try {
    self._destroy(err || null, onDestroy);
  } catch (err) {
    onDestroy(err as Error);
  }
}

function emitErrorCloseNT(self: Stream, err: Error): void {
  emitErrorNT(self, err);
  emitCloseNT(self);
}

function emitCloseNT(self: Stream): void {
  const r = self._readableState;
  const w = self._writableState;

  if (w) {
    w.state |= kCloseEmitted;
  }
  if (r) {
    r.state |= kCloseEmitted;
  }

  if (
    (w && (w.state & kEmitClose) !== 0) ||
    (r && (r.state & kEmitClose) !== 0)
  ) {
    self.emit("close");
  }
}

function emitErrorNT(self: Stream, err: Error): void {
  const r = self._readableState;
  const w = self._writableState;

  if (
    (w && (w.state & kErrorEmitted) !== 0) ||
    (r && (r.state & kErrorEmitted) !== 0)
  ) {
    return;
  }

  if (w) {
    w.state |= kErrorEmitted;
  }
  if (r) {
    r.state |= kErrorEmitted;
  }

  self.emit("error", err);
}

function undestroy(self: Stream): void {
  const r = self._readableState;
  const w = self._writableState;

  if (r) {
    r.constructed = true;
    r.closed = false;
    r.closeEmitted = false;
    r.destroyed = false;
    r.errored = null;
    r.errorEmitted = false;
    r.reading = false;
    r.ended = r.readable === false;
    r.endEmitted = r.readable === false;
  }

  if (w) {
    w.constructed = true;
    w.destroyed = false;
    w.closed = false;
    w.closeEmitted = false;
    w.errored = null;
    w.errorEmitted = false;
    w.finalCalled = false;
    w.prefinished = false;
    w.ended = w.writable === false;
    w.ending = w.writable === false;
    w.finished = w.writable === false;
  }
}

function errorOrDestroy(stream: Stream, err: Error, sync?: boolean): void {
  // We have tests that rely on errors being emitted
  // in the same tick, so changing this is semver major.
  // For now when you opt-in to autoDestroy we allow
  // the error to be emitted nextTick. In a future
  // semver major update we should change the default to this.

  const r = stream._readableState;
  const w = stream._writableState;

  if (
    (w && (w.state & kDestroyed) !== 0) ||
    (r && (r.state & kDestroyed) !== 0)
  ) {
    return;
  }

  if (
    (r && (r.state & kAutoDestroy) !== 0) ||
    (w && (w.state & kAutoDestroy) !== 0)
  ) {
    stream.destroy(err);
  } else if (err) {
    if (w && (w.state & kErrored) === 0) {
      w.errored = err;
    }
    if (r && (r.state & kErrored) === 0) {
      r.errored = err;
    }
    if (sync) {
      process.nextTick(emitErrorNT, stream, err);
    } else {
      emitErrorNT(stream, err);
    }
  }
}

function construct(stream: Stream, cb: () => void): void {
  if (!userMethod(stream, "Stream", "_construct")) {
    return;
  }

  const r = stream._readableState;
  const w = stream._writableState;

  if (r) {
    r.state &= ~kConstructed;
  }
  if (w) {
    w.state &= ~kConstructed;
  }

  // stream.once(kConstruct, cb);
  (stream.__kConstruct ??= []).push(cb);

  if (stream.__kConstruct.length > 1) {
    // Duplex
    return;
  }

  process.nextTick(constructNT, stream);
}

function constructNT(stream: Stream): void {
  let called = false;

  function onConstruct(err?: Error | null): void {
    if (called) {
      errorOrDestroy(stream, err ?? ERR_MULTIPLE_CALLBACK());
      return;
    }
    called = true;

    const r = stream._readableState;
    const w = stream._writableState;
    const s = (w || r) as ReadableState | WritableState;

    if (r) {
      r.state |= kConstructed;
    }
    if (w) {
      w.state |= kConstructed;
    }

    if (s.destroyed) {
      // stream.emit(kDestroy, err); (once: removed before being called)
      const l = stream.__kDestroy;
      stream.__kDestroy = null;
      if (l !== null) for (const f of l) f(err);
    } else if (err) {
      errorOrDestroy(stream, err, true);
    } else {
      // stream.emit(kConstruct);
      const l = stream.__kConstruct;
      stream.__kConstruct = null;
      if (l !== null) for (const f of l) f();
    }
  }

  try {
    stream._construct((err?: Error | null) => {
      process.nextTick(onConstruct, err);
    });
  } catch (err) {
    process.nextTick(onConstruct, err as Error);
  }
}

function isRequest(stream: any): boolean {
  return !!(stream && typeof stream.setHeader === "function" && typeof stream.abort === "function");
}

// Normalize destroy for legacy and third-party / duck-typed streams.
function destroyer(stream: any, err: Error | null | undefined): void {
  if (!stream || isDestroyed(stream)) {
    return;
  }

  if (!err && !isFinished(stream)) {
    err = new StreamAbortError();
  }

  if (typeof stream.__isServerRequest === "function" && stream.__isServerRequest()) {
    stream.destroy(err);
  } else if (isRequest(stream)) {
    stream.abort();
  } else if (typeof stream.destroy === "function") {
    stream.destroy(err);
  } else if (typeof stream.close === "function") {
    stream.close();
  } else {
    if (!err) {
      err = ERR_STREAM_DESTROYED("pipe");
    }
    if (typeof stream.emit === "function") {
      stream.emit("error", err);
    }
  }

  if (!stream.destroyed) {
    stream[kIsDestroyed] = true;
  }
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/end-of-stream.js
// ---------------------------------------------------------------------------------------------------------------

const nop = (...a: unknown[]): void => {};
// tsn: the original's single nop serves both as a listener and as a callback; tsn represents the two differently, callbacks use this one
const nopCb = (err?: Error | null): void => {};

/**
 * Returns the current stream error tracked by __eos(), if any.
 */
function getEosErrored(stream: any): Error | null {
  const errored = isWritableErrored(stream) || isReadableErrored(stream);
  return errored || null;
}

/**
 * Returns the error __eos() would report from an immediate close, including
 * premature close detection for unfinished readable or writable sides.
 */
function getEosOnCloseError(stream: any, readable: boolean, readableFinished: boolean | null, writable: boolean, writableFinished: boolean | null): Error | null {
  const errored = getEosErrored(stream);
  if (errored) {
    return errored;
  }

  if (readable && !readableFinished && isReadableNodeStream(stream, true)) {
    if (!isReadableFinished(stream, false)) {
      return ERR_STREAM_PREMATURE_CLOSE();
    }
  }
  if (writable && !writableFinished) {
    if (!isWritableFinished(stream, false)) {
      return ERR_STREAM_PREMATURE_CLOSE();
    }
  }

  return null;
}

export interface FinishedOptions {
  error?: boolean;
  readable?: boolean;
  writable?: boolean;
  signal?: AbortSignal;
  cleanup?: boolean;
}

// a web stream (webstreams.ts gives it this property)
function eosWeb(stream: unknown, closed: Promise<unknown>, opts: FinishedOptions, callback: StreamCallback): () => void {
  let done = false;
  let stop = (): void => {};
  const finish = (args: any[]): void => {
    if (done) return;
    done = true;
    stop();
    (callback as any).apply(stream, args);
  };
  const signal: any = opts.signal;
  if (signal !== undefined) {
    const abort = (): void => finish([new StreamAbortError(undefined, signal.reason)]);
    if (signal.aborted) process.nextTick(abort);
    else {
      signal.addEventListener("abort", abort, { once: true });
      stop = () => signal.removeEventListener("abort", abort);
    }
  }
  const end = (...args: any[]): void => process.nextTick(() => finish(args));
  closed.then(end, end);
  return () => {};
}
// tsn: the original __eos(stream, options, callback) may omit options (decided by arguments.length); here options is always
//      passed (possibly undefined); the omitted form is lib/node/stream.ts's finished.
// syncCallback: Node's internal kEosNodeSynchronousCallback (the web adapters): when the stream has already finished, the
// callback runs before eos returns (the caller tolerates a cleanup not yet assigned)
export function __eos(stream: any, options: FinishedOptions | undefined | null, callback: StreamCallback, syncCallback: boolean = false): () => void {
  if (options == null) {
    options = {};
  }
  const opts: FinishedOptions = options;
  const ended = isNodeStream(stream) ? undefined : (stream as any)?.[kIsClosedPromise];
  if (ended !== undefined) return eosWeb(stream, ended.promise, opts, callback);
  validateAbortSignal(opts.signal, "options.signal");

  if (!isNodeStream(stream)) {
    throw ERR_INVALID_ARG_TYPE("stream", ["ReadableStream", "WritableStream", "Stream"], stream);
  }

  const readable = opts.readable ?? isReadableNodeStream(stream);
  const writable = opts.writable ?? isWritableNodeStream(stream);

  let willEmitClose_ = (
    !!willEmitClose(stream) &&
    isReadableNodeStream(stream) === readable &&
    isWritableNodeStream(stream) === writable
  );
  let writableFinished = isWritableFinished(stream, false);
  let readableFinished = isReadableFinished(stream, false);

  const wState = stream._writableState;
  const rState = stream._readableState;

  /**
   * undefined: to be determined
   * null: no error
   * Error: an error occurred
   */
  let immediateResult: Error | null | undefined = undefined;
  if (isClosed(stream)) {
    immediateResult = getEosOnCloseError(
      stream,
      readable,
      readableFinished,
      writable,
      writableFinished,
    );
  } else if (wState?.errorEmitted || rState?.errorEmitted) {
    if (!willEmitClose_) {
      immediateResult = getEosErrored(stream);
    }
  } else if (
    !readable &&
    (!willEmitClose_ || isReadable(stream)) &&
    (writableFinished || isWritable(stream) === false) &&
    (wState == null || wState.pendingcb === 0)
  ) {
    immediateResult = getEosErrored(stream);
  } else if (
    !writable &&
    (!willEmitClose_ || isWritable(stream)) &&
    (readableFinished || isReadable(stream) === false)
  ) {
    immediateResult = getEosErrored(stream);
  } else if (rState && ((stream.req && stream.aborted) || (typeof stream.__eosReqAborted === "function" && stream.__eosReqAborted()))) {
    immediateResult = getEosErrored(stream);
  }
  let cb: StreamCallback = callback;
  let cleanup = (): void => {
    cb = nopCb;
  };
  if (immediateResult !== undefined) {
    if (opts.error !== false) {
      stream.on("error", nop);
      cleanup = () => {
        cb = nopCb;
        removeListener(stream, "error", nop);
      };
    }
  }
  if (immediateResult !== undefined && syncCallback) {
    if (immediateResult === null) callback();
    else callback(immediateResult);
    return cleanup;
  }
  // tsn: the original's bindAsyncResource (async_hooks) is dropped

  if (immediateResult !== undefined) {
    const res = immediateResult;
    process.nextTick(() => {
      if (res === null) cb();
      else cb(res);
    });
    return cleanup;
  }

  // callback = once(callback);
  let called = false;
  const call = (err?: Error | null): void => {
    if (called) return;
    called = true;
    cb(err);
  };

  const onlegacyfinish = (...a: unknown[]): void => {
    if (!stream.writable) {
      onfinish();
    }
  };

  const onfinish = (...a: unknown[]): void => {
    writableFinished = true;
    if (stream.destroyed) {
      willEmitClose_ = false;
    }

    if (willEmitClose_ && (!stream.readable || readable)) {
      return;
    }

    if (!readable || readableFinished) {
      call();
    }
  };

  const onend = (...a: unknown[]): void => {
    readableFinished = true;
    if (stream.destroyed) {
      willEmitClose_ = false;
    }

    if (willEmitClose_ && (!stream.writable || writable)) {
      return;
    }

    if (!writable || writableFinished) {
      call();
    }
  };

  const onerror = (...a: unknown[]): void => {
    call(a[0] as Error);
  };

  const onclose = (...a: unknown[]): void => {
    const error = getEosOnCloseError(stream, readable, readableFinished, writable, writableFinished);
    if (error === null) {
      call();
    } else {
      call(error);
    }
  };

  // tsn: the original also listens for complete / abort / request on http ClientRequests (isRequest); to be added with http
  if (writable && !wState) { // legacy streams
    stream.on("end", onlegacyfinish);
    stream.on("close", onlegacyfinish);
  }

  if (!willEmitClose_ && (typeof stream.aborted === "boolean" || (typeof stream.__hasAborted === "function" && stream.__hasAborted()))) {
    stream.on("aborted", onclose);
  }

  stream.on("end", onend);
  stream.on("finish", onfinish);
  if (opts.error !== false) {
    stream.on("error", onerror);
  }
  stream.on("close", onclose);

  cleanup = () => {
    cb = nopCb;
    removeListener(stream, "aborted", onclose);
    removeListener(stream, "end", onlegacyfinish);
    removeListener(stream, "close", onlegacyfinish);
    removeListener(stream, "finish", onfinish);
    removeListener(stream, "end", onend);
    removeListener(stream, "error", onerror);
    removeListener(stream, "close", onclose);
  };

  const signal = opts.signal as any;
  if (signal) {
    const abort = (): void => {
      const end = cb;   // (cleanup takes it away)
      cleanup();
      end.call(stream, new StreamAbortError(undefined, signal.reason));
    };
    if (signal.aborted) process.nextTick(abort);
    else {
      signal.addEventListener("abort", abort, { once: true });
      const end = cb, undo = cleanup;
      cleanup = () => {
        signal.removeEventListener("abort", abort);
        undo();
      };
      cb = (...args: any[]) => {
        signal.removeEventListener("abort", abort);
        (end as any).apply(stream, args);
      };
    }
  }

  return () => cleanup();
}

// node:stream's web-stream adapters (Node's internal/webstreams/adapters.js): internal/webstreams_adapters.ts, loaded only
// by programs naming fromWeb / toWeb (src/nodelib.rs ON_DEMAND), registers them here; it uses these internals
export interface WebAdapters {
  readableFromWeb(readableStream: unknown, options: unknown): Readable;
  readableToWeb(streamReadable: unknown, options: unknown): unknown;
  writableFromWeb(writableStream: unknown, options: unknown): Writable;
  writableToWeb(streamWritable: unknown): unknown;
  duplexFromWeb(pair: unknown, options: unknown): Duplex;
  duplexToWeb(duplex: unknown, options: unknown): unknown;
}
let registeredWebAdapters: WebAdapters | undefined;
export function __setWebAdapters(a: WebAdapters): void {
  registeredWebAdapters = a;
}
function webAdapters(what: string): WebAdapters {
  if (registeredWebAdapters === undefined) return __tsn2_unsupported(what + " reached without the program naming it");
  return registeredWebAdapters;
}
export function __isDestroyed(stream: any): boolean { return isDestroyed(stream); }
export function __isReadable(stream: any): boolean | null { return isReadable(stream); }
export function __isWritable(stream: any): boolean | null { return isWritable(stream); }
export function __isWritableEnded(stream: any): boolean | null { return isWritableEnded(stream); }
export function __destroyer(stream: any, err: Error | null | undefined): void { destroyer(stream, err); }
export function __prematureClose(): Error { return ERR_STREAM_PREMATURE_CLOSE(); }

export function __finishedPromise(stream: any, opts?: FinishedOptions | null): Promise<void> {
  let autoCleanup = false;
  if (opts === null) {
    opts = {};
  }
  if (opts?.cleanup) {
    autoCleanup = opts.cleanup;
  }
  return new Promise<void>((resolve, reject) => {
    let cleanup: () => void = () => {};
    cleanup = __eos(stream, opts, (err?: Error | null) => {
      if (autoCleanup) {
        cleanup();
      }
      if (err) {
        reject(err);
      } else {
        resolve();
      }
    });
  });
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/readable.js
// ---------------------------------------------------------------------------------------------------------------
// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.

const kEnded = 1 << 9;
const kEndEmitted = 1 << 10;
const kReading = 1 << 11;
const kSync = 1 << 12;
const kNeedReadable = 1 << 13;
const kEmittedReadable = 1 << 14;
const kReadableListening = 1 << 15;
const kResumeScheduled = 1 << 16;
const kMultiAwaitDrain = 1 << 17;
const kReadingMore = 1 << 18;
const kDataEmitted = 1 << 19;
const kDefaultUTF8Encoding = 1 << 20;
const kDecoder = 1 << 21;
const kEncoding = 1 << 22;
const kHasFlowing = 1 << 23;
const kFlowing = 1 << 24;
const kHasPaused = 1 << 25;
const kPaused = 1 << 26;
const kDataListening = 1 << 27;
const kEndScheduled = 1 << 28;

// tsn: the original defines a getter / setter per flag on ReadableState.prototype with makeBitMapDescriptor and
//      ObjectDefineProperties; here they are class get / set pairs, one per flag.
export class ReadableState {
  // Bit map field to store ReadableState more efficiently with 1 bit per field
  // instead of a V8 slot per field.
  declare state: number;
  declare highWaterMark: number;
  declare buffer: unknown[];
  declare bufferIndex: number;
  declare length: number;
  declare pipes: any[];
  // Ref the piped dest which we need a drain event on it
  // type: null | Writable | Set<Writable>.
  // tsn: the original keeps three kinds of value in one field (null / a stream / a Set), told apart by kMultiAwaitDrain; here two fields, also chosen by kMultiAwaitDrain
  declare awaitDrainWriters: any;
  awaitDrainWritersSet: Set<any> | null = null;
  erroredValue: Error | null = null;
  defaultEncodingValue: string = "utf8";
  decoderValue: StringDecoder | null = null;
  encodingValue: string | null = null;
  // tsn: absent (undefined) in the original unless Duplex's readable: false or the readable setter sets it; same result in the `!== false` checks
  readable: boolean = true;

  get objectMode(): boolean { return (this.state & kObjectMode) !== 0; }
  set objectMode(value: boolean) { if (value) this.state |= kObjectMode; else this.state &= ~kObjectMode; }
  get ended(): boolean { return (this.state & kEnded) !== 0; }
  set ended(value: boolean) { if (value) this.state |= kEnded; else this.state &= ~kEnded; }
  get endEmitted(): boolean { return (this.state & kEndEmitted) !== 0; }
  set endEmitted(value: boolean) { if (value) this.state |= kEndEmitted; else this.state &= ~kEndEmitted; }
  get reading(): boolean { return (this.state & kReading) !== 0; }
  set reading(value: boolean) { if (value) this.state |= kReading; else this.state &= ~kReading; }
  // Stream is still being constructed and cannot be
  // destroyed until construction finished or failed.
  // Async construction is opt in, therefore we start as
  // constructed.
  get constructed(): boolean { return (this.state & kConstructed) !== 0; }
  set constructed(value: boolean) { if (value) this.state |= kConstructed; else this.state &= ~kConstructed; }
  // A flag to be able to tell if the event 'readable'/'data' is emitted
  // immediately, or on a later tick.  We set this to true at first, because
  // any actions that shouldn't happen until "later" should generally also
  // not happen before the first read call.
  get sync(): boolean { return (this.state & kSync) !== 0; }
  set sync(value: boolean) { if (value) this.state |= kSync; else this.state &= ~kSync; }
  // Whenever we return null, then we set a flag to say
  // that we're awaiting a 'readable' event emission.
  get needReadable(): boolean { return (this.state & kNeedReadable) !== 0; }
  set needReadable(value: boolean) { if (value) this.state |= kNeedReadable; else this.state &= ~kNeedReadable; }
  get emittedReadable(): boolean { return (this.state & kEmittedReadable) !== 0; }
  set emittedReadable(value: boolean) { if (value) this.state |= kEmittedReadable; else this.state &= ~kEmittedReadable; }
  get readableListening(): boolean { return (this.state & kReadableListening) !== 0; }
  set readableListening(value: boolean) { if (value) this.state |= kReadableListening; else this.state &= ~kReadableListening; }
  get resumeScheduled(): boolean { return (this.state & kResumeScheduled) !== 0; }
  set resumeScheduled(value: boolean) { if (value) this.state |= kResumeScheduled; else this.state &= ~kResumeScheduled; }
  // True if the error was already emitted and should not be thrown again.
  get errorEmitted(): boolean { return (this.state & kErrorEmitted) !== 0; }
  set errorEmitted(value: boolean) { if (value) this.state |= kErrorEmitted; else this.state &= ~kErrorEmitted; }
  get emitClose(): boolean { return (this.state & kEmitClose) !== 0; }
  set emitClose(value: boolean) { if (value) this.state |= kEmitClose; else this.state &= ~kEmitClose; }
  get autoDestroy(): boolean { return (this.state & kAutoDestroy) !== 0; }
  set autoDestroy(value: boolean) { if (value) this.state |= kAutoDestroy; else this.state &= ~kAutoDestroy; }
  // Has it been destroyed.
  get destroyed(): boolean { return (this.state & kDestroyed) !== 0; }
  set destroyed(value: boolean) { if (value) this.state |= kDestroyed; else this.state &= ~kDestroyed; }
  // Indicates whether the stream has finished destroying.
  get closed(): boolean { return (this.state & kClosed) !== 0; }
  set closed(value: boolean) { if (value) this.state |= kClosed; else this.state &= ~kClosed; }
  // True if close has been emitted or would have been emitted
  // depending on emitClose.
  get closeEmitted(): boolean { return (this.state & kCloseEmitted) !== 0; }
  set closeEmitted(value: boolean) { if (value) this.state |= kCloseEmitted; else this.state &= ~kCloseEmitted; }
  get multiAwaitDrain(): boolean { return (this.state & kMultiAwaitDrain) !== 0; }
  set multiAwaitDrain(value: boolean) { if (value) this.state |= kMultiAwaitDrain; else this.state &= ~kMultiAwaitDrain; }
  // If true, a maybeReadMore has been scheduled.
  get readingMore(): boolean { return (this.state & kReadingMore) !== 0; }
  set readingMore(value: boolean) { if (value) this.state |= kReadingMore; else this.state &= ~kReadingMore; }
  get dataEmitted(): boolean { return (this.state & kDataEmitted) !== 0; }
  set dataEmitted(value: boolean) { if (value) this.state |= kDataEmitted; else this.state &= ~kDataEmitted; }

  // Indicates whether the stream has errored. When true no further
  // _read calls, 'data' or 'readable' events should occur. This is needed
  // since when autoDestroy is disabled we need a way to tell whether the
  // stream has failed.
  get errored(): Error | null {
    return (this.state & kErrored) !== 0 ? this.erroredValue : null;
  }
  set errored(value: Error | null) {
    if (value) {
      this.erroredValue = value;
      this.state |= kErrored;
    } else {
      this.state &= ~kErrored;
    }
  }

  get defaultEncoding(): string { return (this.state & kDefaultUTF8Encoding) !== 0 ? "utf8" : this.defaultEncodingValue; }
  set defaultEncoding(value: string) {
    if (value === "utf8" || value === "utf-8") {
      this.state |= kDefaultUTF8Encoding;
    } else {
      this.state &= ~kDefaultUTF8Encoding;
      this.defaultEncodingValue = value;
    }
  }

  get decoder(): StringDecoder | null {
    return (this.state & kDecoder) !== 0 ? this.decoderValue : null;
  }
  set decoder(value: StringDecoder | null) {
    if (value) {
      this.decoderValue = value;
      this.state |= kDecoder;
    } else {
      this.state &= ~kDecoder;
    }
  }

  get encoding(): string | null {
    return (this.state & kEncoding) !== 0 ? this.encodingValue : null;
  }
  set encoding(value: string | null) {
    if (value) {
      this.encodingValue = value;
      this.state |= kEncoding;
    } else {
      this.state &= ~kEncoding;
    }
  }

  get flowing(): boolean | null {
    return (this.state & kHasFlowing) !== 0 ? (this.state & kFlowing) !== 0 : null;
  }
  set flowing(value: boolean | null) {
    if (value == null) {
      this.state &= ~(kHasFlowing | kFlowing);
    } else if (value) {
      this.state |= (kHasFlowing | kFlowing);
    } else {
      this.state |= kHasFlowing;
      this.state &= ~kFlowing;
    }
  }

  // Legacy getter for `pipesCount`.
  get pipesCount(): number {
    return this.pipes.length;
  }

  // Legacy property for `paused`.
  get paused(): boolean {
    return (this.state & kPaused) !== 0;
  }
  set paused(value: boolean) {
    this.state |= kHasPaused;
    if (value) {
      this.state |= kPaused;
    } else {
      this.state &= ~kPaused;
    }
  }

  constructor(options: DuplexOptions | undefined, stream: Stream, isDuplex: boolean) {
    // Bit map field to store ReadableState more efficiently with 1 bit per field
    // instead of a V8 slot per field.
    this.state = kEmitClose | kAutoDestroy | kConstructed | kSync;

    // Object stream flag. Used to make read(n) ignore n and to
    // make all the buffer merging and length checks go away.
    if (options?.objectMode)
      this.state |= kObjectMode;

    if (isDuplex && options?.readableObjectMode)
      this.state |= kObjectMode;

    // The point at which it stops calling _read() to fill the buffer
    // Note: 0 is a valid value, means "don't call _read preemptively ever"
    this.highWaterMark = options ?
      getHighWaterMark((this.state & kObjectMode) !== 0, options, "readableHighWaterMark", isDuplex) :
      __getDefaultHighWaterMark(false);

    this.buffer = [];
    this.bufferIndex = 0;
    this.length = 0;
    this.pipes = [];

    // Should close be emitted on destroy. Defaults to true.
    if (options && options.emitClose === false) this.state &= ~kEmitClose;

    // Should .destroy() be called after 'end' (and potentially 'finish').
    if (options && options.autoDestroy === false) this.state &= ~kAutoDestroy;

    // Crypto is kind of old and crusty.  Historically, its default string
    // encoding is 'binary' so we have to make this configurable.
    // Everything else in the universe uses 'utf8', though.
    const defaultEncoding = options?.defaultEncoding;
    if (defaultEncoding == null || defaultEncoding === "utf8" || defaultEncoding === "utf-8") {
      this.state |= kDefaultUTF8Encoding;
    } else if (bufferIsEncoding(defaultEncoding)) {
      this.defaultEncoding = defaultEncoding;
    } else {
      throw ERR_UNKNOWN_ENCODING(defaultEncoding);
    }

    // Ref the piped dest which we need a drain event on it
    // type: null | Writable | Set<Writable>.
    this.awaitDrainWriters = null;

    if (options?.encoding) {
      this.decoder = new StringDecoder(options.encoding);
      this.encoding = options.encoding;
    }
  }

  // ReadableState.prototype[kOnConstructed]
  onConstructed(stream: Readable): void {
    if ((this.state & kNeedReadable) !== 0) {
      maybeReadMore(stream, this);
    }
  }
}

// tsn: the original Readable is a constructor function plus prototype; here a class. Duplex extends it (original
//      ObjectSetPrototypeOf(Duplex.prototype, Readable.prototype)) and builds both states itself, so the constructor takes an internal __duplex flag: with super(options, true) only the Stream part runs here.
// the event slots Node's stream constructors pre-create, in order

const kReadableSlots = ["close", "error", "data", "end", "readable"];
const kWritableSlots = ["close", "error", "prefinish", "finish", "drain"];
const kDuplexSlots = ["close", "error", "prefinish", "finish", "drain", "data", "end", "readable"];

export class Readable extends Stream {
  constructor(options?: DuplexOptions, __duplex?: boolean) {
    super(options);
    if (__duplex === true) return;
    __streamEventSlots(this, kReadableSlots);

    this._readableState = new ReadableState(options, this, false);

    if (options) {
      if (typeof options.read === "function")
        this._read = options.read;

      if (typeof options.destroy === "function")
        this._destroy = options.destroy;

      if (typeof options.construct === "function")
        this._construct = options.construct;

      if (options.signal)
        __addAbortSignal(options.signal, this);
    }

    // Stream.call(this, options); (tsn: the super call above)

    if (userMethod(this, "Stream", "_construct")) {
      construct(this, () => {
        (this._readableState as ReadableState).onConstructed(this);
      });
    }
  }

  // Readable.prototype.destroy = destroyImpl.destroy;
  destroy(err?: Error | null, cb?: StreamCallback): Readable {
    destroy(this, err, cb);
    return this;
  }
  // Readable.prototype._undestroy = destroyImpl.undestroy;
  _undestroy(): void {
    undestroy(this);
  }

  // tsn: Readable.prototype[EE.captureRejectionSymbol] and [SymbolAsyncDispose] are not ported (EventEmitter's
  //      captureRejections and `await using` are not supported)

  // Manually shove something into the read() buffer.
  // This returns true if the highWaterMark has not been hit yet,
  // similar to how Writable.write() returns true if you should
  // write() some more.
  push(chunk: unknown, encoding?: string): boolean {
    const state = this._readableState as ReadableState;
    return (state.state & kObjectMode) === 0 ?
      readableAddChunkPushByteMode(this, state, chunk, encoding) :
      readableAddChunkPushObjectMode(this, state, chunk, encoding);
  }

  // Unshift should *always* be something directly out of read().
  unshift(chunk: unknown, encoding?: string): boolean {
    const state = this._readableState as ReadableState;
    return (state.state & kObjectMode) === 0 ?
      readableAddChunkUnshiftByteMode(this, state, chunk, encoding) :
      readableAddChunkUnshiftObjectMode(this, state, chunk);
  }

  isPaused(): boolean {
    const state = this._readableState as ReadableState;
    return (state.state & kPaused) !== 0 || (state.state & (kHasFlowing | kFlowing)) === kHasFlowing;
  }

  // Backwards compatibility.
  setEncoding(enc: string): Readable {
    const state = this._readableState as ReadableState;

    const decoder = new StringDecoder(enc);
    state.decoder = decoder;
    // If setEncoding(null), decoder.encoding equals utf8.
    state.encoding = decoder.encoding;

    // Iterate over current buffer to convert already stored Buffers:
    let content = "";
    for (const data of state.buffer.slice(state.bufferIndex)) {
      content += decoder.write(data as Buffer);
    }
    if ((state.state & kEnded) !== 0)
      content += decoder.end();
    state.buffer.length = 0;
    state.bufferIndex = 0;

    if (content !== "")
      state.buffer.push(content);
    state.length = content.length;
    return this;
  }

  // You can override either this method, or the async _read(n) below.
  // tsn: the original accepts any n (parseInt when not an integer); here it is a number
  read(n?: number): unknown {
    // Same as parseInt(undefined, 10), however V8 7.3 performance regressed
    // in this scenario, so we are doing it manually.
    let nn: number;
    if (n === undefined) {
      nn = NaN;
    } else if (!Number.isInteger(n)) {
      nn = Number.parseInt(String(n), 10);
    } else {
      nn = n;
    }
    const state = this._readableState as ReadableState;
    const nOrig = nn;

    // If we're asking for more than the current hwm, then raise the hwm.
    if (nn > state.highWaterMark)
      state.highWaterMark = computeNewHighWaterMark(nn);

    if (nn !== 0)
      state.state &= ~kEmittedReadable;

    // If we're doing read(0) to trigger a readable event, but we
    // already have a bunch of data in the buffer, then just trigger
    // the 'readable' event and move on. `state.length` cannot change
    // within this block, so it is loaded once instead of three times.
    const stateLength = state.length;
    if (nn === 0 &&
        (state.state & kNeedReadable) !== 0 &&
        ((state.highWaterMark !== 0 ?
          stateLength >= state.highWaterMark :
          stateLength > 0) ||
         (state.state & kEnded) !== 0)) {
      if (stateLength === 0 && (state.state & kEnded) !== 0)
        endReadable(this);
      else
        emitReadable(this);
      return null;
    }

    nn = howMuchToRead(nn, state);

    // If we've ended, and we're now clear, then finish it up.
    if (nn === 0 && (state.state & kEnded) !== 0) {
      if (state.length === 0)
        endReadable(this);
      return null;
    }

    // All the actual chunk generation logic needs to be
    // *below* the call to _read.  The reason is that in certain
    // synthetic stream cases, such as passthrough streams, _read
    // may be a completely synchronous operation which may change
    // the state of the read buffer, providing enough data when
    // before there was *not* enough.
    //
    // So, the steps are:
    // 1. Figure out what the state of things will be after we do
    // a read from the buffer.
    //
    // 2. If that resulting state will trigger a _read, then call _read.
    // Note that this may be asynchronous, or synchronous.  Yes, it is
    // deeply ugly to write APIs this way, but that still doesn't mean
    // that the Readable class should behave improperly, as streams are
    // designed to be sync/async agnostic.
    // Take note if the _read call is sync or async (ie, if the read call
    // has returned yet), so that we know whether or not it's safe to emit
    // 'readable' etc.
    //
    // 3. Actually pull the requested chunks out of the buffer and return.

    // if we need a readable event, then we need to do some reading.
    let doRead = (state.state & kNeedReadable) !== 0;

    // If we currently have less than the highWaterMark, then also read some.
    if (state.length === 0 || state.length - nn < state.highWaterMark) {
      doRead = true;
    }

    // However, if we've ended, then there's no point, if we're already
    // reading, then it's unnecessary, if we're constructing we have to wait,
    // and if we're destroyed or errored, then it's not allowed,
    if ((state.state & (kReading | kEnded | kDestroyed | kErrored | kConstructed)) !== kConstructed) {
      doRead = false;
    } else if (doRead) {
      state.state |= kReading | kSync;
      // If the length is currently zero, then we *need* a readable event.
      if (state.length === 0)
        state.state |= kNeedReadable;

      // Call internal read method
      try {
        this._read(state.highWaterMark);
      } catch (err) {
        errorOrDestroy(this, err as Error);
      }
      state.state &= ~kSync;

      // If _read pushed data synchronously, then `reading` will be false,
      // and we need to re-evaluate how much data we can return to the user.
      if ((state.state & kReading) === 0)
        nn = howMuchToRead(nOrig, state);
    }

    let ret: unknown;
    if (nn > 0)
      ret = fromList(nn, state);
    else
      ret = null;

    if (ret === null) {
      state.state |= state.length <= state.highWaterMark ? kNeedReadable : 0;
      nn = 0;
    } else {
      state.length -= nn;
      if ((state.state & kMultiAwaitDrain) !== 0) {
        (state.awaitDrainWritersSet as Set<Stream>).clear();
      } else {
        state.awaitDrainWriters = null;
      }
    }

    if (state.length === 0) {
      // If we have nothing in the buffer, then we want to know
      // as soon as we *do* get something into the buffer.
      if ((state.state & kEnded) === 0)
        state.state |= kNeedReadable;

      // If we tried to read() past the EOF, then emit end on the next tick.
      if (nOrig !== nn && (state.state & kEnded) !== 0)
        endReadable(this);
    }

    if (ret !== null && (state.state & (kErrorEmitted | kCloseEmitted)) === 0) {
      state.state |= kDataEmitted;
      this.emit("data", ret);
    }

    return ret;
  }

  // Abstract method.  to be overridden in specific implementation classes.
  // call cb(er, data) where data is <= n in length.
  // for virtual (non-string, non-buffer) streams, "length" is somewhat
  // arbitrary, and perhaps not very meaningful.
  _read(n: number): void {
    throw ERR_METHOD_NOT_IMPLEMENTED("_read()");
  }

  pipe<T>(dest: T, pipeOpts?: { end?: boolean }): T {
    Readable_prototype_pipe(this, dest, pipeOpts);
    return dest;
  }

  unpipe(dest?: any): Readable {
    const state = this._readableState as ReadableState;
    // tsn: the original unpipeInfo is the object literal { hasUnpiped: false }
    const unpipeInfo = new UnpipeInfo();

    // If we're not piping anywhere, then do nothing.
    if (state.pipes.length === 0)
      return this;

    if (!dest) {
      // remove all.
      const dests = state.pipes;
      state.pipes = [];
      this.pause();

      for (let i = 0; i < dests.length; i++)
        dests[i].emit("unpipe", this, new UnpipeInfo());
      return this;
    }

    // Try to find the right one.
    const index = state.pipes.indexOf(dest);
    if (index === -1)
      return this;

    state.pipes.splice(index, 1);
    if (state.pipes.length === 0)
      this.pause();

    dest.emit("unpipe", this, unpipeInfo);

    return this;
  }

  // Set up data events if they are asked for
  // Ensure readable listeners eventually get something.
  on(ev: string | symbol, fn: Listener): this {
    super.on(ev, fn);
    Readable_onAdded(this, ev);
    return this;
  }
  // Readable.prototype.addListener = Readable.prototype.on;
  addListener(ev: string | symbol, fn: Listener): this {
    return this.on(ev, fn);
  }

  removeListener(ev: string | symbol, fn: Listener): this {
    super.removeListener(ev, fn);
    Readable_onRemoved(this, ev);
    return this;
  }
  // Readable.prototype.off = Readable.prototype.removeListener;
  off(ev: string | symbol, fn: Listener): this {
    return this.removeListener(ev, fn);
  }

  removeAllListeners(...args: (string | symbol | undefined)[]): this {
    super.removeAllListeners(...args);
    const ev = args[0];

    if (ev === "readable" || ev === undefined) {
      // We need to check if there is someone still listening to
      // readable and reset the state. However this needs to happen
      // after readable has been emitted but before I/O (nextTick) to
      // support once('readable', fn) cycles. This means that calling
      // resume within the same tick will have no
      // effect.
      process.nextTick(updateReadableListening, this);
    }

    return this;
  }

  // pause() and resume() are remnants of the legacy readable stream API
  // If the user uses them, then switch into old mode.
  resume(): Readable {
    const state = this._readableState as ReadableState;
    if ((state.state & kFlowing) === 0) {
      // We flow only if there is no one listening
      // for readable, but we still have to call
      // resume().
      state.state |= kHasFlowing;
      if ((state.state & kReadableListening) === 0) {
        state.state |= kFlowing;
      } else {
        state.state &= ~kFlowing;
      }
      resume(this, state);
    }
    state.state |= kHasPaused;
    state.state &= ~kPaused;
    return this;
  }

  pause(): Readable {
    const state = this._readableState as ReadableState;
    if ((state.state & (kHasFlowing | kFlowing)) !== kHasFlowing) {
      state.state |= kHasFlowing;
      state.state &= ~kFlowing;
      this.emit("pause");
    }
    state.state |= kHasPaused | kPaused;
    return this;
  }

  // Wrap an old-style stream as the async data source.
  // This is *not* part of the readable stream interface.
  // It is an ugly unfortunate mess of history.
  wrap(stream: any): Readable {
    let paused = false;

    // TODO (ronag): Should this.destroy(err) emit
    // 'error' on the wrapped stream? Would require
    // a static factory method, e.g. Readable.wrap(stream).

    stream.on("data", (...a: unknown[]) => {
      if (!this.push(a[0]) && typeof stream.pause === "function") {
        paused = true;
        stream.pause();
      }
    });

    stream.on("end", (...a: unknown[]) => {
      this.push(null);
    });

    stream.on("error", (...a: unknown[]) => {
      errorOrDestroy(this, a[0] as Error);
    });

    stream.on("close", (...a: unknown[]) => {
      this.destroy();
    });

    stream.on("destroy", (...a: unknown[]) => {
      this.destroy();
    });

    this._read = (n: number) => {
      if (paused && typeof stream.resume === "function") {
        paused = false;
        stream.resume();
      }
    };

    // Proxy all the other methods. Important when wrapping filters and duplexes.
    // tsn: the original binds the wrapped stream's other methods onto `this` (attached by name at run time); tsn classes cannot, so nothing is attached

    return this;
  }

  // Readable.prototype[SymbolAsyncIterator]
  [Symbol.asyncIterator](): AsyncGenerator<unknown> {
    return streamToAsyncIterator(this, undefined);
  }
  __asyncIterator(): AsyncGenerator<unknown> {
    return streamToAsyncIterator(this, undefined);
  }

  iterator(options?: { destroyOnReturn?: boolean }): AsyncGenerator<unknown> {
    return streamToAsyncIterator(this, options);
  }

  // Making it explicit these properties are not enumerable
  // because otherwise some prototype manipulation in
  // userland will fail.
  get readable(): boolean {
    const r = this._readableState;
    // r.readable === false means that this is part of a Duplex stream
    // where the readable side was disabled upon construction.
    // Compat. The user might manually disable readable side through
    // deprecated setter.
    return !!r && r.readable !== false && !r.destroyed && !r.errorEmitted &&
      !r.endEmitted;
  }
  set readable(val: boolean) {
    // Backwards compat.
    if (this._readableState) {
      this._readableState.readable = !!val;
    }
  }

  get readableDidRead(): boolean {
    return (this._readableState as ReadableState).dataEmitted;
  }

  get readableAborted(): boolean {
    const r = this._readableState as ReadableState;
    return !!(
      r.readable !== false &&
      (r.destroyed || r.errored) &&
      !r.endEmitted
    );
  }

  get readableHighWaterMark(): number {
    return (this._readableState as ReadableState).highWaterMark;
  }

  get readableBuffer(): unknown[] {
    // tsn: the original returns state.buffer itself (including the already-read slots before bufferIndex, set to null)
    return (this._readableState as ReadableState).buffer;
  }

  get readableFlowing(): boolean | null {
    return (this._readableState as ReadableState).flowing;
  }
  set readableFlowing(state: boolean | null) {
    if (this._readableState) {
      this._readableState.flowing = state;
    }
  }

  get readableLength(): number {
    return (this._readableState as ReadableState).length;
  }

  get readableObjectMode(): boolean {
    return this._readableState ? this._readableState.objectMode : false;
  }

  get readableEncoding(): string | null {
    return this._readableState ? this._readableState.encoding : null;
  }

  get errored(): Error | null {
    return this._readableState ? this._readableState.errored : null;
  }

  get closed(): boolean {
    return this._readableState ? this._readableState.closed : false;
  }

  get destroyed(): boolean {
    return this._readableState ? this._readableState.destroyed : false;
  }
  set destroyed(value: boolean) {
    // We ignore the value if the stream
    // has not been initialized yet.
    if (!this._readableState) {
      return;
    }

    // Backward compatibility, the user is explicitly
    // managing destroyed.
    this._readableState.destroyed = value;
  }

  get readableEnded(): boolean {
    return this._readableState ? this._readableState.endEmitted : false;
  }

  // Duck-typing checks (see the utils.js section)
  __hasPauseResume(): boolean { return true; }
  __readableProp(): boolean | null { return this.readable; }
  __closedProp(): boolean | null { return this.closed; }

  // Readable.from = function(iterable, opts) { return from(Readable, iterable, opts); };
  static from(iterable: unknown, opts?: DuplexOptions): Readable {
    if (typeof iterable === "string" || iterable instanceof Buffer) return fromValue(iterable, opts);
    const o = iterable as any;
    if (o && o[Symbol.asyncIterator]) return from(o[Symbol.asyncIterator](), true, opts);
    if (o && o[Symbol.iterator]) return from(o[Symbol.iterator](), false, opts);
    throw ERR_INVALID_ARG_TYPE("iterable", ["Iterable"], iterable);
  }

  // the web-stream adapters (internal/webstreams_adapters.ts, loaded on demand)
  static fromWeb(readableStream: unknown, options?: unknown): Readable {
    return webAdapters("stream.Readable.fromWeb").readableFromWeb(readableStream, options);
  }
  static toWeb(streamReadable: unknown, options?: unknown): unknown {
    return webAdapters("stream.Readable.toWeb").readableToWeb(streamReadable, options);
  }

  static wrap(src: any, options?: DuplexOptions): Readable {
    const r = new Readable({
      objectMode: options?.objectMode ?? src?.readableObjectMode ?? src?.objectMode ?? true,
      highWaterMark: options?.highWaterMark,
      encoding: options?.encoding,
      destroy(err: Error | null, callback: StreamCallback) {
        destroyer(src, err);
        callback(err);
      },
    });
    return r.wrap(src);
  }
}

class UnpipeInfo {
  hasUnpiped: boolean = false;
}

function readableAddChunkUnshiftByteMode(stream: Readable, state: ReadableState, chunk: unknown, encoding: string | undefined): boolean {
  if (chunk === null) {
    state.state &= ~kReading;
    onEofChunk(stream, state);

    return false;
  }

  if (typeof chunk === "string") {
    encoding ||= state.defaultEncoding;
    if (state.encoding !== encoding) {
      if (state.encoding) {
        // When unshifting, if state.encoding is set, we have to save
        // the string in the BufferList with the state encoding.
        chunk = Buffer.from(chunk, encoding as BufferEncoding).toString(state.encoding as BufferEncoding);
      } else {
        chunk = Buffer.from(chunk, encoding as BufferEncoding);
      }
    }
  } else if (isArrayBufferView(chunk)) {
    // tsn: the original checks Buffer first, then other views; a Buffer is a view too, and only non-Buffer views are converted
    if (!(chunk instanceof Buffer)) chunk = uint8ArrayToBuffer(chunk);
  } else if (chunk !== undefined) {
    errorOrDestroy(stream, ERR_INVALID_ARG_TYPE(
      "chunk", ["string", "Buffer", "TypedArray", "DataView"], chunk));
    return false;
  }


  if (!(chunk && chunkLength(chunk) > 0)) {
    return canPushMore(state);
  }

  return readableAddChunkUnshiftValue(stream, state, chunk);
}

function readableAddChunkUnshiftObjectMode(stream: Readable, state: ReadableState, chunk: unknown): boolean {
  if (chunk === null) {
    state.state &= ~kReading;
    onEofChunk(stream, state);

    return false;
  }

  return readableAddChunkUnshiftValue(stream, state, chunk);
}

function readableAddChunkUnshiftValue(stream: Readable, state: ReadableState, chunk: unknown): boolean {
  if ((state.state & kEndEmitted) !== 0)
    errorOrDestroy(stream, ERR_STREAM_UNSHIFT_AFTER_END_EVENT());
  else if ((state.state & (kDestroyed | kErrored)) !== 0)
    return false;
  else
    addChunk(stream, state, chunk, true);

  return canPushMore(state);
}

function readableAddChunkPushByteMode(stream: Readable, state: ReadableState, chunk: unknown, encoding: string | undefined): boolean {
  if (chunk === null) {
    state.state &= ~kReading;
    onEofChunk(stream, state);
    return false;
  }

  if (typeof chunk === "string") {
    encoding ||= state.defaultEncoding;
    if (state.encoding !== encoding) {
      chunk = Buffer.from(chunk, encoding as BufferEncoding);
      encoding = "";
    }
  } else if (chunk instanceof Buffer) {
    encoding = "";
  } else if (isArrayBufferView(chunk)) {
    chunk = uint8ArrayToBuffer(chunk);
    encoding = "";
  } else if (chunk !== undefined) {
    errorOrDestroy(stream, ERR_INVALID_ARG_TYPE(
      "chunk", ["string", "Buffer", "TypedArray", "DataView"], chunk));
    return false;
  }

  if (!chunk || chunkLength(chunk) <= 0) {
    state.state &= ~kReading;
    maybeReadMore(stream, state);

    return canPushMore(state);
  }

  if ((state.state & kEnded) !== 0) {
    errorOrDestroy(stream, ERR_STREAM_PUSH_AFTER_EOF());
    return false;
  }

  if ((state.state & (kDestroyed | kErrored)) !== 0) {
    return false;
  }

  state.state &= ~kReading;
  if ((state.state & kDecoder) !== 0 && !encoding) {
    chunk = (state.decoderValue as StringDecoder).write(chunk as Buffer);
    if (chunkLength(chunk) === 0) {
      maybeReadMore(stream, state);
      return canPushMore(state);
    }
  }

  addChunk(stream, state, chunk, false);
  return canPushMore(state);
}

function readableAddChunkPushObjectMode(stream: Readable, state: ReadableState, chunk: unknown, encoding: string | undefined): boolean {
  if (chunk === null) {
    state.state &= ~kReading;
    onEofChunk(stream, state);
    return false;
  }

  if ((state.state & kEnded) !== 0) {
    errorOrDestroy(stream, ERR_STREAM_PUSH_AFTER_EOF());
    return false;
  }

  if ((state.state & (kDestroyed | kErrored)) !== 0) {
    return false;
  }

  state.state &= ~kReading;

  if ((state.state & kDecoder) !== 0 && !encoding) {
    chunk = (state.decoderValue as StringDecoder).write(chunk as Buffer);
  }

  addChunk(stream, state, chunk, false);
  return canPushMore(state);
}

function canPushMore(state: ReadableState): boolean {
  // We can push more data if we are below the highWaterMark.
  // Also, if we have no data yet, we can stand some more bytes.
  // This is to work around cases where hwm=0, such as the repl.
  return (state.state & kEnded) === 0 &&
    (state.length < state.highWaterMark || state.length === 0);
}

function addChunk(stream: Readable, state: ReadableState, chunk: unknown, addToFront: boolean): void {
  if ((state.state & (kFlowing | kSync | kDataListening)) === (kFlowing | kDataListening) && state.length === 0) {
    // Use the guard to avoid creating `Set()` repeatedly
    // when we have multiple pipes.
    if ((state.state & kMultiAwaitDrain) !== 0) {
      (state.awaitDrainWritersSet as Set<Stream>).clear();
    } else {
      state.awaitDrainWriters = null;
    }

    state.state |= kDataEmitted;
    stream.emit("data", chunk);
  } else {
    // Update the buffer info.
    state.length += (state.state & kObjectMode) !== 0 ? 1 : chunkLength(chunk);
    if (addToFront) {
      if (state.bufferIndex > 0) {
        state.buffer[--state.bufferIndex] = chunk;
      } else {
        state.buffer.unshift(chunk); // Slow path
      }
    } else {
      state.buffer.push(chunk);
    }

    if ((state.state & kNeedReadable) !== 0)
      emitReadable(stream);
  }
  maybeReadMore(stream, state);
}

// Don't raise the hwm > 1GB.
const MAX_HWM = 0x40000000;
function computeNewHighWaterMark(n: number): number {
  if (n > MAX_HWM) {
    throw ERR_OUT_OF_RANGE("size", "<= 1GiB", n);
  } else {
    // Get the next highest power of 2 to prevent increasing hwm excessively in
    // tiny amounts.
    n--;
    n |= n >>> 1;
    n |= n >>> 2;
    n |= n >>> 4;
    n |= n >>> 8;
    n |= n >>> 16;
    n++;
  }
  return n;
}

// This function is designed to be inlinable, so please take care when making
// changes to the function body.
function howMuchToRead(n: number, state: ReadableState): number {
  if (n <= 0 || (state.length === 0 && (state.state & kEnded) !== 0))
    return 0;
  if ((state.state & kObjectMode) !== 0)
    return 1;
  if (Number.isNaN(n)) {
    // Only flow one buffer at a time.
    if ((state.state & kFlowing) !== 0 && state.length)
      return chunkLength(state.buffer[state.bufferIndex]);
    return state.length;
  }
  if (n <= state.length)
    return n;
  return (state.state & kEnded) !== 0 ? state.length : 0;
}

function onEofChunk(stream: Readable, state: ReadableState): void {
  if ((state.state & kEnded) !== 0) return;
  const decoder = (state.state & kDecoder) !== 0 ? state.decoderValue : null;
  if (decoder) {
    const chunk = decoder.end();
    if (chunk?.length) {
      state.buffer.push(chunk);
      state.length += (state.state & kObjectMode) !== 0 ? 1 : chunk.length;
    }
  }
  state.state |= kEnded;

  if ((state.state & kSync) !== 0) {
    // If we are sync, wait until next tick to emit the data.
    // Otherwise we risk emitting data in the flow()
    // the readable code triggers during a read() call.
    emitReadable(stream);
  } else {
    // Emit 'readable' now to make sure it gets picked up.
    state.state &= ~kNeedReadable;
    state.state |= kEmittedReadable;
    // We have to emit readable now that we are EOF. Modules
    // in the ecosystem (e.g. dicer) rely on this event being sync.
    emitReadable_(stream);
  }
}

// Don't emit readable right away in sync mode, because this can trigger
// another read() call => stack overflow.  This way, it might trigger
// a nextTick recursion warning, but that's not so bad.
function emitReadable(stream: Readable): void {
  const state = stream._readableState as ReadableState;
  state.state &= ~kNeedReadable;
  if ((state.state & kEmittedReadable) === 0) {
    state.state |= kEmittedReadable;
    process.nextTick(emitReadable_, stream);
  }
}

function emitReadable_(stream: Readable): void {
  const state = stream._readableState as ReadableState;
  if ((state.state & (kDestroyed | kErrored)) === 0 && (state.length || (state.state & kEnded) !== 0)) {
    stream.emit("readable");
    state.state &= ~kEmittedReadable;
  }

  // The stream needs another readable event if:
  // 1. It is not flowing, as the flow mechanism will take
  //    care of it.
  // 2. It is not ended.
  // 3. It is below the highWaterMark, so we can schedule
  //    another readable later.
  state.state |=
    (state.state & (kFlowing | kEnded)) === 0 &&
    state.length <= state.highWaterMark ? kNeedReadable : 0;
  flow(stream);
}


// At this point, the user has presumably seen the 'readable' event,
// and called read() to consume some data.  that may have triggered
// in turn another _read(n) call, in which case reading = true if
// it's in progress.
// However, if we're not ended, or reading, and the length < hwm,
// then go ahead and try to read some more preemptively.
function maybeReadMore(stream: Readable, state: ReadableState): void {
  if ((state.state & (kReadingMore | kReading | kConstructed)) === kConstructed) {
    state.state |= kReadingMore;
    process.nextTick(maybeReadMore_, stream, state);
  }
}

function maybeReadMore_(stream: Readable, state: ReadableState): void {
  // Attempt to read more data if we should.
  //
  // The conditions for reading more data are (one of):
  // - Not enough data buffered (state.length < state.highWaterMark). The loop
  //   is responsible for filling the buffer with enough data if such data
  //   is available. If highWaterMark is 0 and we are not in the flowing mode
  //   we should _not_ attempt to buffer any extra data. We'll get more data
  //   when the stream consumer calls read() instead.
  // - No data in the buffer, and the stream is in flowing mode. In this mode
  //   the loop below is responsible for ensuring read() is called. Failing to
  //   call read here would abort the flow and there's no other mechanism for
  //   continuing the flow if the stream consumer has just subscribed to the
  //   'data' event.
  //
  // In addition to the above conditions to keep reading data, the following
  // conditions prevent the data from being read:
  // - The stream has ended (state.ended).
  // - There is already a pending 'read' operation (state.reading). This is a
  //   case where the stream has called the implementation defined _read()
  //   method, but they are processing the call asynchronously and have _not_
  //   called push() with new data. In this case we skip performing more
  //   read()s. The execution ends in this method again after the _read() ends
  //   up calling push() with more data.
  while ((state.state & (kReading | kEnded)) === 0 &&
         (state.length < state.highWaterMark ||
          ((state.state & kFlowing) !== 0 && state.length === 0))) {
    const len = state.length;
    stream.read(0);
    if (len === state.length)
      // Didn't get any data, stop spinning.
      break;
  }
  state.state &= ~kReadingMore;
}

function Readable_prototype_pipe(src: Readable, dest: any, pipeOpts?: { end?: boolean }): any {
  const state = src._readableState as ReadableState;

  if (state.pipes.length === 1) {
    if ((state.state & kMultiAwaitDrain) === 0) {
      state.state |= kMultiAwaitDrain;
      const set = new Set<any>();
      if (state.awaitDrainWriters) set.add(state.awaitDrainWriters);
      state.awaitDrainWritersSet = set;
    }
  }

  state.pipes.push(dest);

  // tsn: original `dest !== process.stdout && dest !== process.stderr`; here dest._isStdio (true for exactly those two)
  const doEnd = (!pipeOpts || pipeOpts.end !== false) &&
              !dest._isStdio;

  const endFn = doEnd ? onend : unpipe;
  if ((state.state & kEndEmitted) !== 0)
    process.nextTick(() => endFn()); // tsn: original process.nextTick(endFn) (endFn has the listener representation, so it is wrapped)
  else
    src.once("end", endFn);

  dest.on("unpipe", onunpipe);
  function onunpipe(...a: unknown[]): void {
    const readable = a[0];
    const unpipeInfo = a.length > 1 ? a[1] : undefined;
    if (readable === src) {
      if (unpipeInfo instanceof UnpipeInfo && unpipeInfo.hasUnpiped === false) {
        unpipeInfo.hasUnpiped = true;
        cleanup();
      }
    }
  }

  function onend(...a: unknown[]): void {
    dest.end();
  }

  let ondrain: Listener | null = null;

  let cleanedUp = false;
  function cleanup(): void {
    // Cleanup event handlers once the pipe is broken.
    removeListener(dest, "close", onclose);
    removeListener(dest, "finish", onfinish);
    if (ondrain) {
      removeListener(dest, "drain", ondrain);
    }
    removeListener(dest, "error", onerror);
    removeListener(dest, "unpipe", onunpipe);
    src.removeListener("end", onend);
    src.removeListener("end", unpipe);
    src.removeListener("data", ondata);

    cleanedUp = true;

    // If the reader is waiting for a drain event from this
    // specific writer, then it would cause it to never start
    // flowing again.
    // So, if this is awaiting a drain, then we just call it now.
    // If we don't know, then assume that we are waiting for one.
    if (ondrain && (state.awaitDrainWriters || ((state.state & kMultiAwaitDrain) !== 0 && state.awaitDrainWritersSet)) &&
        (!dest._writableState || dest._writableState.needDrain))
      ondrain();
  }

  function pause(): void {
    // If the user unpiped during `dest.write()`, it is possible
    // to get stuck in a permanently paused state if that write
    // also returned false.
    // => Check whether `dest` is still a piping destination.
    if (!cleanedUp) {
      if (state.pipes.length === 1 && state.pipes[0] === dest) {
        state.awaitDrainWriters = dest;
        state.state &= ~kMultiAwaitDrain;
      } else if (state.pipes.length > 1 && state.pipes.includes(dest)) {
        (state.awaitDrainWritersSet as Set<any>).add(dest);
      }
      src.pause();
    }
    if (!ondrain) {
      // When the dest drains, it reduces the awaitDrain counter
      // on the source.  This would be more elegant with a .once()
      // handler in flow(), but adding and removing repeatedly is
      // too slow.
      ondrain = pipeOnDrain(src, dest);
      dest.on("drain", ondrain);
    }
  }

  src.on("data", ondata);
  function ondata(...a: unknown[]): void {
    const chunk = a[0];
    try {
      const ret = dest.write(chunk);

      if (ret === false) {
        pause();
      }
    } catch (error) {
      dest.destroy(error as Error);
    }
  }

  // If the dest has an error, then stop piping into it.
  // However, don't suppress the throwing behavior for this.
  function onerror(...a: unknown[]): void {
    const er = a[0] as Error;
    unpipe();
    removeListener(dest, "error", onerror);
    if (listenerCount(dest, "error") === 0) {
      const s = dest._writableState || dest._readableState;
      if (s && !s.errorEmitted) {
        // User incorrectly emitted 'error' directly on the stream.
        errorOrDestroy(dest, er);
      } else {
        dest.emit("error", er);
      }
    }
  }

  // Make sure our error handler is attached before userland ones.
  prependListener(dest, "error", onerror);

  // Both close and finish should trigger unpipe, but only once.
  function onclose(...a: unknown[]): void {
    removeListener(dest, "finish", onfinish);
    unpipe();
  }
  dest.once("close", onclose);
  function onfinish(...a: unknown[]): void {
    removeListener(dest, "close", onclose);
    unpipe();
  }
  dest.once("finish", onfinish);

  function unpipe(...a: unknown[]): void {
    src.unpipe(dest);
  }

  // Tell the dest that it's being piped to.
  dest.emit("pipe", src);

  // Start the flow if it hasn't been started already.

  if (dest.writableNeedDrain === true) {
    pause();
  } else if ((state.state & kFlowing) === 0) {
    src.resume();
  }

  return dest;
}

function pipeOnDrain(src: Readable, dest: any): Listener {
  return function pipeOnDrainFunctionResult(...a: unknown[]): void {
    const state = src._readableState as ReadableState;

    // `ondrain` will call directly,
    // `this` maybe not a reference to dest,
    // so we use the real dest here.
    if (state.awaitDrainWriters === dest) {
      state.awaitDrainWriters = null;
    } else if ((state.state & kMultiAwaitDrain) !== 0) {
      (state.awaitDrainWritersSet as Set<any>).delete(dest);
    }

    // tsn: original `!state.awaitDrainWriters || state.awaitDrainWriters.size === 0` (three kinds of value in one field)
    const multi = (state.state & kMultiAwaitDrain) !== 0;
    if ((multi ? (state.awaitDrainWritersSet as Set<any>).size === 0 : !state.awaitDrainWriters) &&
      (state.state & kDataListening) !== 0) {
      src.resume();
    }
  };
}

// The part of Readable.prototype.on after Stream.prototype.on
function Readable_onAdded(self: Readable, ev: string | symbol): void {
  const state = self._readableState as ReadableState;

  if (ev === "data") {
    state.state |= kDataListening;

    // Update readableListening so that resume() may be a no-op
    // a few lines down. This is needed to support once('readable').
    state.state |= self.listenerCount("readable") > 0 ? kReadableListening : 0;

    // Try start flowing on next tick if stream isn't explicitly paused.
    if ((state.state & (kHasFlowing | kFlowing)) !== kHasFlowing) {
      self.resume();
    }
  } else if (ev === "readable") {
    if ((state.state & (kEndEmitted | kReadableListening)) === 0) {
      state.state |= kReadableListening | kNeedReadable | kHasFlowing;
      state.state &= ~(kFlowing | kEmittedReadable);
      if (state.length) {
        emitReadable(self);
      } else if ((state.state & kReading) === 0) {
        process.nextTick(nReadingNextTick, self);
      }
    }
  }
}

// The part of Readable.prototype.removeListener after Stream.prototype.removeListener
function Readable_onRemoved(self: Readable, ev: string | symbol): void {
  const state = self._readableState as ReadableState;
  if (ev === "readable") {
    // We need to check if there is someone still listening to
    // readable and reset the state. However this needs to happen
    // after readable has been emitted but before I/O (nextTick) to
    // support once('readable', fn) cycles. This means that calling
    // resume within the same tick will have no
    // effect.
    process.nextTick(updateReadableListening, self);
  } else if (ev === "data" && self.listenerCount("data") === 0) {
    state.state &= ~kDataListening;
  }
}

function updateReadableListening(self: Readable): void {
  const state = self._readableState as ReadableState;

  if (self.listenerCount("readable") > 0) {
    state.state |= kReadableListening;
  } else {
    state.state &= ~kReadableListening;
  }

  if ((state.state & (kHasPaused | kPaused | kResumeScheduled)) === (kHasPaused | kResumeScheduled)) {
    // Flowing needs to be set to true now, otherwise
    // the upcoming resume will not flow.
    state.state |= kHasFlowing | kFlowing;

    // Crude way to check if we should resume.
  } else if ((state.state & kDataListening) !== 0) {
    self.resume();
  } else if ((state.state & kReadableListening) === 0) {
    state.state &= ~(kHasFlowing | kFlowing);
  }
}

function nReadingNextTick(self: Readable): void {
  self.read(0);
}

function resume(stream: Readable, state: ReadableState): void {
  if ((state.state & kResumeScheduled) === 0) {
    state.state |= kResumeScheduled;
    process.nextTick(resume_, stream, state);
  }
}

function resume_(stream: Readable, state: ReadableState): void {
  if ((state.state & kReading) === 0) {
    stream.read(0);
  }

  state.state &= ~kResumeScheduled;
  stream.emit("resume");
  flow(stream);
  if ((state.state & (kFlowing | kReading)) === kFlowing)
    stream.read(0);
}

function flow(stream: Readable): void {
  const state = stream._readableState as ReadableState;
  while ((state.state & kFlowing) !== 0 && stream.read() !== null);
}

function streamToAsyncIterator(stream: any, options: { destroyOnReturn?: boolean } | undefined): AsyncGenerator<unknown> {
  if (typeof stream.read !== "function") {
    stream = Readable.wrap(stream, { objectMode: true });
  }
  const iter = createAsyncIterator(stream, options);
  (iter as any).stream = stream;
  return iter;
}

// Keep the simple readable-only case cheap. Duplex, already closing, and
// nonstandard streams need the full end-of-stream checks.
function watchIteratorEnd(stream: any, end: StreamCallback): () => void {
  if (stream instanceof Readable && stream._writableState === null) {
    const state = stream._readableState as ReadableState;
    const mask = kAutoDestroy | kEmitClose | kConstructed;
    if (
      (state.state & (mask | kClosed | kErrorEmitted | kEndEmitted | kDestroyed)) === mask &&
      state.readable !== false &&
      !((stream as any).req && (stream as any).aborted)
    ) {
      let finished = false;
      const onEnd = (): void => {
        finished = true;
        if (stream.destroyed) end(null);
      };
      const onClose = (): void => {
        end(getEosOnCloseError(stream, true, finished, false, false));
      };
      stream.on("end", onEnd);
      stream.on("error", end);
      stream.on("close", onClose);
      return () => {
        removeListener(stream, "end", onEnd);
        removeListener(stream, "error", end);
        removeListener(stream, "close", onClose);
      };
    }
  }
  return __eos(stream, { writable: false }, end);
}

async function* createAsyncIterator(stream: any, options: { destroyOnReturn?: boolean } | undefined): AsyncGenerator<unknown> {
  // Waiting for readable and yielding a chunk are separate async boundaries.
  // Never consume a chunk inside the readable event itself.
  let resume: (() => void) | undefined;
  const wake = (): void => {
    const resolve = resume;
    if (resolve !== undefined) {
      resume = undefined;
      resolve();
    }
  };
  stream.on("readable", wake);

  let error: Error | null | undefined;
  const onEos = (err?: Error | null): void => {
    if (error !== undefined) return;
    error = err ?? null;
    wake();
  };
  const cleanup = watchIteratorEnd(stream, onEos);

  try {
    while (true) {
      const chunk = stream.destroyed ? null : stream.read();
      if (chunk !== null) {
        yield chunk;
      } else if (error) {
        throw error;
      } else if (error === null) {
        return;
      } else {
        await new Promise<void>((resolve) => {
          resume = resolve;
        });
      }
    }
  } catch (err) {
    error = aggregateTwoErrors(error, err as Error);
    throw error;
  } finally {
    const preserveHalfOpenDuplex =
      error === null &&
      stream.allowHalfOpen === true &&
      stream.writable === true &&
      stream.writableEnded !== true;

    if (
      (error || options?.destroyOnReturn !== false) &&
      (error === undefined || stream._readableState?.autoDestroy) &&
      !preserveHalfOpenDuplex
    ) {
      destroyer(stream, null);
    } else {
      removeListener(stream, "readable", wake);
      cleanup();
    }
  }
}

// Pluck off n bytes from an array of buffers.
// Length is the combined lengths of all the buffers in the list.
// This function is designed to be inlinable, so please take care when making
// changes to the function body.
function fromList(n: number, state: ReadableState): unknown {
  // `state.length` cannot change while this function runs (only the
  // caller updates it, after this returns) and the chunk lengths feeding
  // the copy loops cannot change across the copy calls, so every
  // repeated property load below is hoisted into a local.
  const stateLength = state.length;

  // nothing buffered.
  if (stateLength === 0)
    return null;

  let idx = state.bufferIndex;
  let ret: unknown;

  const buf = state.buffer;
  const len = buf.length;

  if ((state.state & kObjectMode) !== 0) {
    ret = buf[idx];
    buf[idx++] = null;
  } else if (!n || n >= stateLength) {
    // Read it all, truncate the list.
    if ((state.state & kDecoder) !== 0) {
      let s = "";
      while (idx < len) {
        s += buf[idx] as string;
        buf[idx++] = null;
      }
      ret = s;
    } else if (len - idx === 0) {
      ret = Buffer.alloc(0);
    } else if (len - idx === 1) {
      ret = buf[idx];
      buf[idx++] = null;
    } else {
      const b = Buffer.allocUnsafe(stateLength);

      let i = 0;
      while (idx < len) {
        const data = buf[idx] as Buffer;
        b.set(data, i);
        i += data.length;
        buf[idx++] = null;
      }
      ret = b;
    }
  } else {
    const first = buf[idx];
    const firstLength = chunkLength(first);
    if (n < firstLength) {
      // `slice` is the same for buffers and strings.
      // tsn: the original first.slice(0, n) works for both kinds; here split by kind
      if (typeof first === "string") {
        ret = first.slice(0, n);
        buf[idx] = first.slice(n);
      } else {
        const fb = first as Buffer;
        ret = fb.subarray(0, n);
        buf[idx] = fb.subarray(n);
      }
    } else if (n === firstLength) {
      // First chunk is a perfect match.
      ret = first;
      buf[idx++] = null;
    } else if ((state.state & kDecoder) !== 0) {
      let s = "";
      while (idx < len) {
        const str = buf[idx] as string;
        const strLength = str.length;
        if (n > strLength) {
          s += str;
          n -= strLength;
          buf[idx++] = null;
        } else {
          if (n === strLength) {
            s += str;
            buf[idx++] = null;
          } else {
            s += str.slice(0, n);
            buf[idx] = str.slice(n);
          }
          break;
        }
      }
      ret = s;
    } else {
      const b = Buffer.allocUnsafe(n);

      const retLen = n;
      while (idx < len) {
        const data = buf[idx] as Buffer;
        const dataLength = data.length;
        if (n > dataLength) {
          b.set(data, retLen - n);
          n -= dataLength;
          buf[idx++] = null;
        } else {
          if (n === dataLength) {
            b.set(data, retLen - n);
            buf[idx++] = null;
          } else {
            b.set(data.subarray(0, n), retLen - n);
            buf[idx] = data.subarray(n);
          }
          break;
        }
      }
      ret = b;
    }
  }

  if (idx === len) {
    state.buffer.length = 0;
    state.bufferIndex = 0;
  } else if (idx > 1024) {
    state.buffer.splice(0, idx);
    state.bufferIndex = 0;
  } else {
    state.bufferIndex = idx;
  }

  return ret;
}

function endReadable(stream: Readable): void {
  const state = stream._readableState as ReadableState;

  if ((state.state & (kEndEmitted | kEndScheduled)) === 0) {
    state.state |= kEnded | kEndScheduled;
    process.nextTick(endReadableNT, state, stream);
  }
}

function endReadableNT(state: ReadableState, stream: Readable): void {
  // The scheduled tick is running; allow endReadable() to schedule again.
  // This matters both when the 'end' emission is skipped below (e.g. after
  // an unshift()) and when the stream is later reset for reuse
  // (see undestroy()), which clears kEndEmitted but not this flag.
  state.state &= ~kEndScheduled;

  // Check that we didn't get one last unshift.
  if ((state.state & (kErrored | kCloseEmitted | kEndEmitted)) === 0 && state.length === 0) {
    state.state |= kEndEmitted;
    stream.emit("end");

    if ((stream as any).writable && (stream as any).allowHalfOpen === false) {
      process.nextTick(endWritableNT, stream);
    } else if (state.autoDestroy) {
      // In case of duplex streams we need a way to detect
      // if the writable side is ready for autoDestroy as well.
      const wState = stream._writableState;
      const autoDestroy = !wState || (
        wState.autoDestroy &&
        // We don't expect the writable to ever 'finish'
        // if writable is explicitly set to false.
        (wState.finished || wState.writable === false)
      );

      if (autoDestroy) {
        stream.destroy();
      }
    }
  }
}

function endWritableNT(stream: Readable): void {
  const writable = (stream as any).writable && !stream.writableEnded &&
    !stream.destroyed;
  if (writable) {
    stream.end();
  }
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/from.js
// ---------------------------------------------------------------------------------------------------------------

// The `typeof iterable === 'string' || iterable instanceof Buffer` branch of from()
function fromValue(iterable: unknown, opts: DuplexOptions | undefined): Readable {
  return new Readable(Object.assign({ objectMode: true }, opts, {
    read(this: Readable) {
      this.push(iterable);
      this.push(null);
    },
  }) as DuplexOptions);
}

function from(iterator: any, isAsync: boolean, opts: DuplexOptions | undefined): Readable {
  const readable = new Readable(Object.assign({ objectMode: true, highWaterMark: 1 }, opts) as DuplexOptions);

  // Flag to protect against _read
  // being called before last iteration completion.
  let reading = false;
  let isAsyncValues = false;

  readable._read = (n: number) => {
    if (!reading) {
      reading = true;

      if (isAsync) {
        nextAsync();
      } else if (isAsyncValues) {
        nextSyncWithAsyncValues();
      } else {
        nextSyncWithSyncValues();
      }
    }
  };

  // tsn: the original saves readable._destroy (Readable.prototype._destroy: cb(err)) before replacing it; here what it does is written out
  readable._destroy = (error: Error | null, cb: StreamCallback) => {
    const combinedError = error;
    close(combinedError).then(
      // nextTick is here in case cb throws
      () => process.nextTick(cb, combinedError),
      (closeError: unknown) => process.nextTick(
        cb,
        aggregateTwoErrors(combinedError, closeError as Error),
      ),
    );
  };

  async function close(error: Error | null): Promise<void> {
    const hadError = (error !== undefined) && (error !== null);
    const hasThrow = typeof iterator.throw === "function";
    if (hadError && hasThrow) {
      const r = await iterator.throw(error);
      await r.value;
      if (r.done) {
        return;
      }
    }
    if (typeof iterator.return === "function") {
      const r = await iterator.return();
      await r.value;
    }
  }

  // There are a lot of duplication here, it's done on purpose for performance
  // reasons - avoid await when not needed.

  function nextSyncWithSyncValues(): void {
    for (;;) {
      try {
        const r = iterator.next();
        const value = r.value;

        if (r.done) {
          readable.push(null);
          return;
        }

        if (value && typeof value.then === "function") {
          changeToAsyncValues(value);
          return;
        }

        if (value === null) {
          reading = false;
          throw ERR_STREAM_NULL_VALUES();
        }

        if (readable.push(value)) {
          continue;
        }

        reading = false;
      } catch (err) {
        readable.destroy(err as Error);
      }
      break;
    }
  }

  async function changeToAsyncValues(value: Promise<unknown>): Promise<void> {
    isAsyncValues = true;

    try {
      const res = await value;

      if (res === null) {
        reading = false;
        throw ERR_STREAM_NULL_VALUES();
      }

      if (readable.push(res)) {
        nextSyncWithAsyncValues();
        return;
      }

      reading = false;
    } catch (err) {
      readable.destroy(err as Error);
    }
  }

  async function nextSyncWithAsyncValues(): Promise<void> {
    for (;;) {
      try {
        const r = iterator.next();
        const value = r.value;

        if (r.done) {
          readable.push(null);
          return;
        }

        const res = (value && typeof value.then === "function") ?
          await value :
          value;

        if (res === null) {
          reading = false;
          throw ERR_STREAM_NULL_VALUES();
        }

        if (readable.push(res)) {
          continue;
        }

        reading = false;
      } catch (err) {
        readable.destroy(err as Error);
      }
      break;
    }
  }

  async function nextAsync(): Promise<void> {
    for (;;) {
      try {
        const r = await iterator.next();
        const value = r.value;

        if (r.done) {
          readable.push(null);
          return;
        }

        if (value === null) {
          reading = false;
          throw ERR_STREAM_NULL_VALUES();
        }

        if (readable.push(value)) {
          continue;
        }

        reading = false;
      } catch (err) {
        readable.destroy(err as Error);
      }
      break;
    }
  }
  return readable;
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/writable.js
// ---------------------------------------------------------------------------------------------------------------
// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.

// A bit simpler than readable streams.
// Implement an async ._write(chunk, encoding, cb), and it'll handle all
// the drain event emission and buffering.

// tsn: the original's nop (the empty callback used when none is given, recognized by `cb === nop` / `cb !== nop`) is null here (WriteCb may be null).
type WriteCb = StreamCallback | null;
function callCb(cb: WriteCb, err?: Error | null): void {
  if (cb !== null) cb(err);
}

// The original's object literal in state[kAfterWriteTickInfoValue]: { count, cb, stream, state }
class AfterWriteTickInfo {
  count: number;
  cb: WriteCb;
  stream: Stream;
  state: WritableState;
  constructor(count: number, cb: WriteCb, stream: Stream, state: WritableState) {
    this.count = count;
    this.cb = cb;
    this.stream = stream;
    this.state = state;
  }
}

const kWSync = 1 << 9; // tsn: kSync in the original (readable.js's constant of the same name lives in another file)
const kFinalCalled = 1 << 10;
const kNeedDrain = 1 << 11;
const kEnding = 1 << 12;
const kFinished = 1 << 13;
const kDecodeStrings = 1 << 14;
const kWriting = 1 << 15;
const kBufferProcessing = 1 << 16;
const kPrefinished = 1 << 17;
const kAllBuffers = 1 << 18;
const kAllNoop = 1 << 19;
const kOnFinished = 1 << 20;
const kHasWritable = 1 << 21;
const kWritable = 1 << 22;
const kCorked = 1 << 23;
const kWDefaultUTF8Encoding = 1 << 24; // tsn: kDefaultUTF8Encoding in the original
const kWriteCb = 1 << 25;
const kExpectWriteCb = 1 << 26;
const kAfterWriteTickInfo = 1 << 27;
const kAfterWritePending = 1 << 28;
const kBuffered = 1 << 29;
const kWEnded = 1 << 30; // tsn: kEnded in the original

export class WritableState {
  declare state: number;
  declare highWaterMark: number;
  declare length: number;
  declare corked: number;
  declare onwrite: StreamCallback;
  declare writelen: number;
  bufferedIndex: number = 0;
  declare pendingcb: number;
  onFinishedValue: StreamCallback[] | null = null;
  erroredValue: Error | null = null;
  defaultEncodingValue: string = "utf8";
  writeCbValue: WriteCb = null;
  afterWriteTickInfoValue: AfterWriteTickInfo | null = null;
  bufferedValue: (WriteReq | null)[] | null = null;

  // tsn: one getter / setter per flag (original: makeBitMapDescriptor + ObjectDefineProperties)
  // Object stream flag to indicate whether or not this stream
  // contains buffers or objects.
  get objectMode(): boolean { return (this.state & kObjectMode) !== 0; }
  set objectMode(value: boolean) { if (value) this.state |= kObjectMode; else this.state &= ~kObjectMode; }
  // if _final has been called.
  get finalCalled(): boolean { return (this.state & kFinalCalled) !== 0; }
  set finalCalled(value: boolean) { if (value) this.state |= kFinalCalled; else this.state &= ~kFinalCalled; }
  // drain event flag.
  get needDrain(): boolean { return (this.state & kNeedDrain) !== 0; }
  set needDrain(value: boolean) { if (value) this.state |= kNeedDrain; else this.state &= ~kNeedDrain; }
  // At the start of calling end()
  get ending(): boolean { return (this.state & kEnding) !== 0; }
  set ending(value: boolean) { if (value) this.state |= kEnding; else this.state &= ~kEnding; }
  // When end() has been called, and returned.
  get ended(): boolean { return (this.state & kWEnded) !== 0; }
  set ended(value: boolean) { if (value) this.state |= kWEnded; else this.state &= ~kWEnded; }
  // When 'finish' is emitted.
  get finished(): boolean { return (this.state & kFinished) !== 0; }
  set finished(value: boolean) { if (value) this.state |= kFinished; else this.state &= ~kFinished; }
  // Has it been destroyed.
  get destroyed(): boolean { return (this.state & kDestroyed) !== 0; }
  set destroyed(value: boolean) { if (value) this.state |= kDestroyed; else this.state &= ~kDestroyed; }
  // Should we decode strings into buffers before passing to _write?
  // this is here so that some node-core streams can optimize string
  // handling at a lower level.
  get decodeStrings(): boolean { return (this.state & kDecodeStrings) !== 0; }
  set decodeStrings(value: boolean) { if (value) this.state |= kDecodeStrings; else this.state &= ~kDecodeStrings; }
  // A flag to see when we're in the middle of a write.
  get writing(): boolean { return (this.state & kWriting) !== 0; }
  set writing(value: boolean) { if (value) this.state |= kWriting; else this.state &= ~kWriting; }
  // A flag to be able to tell if the onwrite cb is called immediately,
  // or on a later tick.  We set this to true at first, because any
  // actions that shouldn't happen until "later" should generally also
  // not happen before the first write call.
  get sync(): boolean { return (this.state & kWSync) !== 0; }
  set sync(value: boolean) { if (value) this.state |= kWSync; else this.state &= ~kWSync; }
  // A flag to know if we're processing previously buffered items, which
  // may call the _write() callback in the same tick, so that we don't
  // end up in an overlapped onwrite situation.
  get bufferProcessing(): boolean { return (this.state & kBufferProcessing) !== 0; }
  set bufferProcessing(value: boolean) { if (value) this.state |= kBufferProcessing; else this.state &= ~kBufferProcessing; }
  // Stream is still being constructed and cannot be
  // destroyed until construction finished or failed.
  // Async construction is opt in, therefore we start as
  // constructed.
  get constructed(): boolean { return (this.state & kConstructed) !== 0; }
  set constructed(value: boolean) { if (value) this.state |= kConstructed; else this.state &= ~kConstructed; }
  // Emit prefinish if the only thing we're waiting for is _write cbs
  // This is relevant for synchronous Transform streams.
  get prefinished(): boolean { return (this.state & kPrefinished) !== 0; }
  set prefinished(value: boolean) { if (value) this.state |= kPrefinished; else this.state &= ~kPrefinished; }
  // True if the error was already emitted and should not be thrown again.
  get errorEmitted(): boolean { return (this.state & kErrorEmitted) !== 0; }
  set errorEmitted(value: boolean) { if (value) this.state |= kErrorEmitted; else this.state &= ~kErrorEmitted; }
  // Should close be emitted on destroy. Defaults to true.
  get emitClose(): boolean { return (this.state & kEmitClose) !== 0; }
  set emitClose(value: boolean) { if (value) this.state |= kEmitClose; else this.state &= ~kEmitClose; }
  // Should .destroy() be called after 'finish' (and potentially 'end').
  get autoDestroy(): boolean { return (this.state & kAutoDestroy) !== 0; }
  set autoDestroy(value: boolean) { if (value) this.state |= kAutoDestroy; else this.state &= ~kAutoDestroy; }
  // Indicates whether the stream has finished destroying.
  get closed(): boolean { return (this.state & kClosed) !== 0; }
  set closed(value: boolean) { if (value) this.state |= kClosed; else this.state &= ~kClosed; }
  // True if close has been emitted or would have been emitted
  // depending on emitClose.
  get closeEmitted(): boolean { return (this.state & kCloseEmitted) !== 0; }
  set closeEmitted(value: boolean) { if (value) this.state |= kCloseEmitted; else this.state &= ~kCloseEmitted; }
  get allBuffers(): boolean { return (this.state & kAllBuffers) !== 0; }
  set allBuffers(value: boolean) { if (value) this.state |= kAllBuffers; else this.state &= ~kAllBuffers; }
  get allNoop(): boolean { return (this.state & kAllNoop) !== 0; }
  set allNoop(value: boolean) { if (value) this.state |= kAllNoop; else this.state &= ~kAllNoop; }

  // Indicates whether the stream has errored. When true all write() calls
  // should return false. This is needed since when autoDestroy
  // is disabled we need a way to tell whether the stream has failed.
  // This is/should be a cold path.
  get errored(): Error | null { return (this.state & kErrored) !== 0 ? this.erroredValue : null; }
  set errored(value: Error | null) {
    if (value) {
      this.erroredValue = value;
      this.state |= kErrored;
    } else {
      this.state &= ~kErrored;
    }
  }

  get writable(): boolean | undefined { return (this.state & kHasWritable) !== 0 ? (this.state & kWritable) !== 0 : undefined; }
  set writable(value: boolean | undefined | null) {
    if (value == null) {
      this.state &= ~(kHasWritable | kWritable);
    } else if (value) {
      this.state |= (kHasWritable | kWritable);
    } else {
      this.state |= kHasWritable;
      this.state &= ~kWritable;
    }
  }

  get defaultEncoding(): string { return (this.state & kWDefaultUTF8Encoding) !== 0 ? "utf8" : this.defaultEncodingValue; }
  set defaultEncoding(value: string) {
    if (value === "utf8" || value === "utf-8") {
      this.state |= kWDefaultUTF8Encoding;
    } else {
      this.state &= ~kWDefaultUTF8Encoding;
      this.defaultEncodingValue = value;
    }
  }

  // The callback that the user supplies to write(chunk, encoding, cb).
  get writecb(): WriteCb { return (this.state & kWriteCb) !== 0 ? this.writeCbValue : null; }
  set writecb(value: WriteCb) {
    this.writeCbValue = value;
    if (value) {
      this.state |= kWriteCb;
    } else {
      this.state &= ~kWriteCb;
    }
  }

  // Storage for data passed to the afterWrite() callback in case of
  // synchronous _write() completion.
  get afterWriteTickInfo(): AfterWriteTickInfo | null { return (this.state & kAfterWriteTickInfo) !== 0 ? this.afterWriteTickInfoValue : null; }
  set afterWriteTickInfo(value: AfterWriteTickInfo | null) {
    this.afterWriteTickInfoValue = value;
    if (value) {
      this.state |= kAfterWriteTickInfo;
    } else {
      this.state &= ~kAfterWriteTickInfo;
    }
  }

  get buffered(): (WriteReq | null)[] { return (this.state & kBuffered) !== 0 ? (this.bufferedValue as (WriteReq | null)[]) : []; }
  set buffered(value: (WriteReq | null)[]) {
    this.bufferedValue = value;
    if (value) {
      this.state |= kBuffered;
    } else {
      this.state &= ~kBuffered;
    }
  }

  constructor(options: DuplexOptions | undefined, stream: Stream, isDuplex: boolean) {
    // Bit map field to store WritableState more efficiently with 1 bit per field
    // instead of a V8 slot per field.
    this.state = kWSync | kConstructed | kEmitClose | kAutoDestroy;

    if (options?.objectMode)
      this.state |= kObjectMode;

    if (isDuplex && options?.writableObjectMode)
      this.state |= kObjectMode;

    // The point at which write() starts returning false
    // Note: 0 is a valid value, means that we always return false if
    // the entire buffer is not flushed immediately on write().
    this.highWaterMark = options ?
      getHighWaterMark((this.state & kObjectMode) !== 0, options, "writableHighWaterMark", isDuplex) :
      __getDefaultHighWaterMark(false);

    if (!options || options.decodeStrings !== false) this.state |= kDecodeStrings;

    // Should close be emitted on destroy. Defaults to true.
    if (options && options.emitClose === false) this.state &= ~kEmitClose;

    // Should .destroy() be called after 'end' (and potentially 'finish').
    if (options && options.autoDestroy === false) this.state &= ~kAutoDestroy;

    // Crypto is kind of old and crusty.  Historically, its default string
    // encoding is 'binary' so we have to make this configurable.
    // Everything else in the universe uses 'utf8', though.
    const defaultEncoding = options ? options.defaultEncoding : null;
    if (defaultEncoding == null || defaultEncoding === "utf8" || defaultEncoding === "utf-8") {
      this.state |= kWDefaultUTF8Encoding;
    } else if (bufferIsEncoding(defaultEncoding)) {
      this.state &= ~kWDefaultUTF8Encoding;
      this.defaultEncodingValue = defaultEncoding;
    } else {
      throw ERR_UNKNOWN_ENCODING(defaultEncoding);
    }

    // Not an actual buffer we keep track of, but a measurement
    // of how much we're waiting to get pushed to some underlying
    // socket or file.
    this.length = 0;

    // When true all writes will be buffered until .uncork() call.
    this.corked = 0;

    // The callback that's passed to _write(chunk, cb).
    this.onwrite = (er?: Error | null) => onwrite(stream, er);

    // The amount that is being written when _write is called.
    this.writelen = 0;

    resetBuffer(this);

    // Number of pending user-supplied write callbacks
    // this must be 0 before 'finish' can be emitted.
    this.pendingcb = 0;
  }

  getBuffer(): (WriteReq | null)[] {
    return (this.state & kBuffered) === 0 ? [] : this.buffered.slice(this.bufferedIndex);
  }

  get bufferedRequestCount(): number {
    return (this.state & kBuffered) === 0 ? 0 : (this.bufferedValue as (WriteReq | null)[]).length - this.bufferedIndex;
  }

  // WritableState.prototype[kOnConstructed]
  onConstructed(stream: Stream): void {
    if ((this.state & kWriting) === 0) {
      clearBuffer(stream, this);
    }

    if ((this.state & kEnding) !== 0) {
      finishMaybe(stream, this);
    }
  }
}

function resetBuffer(state: WritableState): void {
  state.bufferedValue = null;
  state.bufferedIndex = 0;
  state.state |= kAllBuffers | kAllNoop;
  state.state &= ~kBuffered;
}

export class Writable extends Stream {
  constructor(options?: DuplexOptions) {
    super(options);
    initWritable(this, options);
  }

  // tsn: the original Writable[SymbolHasInstance] (making `duplex instanceof Writable` true) is not ported:
  //      tsn's instanceof follows class inheritance, and Duplex does not descend from Writable

  // Otherwise people can pipe Writable streams, which is just wrong.
  pipe<T extends Stream>(dest: T, options?: { end?: boolean }): T {
    errorOrDestroy(this, ERR_STREAM_CANNOT_PIPE());
    return dest;
  }

  write(chunk: unknown, encoding?: string | null, cb?: StreamCallback): boolean {
    return Writable_prototype_write(this, chunk, encoding, cb);
  }

  cork(): void {
    Writable_prototype_cork(this);
  }

  uncork(): void {
    Writable_prototype_uncork(this);
  }

  setDefaultEncoding(encoding: string): Writable {
    Writable_prototype_setDefaultEncoding(this, encoding);
    return this;
  }

  end(chunk?: unknown, encoding?: string | null, cb?: StreamCallback): Writable {
    Writable_prototype_end(this, chunk, encoding, cb);
    return this;
  }

  destroy(err?: Error | null, cb?: StreamCallback): Writable {
    Writable_prototype_destroy(this, err, cb);
    return this;
  }

  // Writable.prototype._undestroy = destroyImpl.undestroy;
  _undestroy(): void {
    undestroy(this);
  }

  get closed(): boolean {
    return this._writableState ? (this._writableState.state & kClosed) !== 0 : false;
  }

  get destroyed(): boolean {
    return this._writableState ? (this._writableState.state & kDestroyed) !== 0 : false;
  }
  set destroyed(value: boolean) {
    // Backward compatibility, the user is explicitly managing destroyed.
    if (!this._writableState) return;

    if (value) this._writableState.state |= kDestroyed;
    else this._writableState.state &= ~kDestroyed;
  }

  get writable(): boolean { return Writable_writable_get(this); }
  set writable(val: boolean) { Writable_writable_set(this, val); }
  get writableFinished(): boolean { return Writable_writableFinished_get(this); }
  get writableObjectMode(): boolean { return Writable_writableObjectMode_get(this); }
  get writableBuffer(): (WriteReq | null)[] { return Writable_writableBuffer_get(this); }
  get writableEnded(): boolean { return Writable_writableEnded_get(this); }
  get writableNeedDrain(): boolean { return Writable_writableNeedDrain_get(this); }
  get writableHighWaterMark(): number { return Writable_writableHighWaterMark_get(this); }
  get writableCorked(): number { return Writable_writableCorked_get(this); }
  get writableLength(): number { return Writable_writableLength_get(this); }
  get errored(): Error | null {
    const state = this._writableState;
    return state ? state.errored : null;
  }
  get writableAborted(): boolean { return Writable_writableAborted_get(this); }

  // Duck-typing checks (see the utils.js section)
  __hasWrite(): boolean { return true; }
  __writableProp(): boolean | null { return this.writable; }
  __closedProp(): boolean | null { return this.closed; }
  __write(chunk: unknown): boolean { return this.write(chunk); }
  __writableNeedDrain(): boolean { return this.writableNeedDrain; }

  static fromWeb(writableStream: unknown, options?: unknown): Writable {
    return webAdapters("stream.Writable.fromWeb").writableFromWeb(writableStream, options);
  }
  static toWeb(streamWritable: unknown): unknown {
    return webAdapters("stream.Writable.toWeb").writableToWeb(streamWritable);
  }
  // tsn: [SymbolAsyncDispose] and [EE.captureRejectionSymbol] are not ported
}

function initStream(stream: Stream): void {
  stream._readableState = null;
  stream._writableState = null;
  stream.__isDestroyedMark = false;
  stream._isStdio = false;
  stream.__kDestroy = null;
  stream.__kConstruct = null;
}

function initWritable(stream: Writable, options?: DuplexOptions): void {
  __streamEventSlots(stream, kWritableSlots);

  stream._writableState = new WritableState(options, stream, false);

  if (options) {
    if (typeof options.write === "function")
      stream._write = options.write;

    if (typeof options.writev === "function")
      stream._writev = options.writev;

    if (typeof options.destroy === "function")
      stream._destroy = options.destroy;

    if (typeof options.final === "function")
      stream._final = options.final;

    if (typeof options.construct === "function")
      stream._construct = options.construct;

    if (options.signal)
      __addAbortSignal(options.signal, stream);
  }

  if (userMethod(stream, "Stream", "_construct")) {
    construct(stream, () => {
      (stream._writableState as WritableState).onConstructed(stream);
    });
  }
}

// Node's Writable is also a function. Older constructor functions (e.g.
// follow-redirects) inherit its prototype and initialize an existing receiver.
declare function __tsn2_class_call_factory(c: unknown, f: unknown): void;
function callWritable(this: unknown, options?: DuplexOptions): Writable | void {
  if (!(this instanceof Writable)) return new Writable(options);
  (EventEmitter as unknown as { call(t: unknown, o: unknown): void }).call(this, options);
  initStream(this);
  initWritable(this, options);
}
__tsn2_class_call_factory(Writable, callWritable);

function _write(stream: Stream, chunk: unknown, encoding: string | null | undefined, cb: WriteCb | undefined): boolean | Error {
  const state = stream._writableState as WritableState;

  if (cb == null || typeof cb !== "function") {
    cb = null;
  }

  if (chunk === null) {
    throw ERR_STREAM_NULL_VALUES();
  }

  if ((state.state & kObjectMode) === 0) {
    if (!encoding) {
      encoding = (state.state & kWDefaultUTF8Encoding) !== 0 ? "utf8" : state.defaultEncoding;
    } else if (encoding !== "buffer" && !bufferIsEncoding(encoding)) {
      throw ERR_UNKNOWN_ENCODING(encoding);
    }

    if (typeof chunk === "string") {
      if (encoding === "buffer") {
        throw ERR_UNKNOWN_ENCODING(encoding);
      }
      if ((state.state & kDecodeStrings) !== 0) {
        chunk = Buffer.from(chunk, encoding as BufferEncoding);
        encoding = "buffer";
      }
    } else if (chunk instanceof Buffer) {
      encoding = "buffer";
    } else if (isArrayBufferView(chunk)) {
      chunk = uint8ArrayToBuffer(chunk);
      encoding = "buffer";
    } else {
      throw ERR_INVALID_ARG_TYPE(
        "chunk", ["string", "Buffer", "TypedArray", "DataView"], chunk);
    }
  }

  let err: Error | undefined;
  if ((state.state & kEnding) !== 0) {
    err = ERR_STREAM_WRITE_AFTER_END();
  } else if ((state.state & kDestroyed) !== 0) {
    err = ERR_STREAM_DESTROYED("write");
  }

  if (err) {
    if (cb !== null) process.nextTick(cb, err);
    errorOrDestroy(stream, err, true);
    return err;
  }

  state.pendingcb++;
  return writeOrBuffer(stream, state, chunk, encoding ?? "", cb);
}

function Writable_prototype_write(self: Stream, chunk: unknown, encoding: string | null | undefined, cb: StreamCallback | undefined): boolean {
  if (encoding != null && typeof encoding === "function") {
    cb = encoding as unknown as StreamCallback;
    encoding = null;
  }
  return _write(self, chunk, encoding, cb) === true;
}

function Writable_prototype_cork(self: Stream): void {
  const state = self._writableState as WritableState;

  state.state |= kCorked;
  state.corked++;
}

function Writable_prototype_uncork(self: Stream): void {
  const state = self._writableState as WritableState;

  if (state.corked) {
    state.corked--;

    if (!state.corked) {
      state.state &= ~kCorked;
    }

    if ((state.state & kWriting) === 0)
      clearBuffer(self, state);
  }
}

function Writable_prototype_setDefaultEncoding(self: Stream, encoding: string): void {
  // node::ParseEncoding() requires lower case.
  if (typeof encoding === "string")
    encoding = encoding.toLowerCase();
  if (!bufferIsEncoding(encoding))
    throw ERR_UNKNOWN_ENCODING(encoding);
  (self._writableState as WritableState).defaultEncoding = encoding;
}

// If we're already writing something, then just put this
// in the queue, and wait our turn.  Otherwise, call _write
// If we return false, then we need a drain event, so set that flag.
function writeOrBuffer(stream: Stream, state: WritableState, chunk: unknown, encoding: string, callback: WriteCb): boolean {
  const len = (state.state & kObjectMode) !== 0 ? 1 : chunkLength(chunk);

  state.length += len;

  if ((state.state & (kWriting | kErrored | kCorked | kConstructed)) !== kConstructed) {
    if ((state.state & kBuffered) === 0) {
      state.state |= kBuffered;
      state.bufferedValue = [];
    }

    (state.bufferedValue as (WriteReq | null)[]).push(new WriteReq(chunk, encoding, callback));
    if ((state.state & kAllBuffers) !== 0 && encoding !== "buffer") {
      state.state &= ~kAllBuffers;
    }
    if ((state.state & kAllNoop) !== 0 && callback !== null) {
      state.state &= ~kAllNoop;
    }
  } else {
    state.writelen = len;
    if (callback !== null) {
      state.writecb = callback;
    }
    state.state |= kWriting | kWSync | kExpectWriteCb;
    stream._write(chunk, encoding, state.onwrite);
    state.state &= ~kWSync;
  }

  const ret = state.length < state.highWaterMark || state.length === 0;

  if (!ret) {
    state.state |= kNeedDrain;
  }

  // Return false if errored or destroyed in order to break
  // any synchronous while(stream.write(data)) loops.
  return ret && (state.state & (kDestroyed | kErrored)) === 0;
}

function doWrite(stream: Stream, state: WritableState, writev: boolean, len: number, chunk: unknown, chunks: WritevChunk[] | null, encoding: string, cb: WriteCb): void {
  // tsn: with writev the original passes the array as chunk; here the array is a separate parameter, chunks
  state.writelen = len;
  if (cb !== null) {
    state.writecb = cb;
  }
  state.state |= kWriting | kWSync | kExpectWriteCb;
  if ((state.state & kDestroyed) !== 0)
    state.onwrite(ERR_STREAM_DESTROYED("write"));
  else if (writev)
    stream._writev(chunks as WritevChunk[], state.onwrite);
  else
    stream._write(chunk, encoding, state.onwrite);
  state.state &= ~kWSync;
}

function onwriteError(stream: Stream, state: WritableState, er: Error, cb: WriteCb): void {
  --state.pendingcb;

  callCb(cb, er);
  // Ensure callbacks are invoked even when autoDestroy is
  // not enabled. Passing `er` here doesn't make sense since
  // it's related to one specific write, not to the buffered
  // writes.
  errorBuffer(state);
  // This can emit error, but error must always follow cb.
  errorOrDestroy(stream, er);
}

function onwrite(stream: Stream, er?: Error | null): void {
  const state = stream._writableState as WritableState;

  if ((state.state & kExpectWriteCb) === 0) {
    errorOrDestroy(stream, ERR_MULTIPLE_CALLBACK());
    return;
  }

  const sync = (state.state & kWSync) !== 0;
  const cb = (state.state & kWriteCb) !== 0 ? state.writeCbValue : null;

  state.writecb = null;
  state.state &= ~(kWriting | kExpectWriteCb);
  state.length -= state.writelen;
  state.writelen = 0;

  if (er) {
    // Avoid V8 leak, https://github.com/nodejs/node/pull/34103#issuecomment-652002364
    // tsn: the original's `er.stack;` is dropped

    if ((state.state & kErrored) === 0) {
      state.erroredValue = er;
      state.state |= kErrored;
    }

    // In case of duplex streams we need to notify the readable side of the
    // error.
    if (stream._readableState && !stream._readableState.errored) {
      stream._readableState.errored = er;
    }

    if (sync) {
      process.nextTick(onwriteError, stream, state, er, cb);
    } else {
      onwriteError(stream, state, er, cb);
    }
  } else {
    if ((state.state & kBuffered) !== 0) {
      clearBuffer(stream, state);
    }

    if (sync) {
      const needDrain = (state.state & kNeedDrain) !== 0 && state.length === 0;
      // tsn: the original reads `(state[kState] & kDestroyed !== 0)`: by operator precedence that is state & (kDestroyed !== 0),
      //      i.e. state & 1 (the kObjectMode bit). Written to have exactly the original's effect
      const needTick = needDrain || (state.state & (kDestroyed !== 0 ? 1 : 0)) !== 0 || cb !== null;

      // It is a common case that the callback passed to .write() is always
      // the same. In that case, we do not schedule a new nextTick(), but
      // rather just increase a counter, to improve performance and avoid
      // memory allocations.
      if (cb === null) {
        if ((state.state & kAfterWritePending) === 0 && needTick) {
          process.nextTick(afterWrite, stream, state, 1, cb);
          state.state |= kAfterWritePending;
        } else {
          state.pendingcb--;
          if ((state.state & kEnding) !== 0) {
            finishMaybe(stream, state, true);
          }
        }
      } else if ((state.state & kAfterWriteTickInfo) !== 0 &&
                 (state.afterWriteTickInfoValue as AfterWriteTickInfo).cb === cb) {
        (state.afterWriteTickInfoValue as AfterWriteTickInfo).count++;
      } else if (needTick) {
        state.afterWriteTickInfoValue = new AfterWriteTickInfo(1, cb, stream, state);
        process.nextTick(afterWriteTick, state.afterWriteTickInfoValue);
        state.state |= (kAfterWritePending | kAfterWriteTickInfo);
      } else {
        state.pendingcb--;
        if ((state.state & kEnding) !== 0) {
          finishMaybe(stream, state, true);
        }
      }
    } else {
      afterWrite(stream, state, 1, cb);
    }
  }
}

function afterWriteTick(info: AfterWriteTickInfo): void {
  const { stream, state, count, cb } = info;
  state.state &= ~kAfterWriteTickInfo;
  state.afterWriteTickInfoValue = null;
  return afterWrite(stream, state, count, cb);
}

function afterWrite(stream: Stream, state: WritableState, count: number, cb: WriteCb): void {
  state.state &= ~kAfterWritePending;

  const needDrain = (state.state & (kEnding | kNeedDrain | kDestroyed)) === kNeedDrain && state.length === 0;
  if (needDrain) {
    state.state &= ~kNeedDrain;
    stream.emit("drain");
  }

  while (count-- > 0) {
    state.pendingcb--;
    callCb(cb, null);
  }

  if ((state.state & kDestroyed) !== 0) {
    errorBuffer(state);
  }

  if ((state.state & kEnding) !== 0) {
    finishMaybe(stream, state, true);
  }
}

// If there's something in the buffer waiting, then invoke callbacks.
function errorBuffer(state: WritableState): void {
  if ((state.state & kWriting) !== 0) {
    return;
  }

  if ((state.state & kBuffered) !== 0) {
    for (let n = state.bufferedIndex; n < state.buffered.length; ++n) {
      const { chunk, callback } = (state.bufferedValue as (WriteReq | null)[])[n] as WriteReq;
      const len = (state.state & kObjectMode) !== 0 ? 1 : chunkLength(chunk);
      state.length -= len;
      callCb(callback, state.errored ?? ERR_STREAM_DESTROYED("write"));
    }
  }


  callFinishedCallbacks(state, state.errored ?? ERR_STREAM_DESTROYED("end"));

  resetBuffer(state);
}

// If there's something in the buffer waiting, then process it.
function clearBuffer(stream: Stream, state: WritableState): void {
  if ((state.state & (kDestroyed | kBufferProcessing | kCorked | kBuffered | kConstructed)) !==
      (kBuffered | kConstructed)) {
    return;
  }

  const objectMode = (state.state & kObjectMode) !== 0;
  const buffered = state.bufferedValue as (WriteReq | null)[];
  const bufferedIndex = state.bufferedIndex;
  const bufferedLength = buffered.length - bufferedIndex;

  if (!bufferedLength) {
    return;
  }

  let i = bufferedIndex;

  state.state |= kBufferProcessing;
  if (bufferedLength > 1 && userMethod(stream, "Stream", "_writev")) {
    state.pendingcb -= bufferedLength - 1;

    const callback: WriteCb = (state.state & kAllNoop) !== 0 ? null : (err?: Error | null) => {
      for (let n = i; n < buffered.length; ++n) {
        callCb((buffered[n] as WriteReq).callback, err);
      }
    };
    // Make a copy of `buffered` if it's going to be used by `callback` above,
    // since `doWrite` will mutate the array.
    // tsn: the original also sets chunks.allBuffers (a property on the array); not here
    // tsn: _writev gets new objects with only chunk / encoding (see WritevChunk)
    const chunks: WritevChunk[] = [];
    for (let n = i; n < buffered.length; ++n) {
      const b = buffered[n] as WriteReq;
      chunks.push({ chunk: b.chunk, encoding: b.encoding });
    }

    doWrite(stream, state, true, state.length, null, chunks, "", callback);

    resetBuffer(state);
  } else {
    do {
      const { chunk, encoding, callback } = buffered[i] as WriteReq;
      buffered[i++] = null;
      const len = objectMode ? 1 : chunkLength(chunk);
      doWrite(stream, state, false, len, chunk, null, encoding, callback);
    } while (i < buffered.length && (state.state & kWriting) === 0);

    if (i === buffered.length) {
      resetBuffer(state);
    } else if (i > 256) {
      buffered.splice(0, i);
      state.bufferedIndex = 0;
    } else {
      state.bufferedIndex = i;
    }
  }
  state.state &= ~kBufferProcessing;
}

// Writable.prototype._write (called by Stream's _write)
function Writable_prototype__write(self: Stream, chunk: unknown, encoding: string, cb: StreamCallback): void {
  if (userMethod(self, "Stream", "_writev")) {
    self._writev([{ chunk, encoding }], cb);
  } else {
    throw ERR_METHOD_NOT_IMPLEMENTED("_write()");
  }
}

// Writable.prototype._writev = null; (tsn: see the placeholder on Stream)

function Writable_prototype_end(self: Stream, chunk: unknown, encoding: string | null | undefined, cb: StreamCallback | undefined): void {
  const state = self._writableState as WritableState;

  if (typeof chunk === "function") {
    cb = chunk as StreamCallback;
    chunk = null;
    encoding = null;
  } else if (typeof encoding === "function") {
    cb = encoding as unknown as StreamCallback;
    encoding = null;
  }

  let err: Error | undefined;

  if (chunk != null) {
    const ret = _write(self, chunk, encoding, null);
    if (ret instanceof Error) {
      err = ret;
    }
  }

  // .end() fully uncorks.
  if ((state.state & kCorked) !== 0) {
    state.corked = 1;
    Writable_prototype_uncork(self);
  }

  if (err) {
    // Do nothing...
  } else if ((state.state & (kEnding | kErrored)) === 0) {
    // This is forgiving in terms of unnecessary calls to end() and can hide
    // logic errors. However, usually such errors are harmless and causing a
    // hard error can be disproportionately destructive. It is not always
    // trivial for the user to determine whether end() needs to be called
    // or not.

    state.state |= kEnding;
    finishMaybe(self, state, true);
    state.state |= kWEnded;
  } else if ((state.state & kFinished) !== 0) {
    err = ERR_STREAM_ALREADY_FINISHED("end");
  } else if ((state.state & kDestroyed) !== 0) {
    err = ERR_STREAM_DESTROYED("end");
  }

  if (typeof cb === "function") {
    if (err) {
      process.nextTick(cb, err);
    } else if ((state.state & kErrored) !== 0) {
      process.nextTick(cb, state.erroredValue);
    } else if ((state.state & kFinished) !== 0) {
      process.nextTick(cb, null);
    } else {
      state.state |= kOnFinished;
      state.onFinishedValue ??= [];
      state.onFinishedValue.push(cb);
    }
  }
}

function needFinish(state: WritableState): boolean {
  return (
    // State is ended && constructed but not destroyed, finished, writing, errorEmitted or closedEmitted
    (state.state & (
      kEnding |
          kDestroyed |
          kConstructed |
          kFinished |
          kWriting |
          kErrorEmitted |
          kCloseEmitted |
          kErrored |
          kBuffered
    )) === (kEnding | kConstructed) && state.length === 0);
}

function onFinish(stream: Stream, state: WritableState, err?: Error | null): void {
  if ((state.state & kPrefinished) !== 0) {
    errorOrDestroy(stream, err ?? ERR_MULTIPLE_CALLBACK());
    return;
  }
  state.pendingcb--;
  if (err) {
    callFinishedCallbacks(state, err);
    errorOrDestroy(stream, err, (state.state & kWSync) !== 0);
  } else if (needFinish(state)) {
    state.state |= kPrefinished;
    stream.emit("prefinish");
    // Backwards compat. Don't check state.sync here.
    // Some streams assume 'finish' will be emitted
    // asynchronously relative to _final callback.
    state.pendingcb++;
    process.nextTick(finish, stream, state);
  }
}

function prefinish(stream: Stream, state: WritableState): void {
  if ((state.state & (kPrefinished | kFinalCalled)) !== 0) {
    return;
  }

  if (userMethod(stream, "Stream", "_final") && (state.state & kDestroyed) === 0) {
    state.state |= kFinalCalled | kWSync;
    state.pendingcb++;

    try {
      stream._final((err?: Error | null) => onFinish(stream, state, err));
    } catch (err) {
      onFinish(stream, state, err as Error);
    }

    state.state &= ~kWSync;
  } else {
    state.state |= kFinalCalled | kPrefinished;
    stream.emit("prefinish");
  }
}

function finishMaybe(stream: Stream, state: WritableState, sync?: boolean): void {
  if (needFinish(state)) {
    prefinish(stream, state);
    if (state.pendingcb === 0) {
      if (sync) {
        state.pendingcb++;
        process.nextTick((stream: Stream, state: WritableState) => {
          if (needFinish(state)) {
            finish(stream, state);
          } else {
            state.pendingcb--;
          }
        }, stream, state);
      } else if (needFinish(state)) {
        state.pendingcb++;
        finish(stream, state);
      }
    }
  }
}

function finish(stream: Stream, state: WritableState): void {
  state.pendingcb--;
  state.state |= kFinished;

  callFinishedCallbacks(state, null);

  stream.emit("finish");

  if ((state.state & kAutoDestroy) !== 0) {
    // In case of duplex streams we need a way to detect
    // if the readable side is ready for autoDestroy as well.
    const rState = stream._readableState;
    const autoDestroy = !rState || (
      rState.autoDestroy &&
      // We don't expect the readable to ever 'end'
      // if readable is explicitly set to false.
      (rState.endEmitted || rState.readable === false)
    );
    if (autoDestroy) {
      stream.destroy();
    }
  }
}

function callFinishedCallbacks(state: WritableState, err: Error | null): void {
  if ((state.state & kOnFinished) === 0) {
    return;
  }

  const onfinishCallbacks = state.onFinishedValue as StreamCallback[];
  state.onFinishedValue = null;
  state.state &= ~kOnFinished;
  for (let i = 0; i < onfinishCallbacks.length; i++) {
    onfinishCallbacks[i](err);
  }
}

// The getters / setters of ObjectDefineProperties(Writable.prototype, {...}) (Duplex uses them too; the original copies the descriptors)
function Writable_writable_get(self: Stream): boolean {
  const w = self._writableState;
  // w.writable === false means that this is part of a Duplex stream
  // where the writable side was disabled upon construction.
  // Compat. The user might manually disable writable side through
  // deprecated setter.
  return !!w && w.writable !== false &&
    (w.state & (kEnding | kWEnded | kDestroyed | kErrored)) === 0;
}
function Writable_writable_set(self: Stream, val: boolean): void {
  // Backwards compatible.
  if (self._writableState) {
    self._writableState.writable = !!val;
  }
}
function Writable_writableFinished_get(self: Stream): boolean {
  const state = self._writableState;
  return state ? (state.state & kFinished) !== 0 : false;
}
function Writable_writableObjectMode_get(self: Stream): boolean {
  const state = self._writableState;
  return state ? (state.state & kObjectMode) !== 0 : false;
}
function Writable_writableBuffer_get(self: Stream): (WriteReq | null)[] {
  const state = self._writableState;
  return state ? state.getBuffer() : [];
}
function Writable_writableEnded_get(self: Stream): boolean {
  const state = self._writableState;
  return state ? (state.state & kEnding) !== 0 : false;
}
function Writable_writableNeedDrain_get(self: Stream): boolean {
  const state = self._writableState;
  return state ? (state.state & (kDestroyed | kEnding | kNeedDrain)) === kNeedDrain : false;
}
function Writable_writableHighWaterMark_get(self: Stream): number {
  const state = self._writableState as WritableState;
  return state.highWaterMark;
}
function Writable_writableCorked_get(self: Stream): number {
  const state = self._writableState;
  return state ? state.corked : 0;
}
function Writable_writableLength_get(self: Stream): number {
  const state = self._writableState as WritableState;
  return state.length;
}
function Writable_writableAborted_get(self: Stream): boolean {
  const state = self._writableState as WritableState;
  return (
    (state.state & (kHasWritable | kWritable)) !== kHasWritable &&
    (state.state & (kDestroyed | kErrored)) !== 0 &&
    (state.state & kFinished) === 0
  );
}

function Writable_prototype_destroy(self: Stream, err: Error | null | undefined, cb: StreamCallback | undefined): void {
  const state = self._writableState as WritableState;

  // Invoke pending callbacks.
  if ((state.state & (kBuffered | kOnFinished)) !== 0 && (state.state & kDestroyed) === 0) {
    process.nextTick(errorBuffer, state);
  }

  destroy(self, err, cb);
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/duplex.js
// ---------------------------------------------------------------------------------------------------------------
// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.

// a duplex stream is just a stream that is both readable and writable.
// Since JS doesn't have multiple prototype inheritance, this class
// prototypically inherits from Readable, and then parasitically from
// Writable.

// tsn: the original copies Writable.prototype's methods one by one onto Duplex.prototype (`Duplex.prototype[method] ||= Writable.prototype[method]`)
//      and copies the getters by descriptor; here they are written out in the class and call the same functions as the Writable section.
export class Duplex extends Readable {
  allowHalfOpen: boolean;

  constructor(options?: DuplexOptions) {
    super(options, true);
    __streamEventSlots(this, kDuplexSlots);

    this._readableState = new ReadableState(options, this, true);
    this._writableState = new WritableState(options, this, true);

    if (options) {
      this.allowHalfOpen = options.allowHalfOpen !== false;

      if (options.readable === false) {
        this._readableState.readable = false;
        this._readableState.ended = true;
        this._readableState.endEmitted = true;
      }

      if (options.writable === false) {
        this._writableState.writable = false;
        this._writableState.ending = true;
        this._writableState.ended = true;
        this._writableState.finished = true;
      }

      if (typeof options.read === "function")
        this._read = options.read;

      if (typeof options.write === "function")
        this._write = options.write;

      if (typeof options.writev === "function")
        this._writev = options.writev;

      if (typeof options.destroy === "function")
        this._destroy = options.destroy;

      if (typeof options.final === "function")
        this._final = options.final;

      if (typeof options.construct === "function")
        this._construct = options.construct;

      if (options.signal)
        __addAbortSignal(options.signal, this);
    } else {
      this.allowHalfOpen = true;
    }

    // Stream.call(this, options); (tsn: the super call above)

    if (userMethod(this, "Stream", "_construct")) {
      construct(this, () => {
        (this._readableState as ReadableState).onConstructed(this);
        (this._writableState as WritableState).onConstructed(this);
      });
    }
  }

  // Methods copied from Writable.prototype
  write(chunk: unknown, encoding?: string | null, cb?: StreamCallback): boolean {
    return Writable_prototype_write(this, chunk, encoding, cb);
  }
  cork(): void {
    Writable_prototype_cork(this);
  }
  uncork(): void {
    Writable_prototype_uncork(this);
  }
  setDefaultEncoding(encoding: string): Duplex {
    Writable_prototype_setDefaultEncoding(this, encoding);
    return this;
  }
  end(chunk?: unknown, encoding?: string | null, cb?: StreamCallback): Duplex {
    Writable_prototype_end(this, chunk, encoding, cb);
    return this;
  }

  // Duplex.prototype.destroy = Writable.prototype.destroy;
  destroy(err?: Error | null, cb?: StreamCallback): Duplex {
    Writable_prototype_destroy(this, err, cb);
    return this;
  }

  get writable(): boolean { return Writable_writable_get(this); }
  set writable(val: boolean) { Writable_writable_set(this, val); }
  get writableHighWaterMark(): number { return Writable_writableHighWaterMark_get(this); }
  get writableObjectMode(): boolean { return Writable_writableObjectMode_get(this); }
  get writableBuffer(): (WriteReq | null)[] { return Writable_writableBuffer_get(this); }
  get writableLength(): number { return Writable_writableLength_get(this); }
  get writableFinished(): boolean { return Writable_writableFinished_get(this); }
  get writableCorked(): number { return Writable_writableCorked_get(this); }
  get writableEnded(): boolean { return Writable_writableEnded_get(this); }
  get writableNeedDrain(): boolean { return Writable_writableNeedDrain_get(this); }
  get writableAborted(): boolean { return Writable_writableAborted_get(this); }

  get destroyed(): boolean {
    if (this._readableState === null ||
      this._writableState === null) {
      return false;
    }
    return this._readableState.destroyed && this._writableState.destroyed;
  }
  set destroyed(value: boolean) {
    if (this._readableState && this._writableState) {
      this._readableState.destroyed = value;
      this._writableState.destroyed = value;
    }
  }

  // Duck-typing checks (see the utils.js section)
  __hasWrite(): boolean { return true; }
  __writableProp(): boolean | null { return this.writable; }
  __write(chunk: unknown): boolean { return this.write(chunk); }
  __writableNeedDrain(): boolean { return this.writableNeedDrain; }
  __allowHalfOpen(): boolean | null { return this.allowHalfOpen; }

  static fromWeb(pair: unknown, options?: unknown): Duplex {
    return webAdapters("stream.Duplex.fromWeb").duplexFromWeb(pair, options);
  }
  static toWeb(duplex: unknown, options?: unknown): unknown {
    return webAdapters("stream.Duplex.toWeb").duplexToWeb(duplex, options);
  }
  // tsn: Duplex.from (duplexify) is not ported yet
  static from(body: unknown): Duplex {
    return __tsn2_unsupported("stream.Duplex.from");
  }
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/transform.js
// ---------------------------------------------------------------------------------------------------------------
// Copyright Joyent, Inc. and other Node contributors.
// (license notice as above)

// a transform stream is a readable/writable stream where you do
// something with the data.  Sometimes it's called a "filter",
// but that's not a great name for it, since that implies a thing where
// some bits pass through, and others are simply ignored.  (That would
// be a valid example of a transform, of course.)
//
// While the output is causally related to the input, it's not a
// necessarily symmetric or synchronous transformation.  For example,
// a zlib stream might take multiple plain-text writes(), and then
// emit a single compressed chunk some time in the future.
//
// Here's how this works:
//
// The Transform stream has all the aspects of the readable and writable
// stream classes.  When you write(chunk), that calls _write(chunk,cb)
// internally, and returns false if there's a lot of pending writes
// buffered up.  When you call read(), that calls _read(n) until
// there's enough pending readable data buffered up.
//
// In a transform stream, the written data is placed in a buffer.  When
// _read(n) is called, it transforms the queued up data, calling the
// buffered _write cb's as it consumes chunks.  If consuming a single
// written chunk would result in multiple output chunks, then the first
// outputted bit calls the readcb, and subsequent chunks just go into
// the read buffer, and will cause it to emit 'readable' if necessary.
//
// This way, back-pressure is actually determined by the reading side,
// since _read has to be called to start processing a new chunk.  However,
// a pathological inflate type of transform can cause excessive buffering
// here.  For example, imagine a stream where every byte of input is
// interpreted as an integer from 0-255, and then results in that many
// bytes of output.  Writing the 4 bytes {ff,ff,ff,ff} would result in
// 1kb of data being output.  In this case, you could write a very small
// amount of input, and end up with a very large amount of output.  In
// such a pathological inflating mechanism, there'd be no way to tell
// the system to stop doing the transform.  A single 4MB write could
// cause the system to run out of memory.
//
// However, even in such a pathological case, only a single written chunk
// would be consumed, and then the rest would wait (un-transformed) until
// the results of the previous transformed chunk were consumed.

export class Transform extends Duplex {
  // the original's this[kCallback]
  __kCallback: StreamCallback | null = null;

  constructor(options?: DuplexOptions) {
    const readableHighWaterMark = options ? getHighWaterMark(false, options, "readableHighWaterMark", true) : null;
    if (readableHighWaterMark === 0 && options) {
      // tsn: original options = { ...options, highWaterMark: null, readableHighWaterMark, writableHighWaterMark: options.writableHighWaterMark || 0 }
      options = copyDuplexOptions(options);
      options.highWaterMark = undefined;
      options.readableHighWaterMark = readableHighWaterMark;
      options.writableHighWaterMark = options.writableHighWaterMark || 0;
    }

    super(options);

    (this._readableState as ReadableState).sync = false;

    this.__kCallback = null;

    if (options) {
      if (typeof options.transform === "function")
        this._transform = options.transform;

      if (typeof options.flush === "function")
        this._flush = options.flush;
    }

    this.on("prefinish", (...a: unknown[]) => prefinishTransform(this));
  }

  // Transform.prototype._final = final;
  _final(cb: StreamCallback): void {
    final(this, cb);
  }

  _transform(chunk: unknown, encoding: string, callback: TransformCallback): void {
    throw ERR_METHOD_NOT_IMPLEMENTED("_transform()");
  }

  // tsn: Transform.prototype has no _flush in the original (`typeof this._flush === 'function'` asks whether the user gave one); here a placeholder, asked with __tsn_has_method
  _flush(callback: TransformCallback): void {}

  _write(chunk: unknown, encoding: string, callback: StreamCallback): void {
    const rState = this._readableState as ReadableState;
    const wState = this._writableState as WritableState;
    const length = rState.length;

    this._transform(chunk, encoding, (err?: Error | null, val?: unknown) => {
      if (err) {
        callback(err);
        return;
      }

      if (val != null) {
        this.push(val);
      }

      if (rState.ended) {
        process.nextTick(callback);
      } else if (
        wState.ended || // Backwards compat.
        length === rState.length || // Backwards compat.
        rState.length < rState.highWaterMark
      ) {
        callback();
      } else {
        this.__kCallback = callback;
      }
    });
  }

  _read(n: number): void {
    if (this.__kCallback) {
      const callback = this.__kCallback;
      this.__kCallback = null;
      callback();
    }
  }
}

function copyDuplexOptions(o: DuplexOptions): DuplexOptions {
  return {
    emitClose: o.emitClose, highWaterMark: o.highWaterMark, objectMode: o.objectMode, autoDestroy: o.autoDestroy, signal: o.signal,
    encoding: o.encoding, decodeStrings: o.decodeStrings, defaultEncoding: o.defaultEncoding, allowHalfOpen: o.allowHalfOpen,
    readableObjectMode: o.readableObjectMode, writableObjectMode: o.writableObjectMode, readableHighWaterMark: o.readableHighWaterMark,
    writableHighWaterMark: o.writableHighWaterMark, readable: o.readable, writable: o.writable, construct: o.construct, destroy: o.destroy,
    read: o.read, write: o.write, writev: o.writev, final: o.final, transform: o.transform, flush: o.flush,
  };
}

// tsn: original `function final(cb)` (`this` is the stream; installed as Transform.prototype._final and also called without cb from prefinish)
function final(self: Transform, cb: StreamCallback | undefined): void {
  if (userMethod(self, "Transform", "_flush") && !self.destroyed) {
    self._flush((er?: Error | null, data?: unknown) => {
      if (er) {
        if (cb) {
          cb(er);
        } else {
          self.destroy(er);
        }
        return;
      }

      if (data != null) {
        self.push(data);
      }
      self.push(null);
      if (cb) {
        cb();
      }
    });
  } else {
    self.push(null);
    if (cb) {
      cb();
    }
  }
}

function prefinishTransform(self: Transform): void {
  // tsn: original `if (this._final !== final)` (the user replaced _final)
  if (userMethod(self, "Transform", "_final")) {
    final(self, undefined);
  }
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/passthrough.js
// ---------------------------------------------------------------------------------------------------------------
// Copyright Joyent, Inc. and other Node contributors.
// (license notice as above)

// a passthrough stream.
// basically just the most minimal sort of Transform stream.
// Every written chunk gets output as-is.

export class PassThrough extends Transform {
  constructor(options?: DuplexOptions) {
    super(options);
  }

  _transform(chunk: unknown, encoding: string, cb: TransformCallback): void {
    cb(null, chunk);
  }
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/add-abort-signal.js
// ---------------------------------------------------------------------------------------------------------------

export function __addAbortSignal(signal: AbortSignal, stream: any): any {
  validateAbortSignal(signal, "signal");
  if (!isNodeStream(stream)) {
    throw ERR_INVALID_ARG_TYPE("stream", ["ReadableStream", "WritableStream", "Stream"], stream);
  }
  return addAbortSignalNoValidate(signal, stream);
}

function addAbortSignalNoValidate(signal: AbortSignal, stream: any): any {
  const onAbort = (): void => {
    const err = new StreamAbortError(undefined, (signal as any).reason);
    if (typeof stream.destroy === "function") stream.destroy(err);
    else destroyer(stream, err);
  };
  if (signal.aborted) {
    onAbort();
  } else {
    // tsn: original addAbortListener(signal, onAbort) plus __eos(stream, disposable[SymbolDispose]) (drops the listener when the stream ends)
    const listener = (): void => onAbort();
    signal.addEventListener("abort", listener, { once: true });
    __eos(stream, undefined, (err?: Error | null) => {
      signal.removeEventListener("abort", listener);
    });
  }
  return stream;
}

// ---------------------------------------------------------------------------------------------------------------
// internal/streams/pipeline.js
// ---------------------------------------------------------------------------------------------------------------
// Ported from https://github.com/mafintosh/pump with
// permission from the author, Mathias Buus (@mafintosh).

// tsn: the original `streams` is an array of arbitrary values (streams, iterables, functions) told apart by duck typing; here the
//      entry points (the forms of pipeline in lib/node/stream.ts) wrap each item in a PipeItem (stream / async iterable / transform function) and __pipelineImpl branches on its kind, branch for branch as in the original.
//      The original `ret` (what the previous stage produced) is a stream or an iterable; here a PipeVal.
//      Not supported yet: web streams (the isWebStream / isReadableStream / isTransformStream branches), a function as the first item
//      (stream({ signal })), a last item that is a function returning a Promise (the original collects its result in a PassThrough).
// tsn: an async generator field cannot be nullable (the compiler cannot convert AsyncGenerator | null yet), so an empty generator stands in for "none", told apart by kind / hasIter
async function* emptyGen(): AsyncGenerator<unknown> {}

export class PipeItem {
  // 0: stream; 1: async iterable (generator); 2: transform function (async generator function)
  kind: number;
  stream: any;
  iter: AsyncGenerator<unknown>;
  fn: ((source: AsyncGenerator<unknown>) => AsyncGenerator<unknown>) | null;
  constructor(kind: number, stream: any, iter: AsyncGenerator<unknown>, fn: ((source: AsyncGenerator<unknown>) => AsyncGenerator<unknown>) | null) {
    this.kind = kind;
    this.stream = stream;
    this.iter = iter;
    this.fn = fn;
  }
  static ofStream(s: any): PipeItem {
    return new PipeItem(0, s, emptyGen(), null);
  }
  static ofIter(g: AsyncGenerator<unknown>): PipeItem {
    return new PipeItem(1, null, g, null);
  }
  static ofFn(f: (source: AsyncGenerator<unknown>) => AsyncGenerator<unknown>): PipeItem {
    return new PipeItem(2, null, emptyGen(), f);
  }
}

class PipeVal {
  stream: any = null;
  hasIter: boolean = false;
  iter: AsyncGenerator<unknown> = emptyGen();
}

// What the original destroyer(stream, reading, writing) returns: { destroy, cleanup }
class PipeDestroyer {
  destroy: (err?: Error | null) => void;
  cleanup: () => void;
  constructor(destroy: (err?: Error | null) => void, cleanup: () => void) {
    this.destroy = destroy;
    this.cleanup = cleanup;
  }
}

function pipelineDestroyer(stream: any, reading: boolean, writing: boolean): PipeDestroyer {
  let finished = false;
  stream.on("close", (...a: unknown[]) => {
    finished = true;
  });

  const cleanup = __eos(stream, { readable: reading, writable: writing }, (err?: Error | null) => {
    finished = !err;
  });

  return new PipeDestroyer(
    (err?: Error | null) => {
      if (finished) return;
      finished = true;
      destroyer(stream, err || ERR_STREAM_DESTROYED("pipe"));
    },
    cleanup,
  );
}

function makeAsyncIterable(val: PipeVal): AsyncGenerator<unknown> {
  if (val.hasIter) {
    return val.iter;
  } else if (val.stream !== null && isReadableNodeStream(val.stream)) {
    // Legacy streams are not Iterable.
    return fromReadable(val.stream);
  }
  throw ERR_INVALID_ARG_TYPE(
    "val", ["Readable", "Iterable", "AsyncIterable"], val.stream);
}

async function* fromReadable(val: any): AsyncGenerator<unknown> {
  // v2: no for-await over iterators yet; the same loop by hand
  const it = typeof val[Symbol.asyncIterator] === "function"
    ? val[Symbol.asyncIterator]()
    : streamToAsyncIterator(val, undefined);
  for (;;) {
    const r = await it.next();
    if (r.done) return;
    yield r.value;
  }
}

async function pumpToNode(iterable: AsyncGenerator<unknown>, writable: any, finish: (err?: Error | null) => void, end: boolean): Promise<void> {
  let error: Error | null | undefined = undefined;
  let onresolve: (() => void) | null = null;
  let eosDone = false;

  const resume = (err?: Error | null): void => {
    if (err) {
      error = err;
    }

    if (onresolve) {
      const callback = onresolve;
      onresolve = null;
      callback();
    }
  };

  const onEos = (err?: Error | null): void => {
    eosDone = true;
    resume(err);
  };

  const wait = (): Promise<void> => new Promise<void>((resolve, reject) => {
    if (error) {
      reject(error);
    } else {
      onresolve = () => {
        if (error) {
          reject(error);
        } else {
          resolve();
        }
      };
    }
  });

  const onDrain = (...a: unknown[]): void => resume(); // tsn: original writable.on('drain', resume) (resume has the callback representation, so it is wrapped)
  writable.on("drain", onDrain);
  const cleanup = __eos(writable, { readable: false }, onEos);

  try {
    if (writable.writableNeedDrain) {
      await wait();
    }

    // v2: no for-await over iterators yet; the same loop by hand (an abrupt exit closes the iterator, as for-await does)
    for (;;) {
      const r = await iterable.next();
      if (r.done) break;
      try {
        if (!writable.write(r.value)) {
          await wait();
        }
      } catch (e) {
        if (typeof iterable.return === "function") await iterable.return(undefined);
        throw e;
      }
    }

    if (end) {
      writable.end();
      if (!eosDone) {
        await wait();
      } else if (error) {
        throw error;
      }
    }

    finish();
  } catch (err) {
    finish(error !== err ? aggregateTwoErrors(error, err as Error) : (err as Error));
  } finally {
    cleanup();
    removeListener(writable, "drain", onDrain);
  }
}

export function __pipelineImpl(streams: PipeItem[], callback: (err?: Error | null) => void, opts?: { signal?: AbortSignal; end?: boolean }): any {
  // tsn: original `if (streams.length === 1 && ArrayIsArray(streams[0]))` (a single array argument) is handled by the entry points

  if (streams.length < 2) {
    throw ERR_MISSING_ARGS("streams");
  }

  const outerSignal = opts?.signal;
  validateAbortSignal(outerSignal, "options.signal");

  // Need to cleanup event listeners if last stream is readable
  // https://github.com/nodejs/node/issues/35452
  const lastStreamCleanup: (() => void)[] = [];

  let error: Error | null | undefined = undefined;
  const value: unknown = undefined;
  const destroys: ((err?: Error | null) => void)[] = [];

  let finishCount = 0;
  let removeAbortListener: (() => void) | null = null;

  function finish(err?: Error | null): void {
    finishImpl(err, --finishCount === 0);
  }

  function finishOnlyHandleError(err?: Error | null): void {
    finishImpl(err, false);
  }

  function finishImpl(err: Error | null | undefined, final: boolean): void {
    if (err && (!error || errCode(error) === "ERR_STREAM_PREMATURE_CLOSE" || error.name === "AbortError")) {
      error = err;
    }

    if (!error && !final) {
      return;
    }

    while (destroys.length) {
      (destroys.shift() as (err?: Error | null) => void)(error);
    }

    if (removeAbortListener) {
      const fn = removeAbortListener;
      removeAbortListener = null;
      fn();
    }

    if (final) {
      if (!error) {
        lastStreamCleanup.forEach((fn) => fn());
      }
      const e = error;
      process.nextTick(() => callback(e)); // tsn: original process.nextTick(callback, error, value) (value only exists when the last item is a function)
    }
  }

  if (outerSignal && !outerSignal.aborted) {
    const onAbort = (): void => {
      finishOnlyHandleError(new StreamAbortError(undefined, (outerSignal as any).reason));
    };
    outerSignal.addEventListener("abort", onAbort, { once: true });
    removeAbortListener = () => outerSignal.removeEventListener("abort", onAbort);
  }

  let ret: PipeVal = new PipeVal();
  for (let i = 0; i < streams.length; i++) {
    const item = streams[i];
    const reading = i < streams.length - 1;
    const writing = i > 0;
    const next = i + 1 < streams.length ? streams[i + 1] : null;
    const end = reading || opts?.end !== false;
    const isLastStream = i === streams.length - 1;

    if (item.kind === 0) {
      const stream = item.stream;
      if (next !== null && next.kind === 0 && (isClosed(next.stream) || isDestroyed(next.stream))) {
        throw ERR_STREAM_UNABLE_TO_PIPE();
      }

      if (end) {
        const { destroy, cleanup } = pipelineDestroyer(stream, reading, writing);
        destroys.push(destroy);

        if (isReadable(stream) && isLastStream) {
          lastStreamCleanup.push(cleanup);
        }
      }

      // Catch stream errors that occur after pipe/pump has completed.
      function onError(...a: unknown[]): void {
        const err = a[0] as Error | null | undefined;
        if (
          err &&
          err.name !== "AbortError" &&
          errCode(err) !== "ERR_STREAM_PREMATURE_CLOSE"
        ) {
          finishOnlyHandleError(err);
        }
      }
      stream.on("error", onError);
      if (isReadable(stream) && isLastStream) {
        lastStreamCleanup.push(() => {
          removeListener(stream, "error", onError);
        });
      }
    }

    if (i === 0) {
      if (item.kind === 2) {
        // tsn: original ret = stream({ signal }) (first item is a function)
        __tsn2_unsupported("stream.pipeline with a function as the first item");
      } else if (item.kind === 1 || isReadableNodeStream(item.stream)) {
        ret = new PipeVal();
        ret.hasIter = item.kind === 1;
        ret.iter = item.iter;
        ret.stream = item.stream;
      } else {
        // ret = Duplex.from(stream);
        __tsn2_unsupported("stream.pipeline whose first item is not a readable stream (Duplex.from)");
      }
    } else if (item.kind === 2) {
      const it = makeAsyncIterable(ret);
      const fnRet = (item.fn as (source: AsyncGenerator<unknown>) => AsyncGenerator<unknown>)(it);
      ret = new PipeVal();
      ret.hasIter = true;
      ret.iter = fnRet;

      if (reading) {
        // isIterable(ret, true): guaranteed by the function's return type in tsn
      } else {
        // tsn: when the last item is a function the original collects its result (a Promise or an async iterable) in a PassThrough
        const pt = new PassThrough({
          objectMode: true,
        });
        finishCount++;
        pumpToNode(fnRet, pt, finish, end);

        ret = new PipeVal();
        ret.stream = pt;

        const { destroy, cleanup } = pipelineDestroyer(pt, false, true);
        destroys.push(destroy);
        if (isLastStream) {
          lastStreamCleanup.push(cleanup);
        }
      }
    } else if (item.kind === 0) {
      const stream = item.stream;
      if (ret.stream !== null && isReadableNodeStream(ret.stream)) {
        finishCount += 2;
        const cleanup = pipe(ret.stream, stream, finish, finishOnlyHandleError, end);
        if (isReadable(stream) && isLastStream) {
          lastStreamCleanup.push(cleanup);
        }
      } else if (ret.hasIter) {
        finishCount++;
        pumpToNode(ret.iter, stream, finish, end);
      } else {
        throw ERR_INVALID_ARG_TYPE(
          "val", ["Readable", "Iterable", "AsyncIterable", "ReadableStream", "TransformStream"], ret.stream);
      }
      ret = new PipeVal();
      ret.stream = stream;
    } else {
      // ret = Duplex.from(stream);
      __tsn2_unsupported("stream.pipeline with this item (Duplex.from)");
    }
  }

  if (outerSignal?.aborted) {
    finishOnlyHandleError(new StreamAbortError(undefined, (outerSignal as any).reason));
  }

  return ret.stream;
}

function pipe(src: any, dst: any, finish: (err?: Error | null) => void, finishOnlyHandleError: (err?: Error | null) => void, end: boolean): () => void {
  let ended = false;
  dst.on("close", (...a: unknown[]) => {
    if (!ended) {
      // Finish if the destination closes before the source has completed.
      finishOnlyHandleError(ERR_STREAM_PREMATURE_CLOSE());
    }
  });

  src.pipe(dst, { end: false }); // If end is true we already will have a listener to end dst.

  if (end) {
    // Compat. Before node v10.12.0 stdio used to throw an error so
    // pipe() did/does not end() stdio destinations.
    // Now they allow it but "secretly" don't close the underlying fd.

    function endFn(...a: unknown[]): void {
      ended = true;
      dst.end();
    }

    if (isReadableFinished(src)) { // End the destination if the source has already ended.
      process.nextTick(() => endFn());
    } else {
      src.once("end", endFn);
    }
  } else {
    finish();
  }

  __eos(src, { readable: true, writable: false }, (err?: Error | null) => {
    const rState = src._readableState;
    if (
      err &&
      errCode(err) === "ERR_STREAM_PREMATURE_CLOSE" &&
      (rState?.ended && !rState.errored && !rState.errorEmitted)
    ) {
      // Some readable streams will emit 'close' before 'end'. However, since
      // this is on the readable side 'end' should still be emitted if the
      // stream has been ended and no error emitted. This should be allowed in
      // favor of backwards compatibility. Since the stream is piped to a
      // destination this should not result in any observable difference.
      // We don't need to check if this is a writable premature close since
      // __eos will only fail with premature close on the reading side for
      // duplex streams.
      src.once("end", (...a: unknown[]) => finish());
      src.once("error", (...a: unknown[]) => finish(a[0] as Error));
    } else {
      finish(err);
    }
  });
  return __eos(dst, { readable: false, writable: true }, finish);
}

// lib/stream/promises.js's pipeline: the last argument may be an options object (the opts parameter here)
export function __pipelinePromise(streams: PipeItem[], opts?: { signal?: AbortSignal; end?: boolean }): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    __pipelineImpl(streams, (err?: Error | null) => {
      if (err) {
        reject(err);
      } else {
        resolve();
      }
    }, opts);
  });
}

// The small public helpers of lib/stream.js: a node stream, a web stream (the Symbol.for properties webstreams.ts
// defines), or any other object with a stream's properties
export function __streamIsReadable(stream: any): boolean | null {
  return isReadable(stream);
}
export function __streamIsErrored(stream: any): boolean {
  return isErrored(stream);
}
export function __streamIsDisturbed(stream: any): boolean {
  if (stream && stream[kIsDisturbed] != null) return !!stream[kIsDisturbed];
  return !!(stream && (stream.readableDidRead || stream.readableAborted));
}

