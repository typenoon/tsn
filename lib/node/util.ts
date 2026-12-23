// node:util for v2. format / inspect are the runtime's console formatting and inspector (w-v2lib's rt/tsn2_inspect.h);
// stripVTControlCharacters, styleText (options.stream included), getSystemErrorName / Message, toUSVString, deprecate,
// parseArgs, aborted and MIMEType / MIMEParams (internal/mime.ts) are ported from v1/Node.
// Not here yet (`v2: … not supported yet`): the inspect options this inspector lacks (maxArrayLength /
// maxStringLength other than the default, sorted, getters, numericSeparator, compact: true).
import { env, pid as processPid, emitWarning, getStdio, platform as processPlatform, argv as processArgv } from "./process.ts";
import { TextEncoder, TextDecoder } from "./internal/bytes.ts";
import { deepEq } from "./internal/deep.ts";
import * as typesNs from "./util/types.ts";
import { codedError, codedTypeError, codedRangeError, invalidArgType, invalidArgValue, invalidArgInstance, describeReceived } from "./internal/errors.ts";
import { validateFunction, validateBoolean, validateObject, validateString } from "./internal/validators.ts";
import { MIMEType, MIMEParams } from "./internal/mime.ts";
import { AbortSignal } from "./internal/event_target.ts";
import { parseEnv } from "./internal/dotenv.ts";
import { debounce, throttle } from "./internal/util_timing.ts";

// The bundled @types/node predates these exports. Preserve the
// callback's parameters and the value produced after promise assimilation.
interface TimedCall<Args extends unknown[], Result> {
  (...args: Args): Promise<Awaited<Result>>;
  readonly pending: Promise<Awaited<Result>> | null;
  readonly pendingCount: number;
  cancel(reason?: unknown): void;
  ref(): this;
  unref(): this;
}
interface DebouncedCall<Args extends unknown[], Result> extends TimedCall<Args, Result> {
  flush(): void;
}
interface ThrottledCall<Args extends unknown[], Result> extends TimedCall<Args, Result> {
  readonly activeCount: number;
  hasImmediateCapacity(): boolean;
}
declare module "util" {
  export function debounce<Args extends unknown[], Result>(
    fn: (...args: Args) => Result, wait: number,
    options?: { leading?: boolean; rejectOnCancel?: boolean; signal?: globalThis.AbortSignal },
  ): DebouncedCall<Args, Result>;
  export function throttle<Args extends unknown[], Result>(
    fn: (...args: Args) => Result, limit: number, interval: number,
    options?: { concurrency?: number; maxPending?: number; overflow?: "queue" | "drop"; strict?: boolean; signal?: globalThis.AbortSignal },
  ): ThrottledCall<Args, Result>;
}

declare function __tsn2_unsupported(what: string): never;
declare function __tsn2_fn_rename(f: unknown, name: string): void;
declare function __tsn2_inspect_opts(v: unknown, depth: number, showHidden: boolean, breakLength: number, compact: number, colors: boolean): string;
declare function __tsn2_inspect_call(v: unknown, options: unknown, depth: unknown, colors: unknown): string;
declare function __tsn2_set_inspect_fn(f: unknown): void;
declare function __tsn2_inspect_styles(): Record<string, unknown>;
declare function __tsn2_inspect_colors(): Record<string, unknown>;
declare function __tsn2_should_colorize(fd: number): boolean;
declare function __tsn2_format_colors(args: unknown[], options: unknown): string;
declare function __tsn2_format(args: unknown[]): string;
declare function __tsn2_errname(no: number): string;
declare function __tsn2_errmsg(no: number): string;
declare function __tsn2_emit_warning_text(text: string): void;

export function format(...args: unknown[]): string {
  return __tsn2_format(args);
}

export function formatWithOptions(inspectOptions: unknown, ...args: unknown[]): string {
  if (typeof inspectOptions !== "object" || inspectOptions === null) throw invalidArgType("inspectOptions", "object", inspectOptions);
  return __tsn2_format_colors(args, inspectOptions);
}

// Node's inspect(value, opts) (and the legacy inspect(value, showHidden, depth, colors)): option handling, custom
// inspectors ([inspect.custom]) and formatting are the runtime's (rt/tsn2_inspect.h)
export function inspect(value: unknown, options?: unknown, ...legacy: unknown[]): string {
  return __tsn2_inspect_call(value, options, legacy.length > 0 ? legacy[0] : undefined, legacy.length > 1 ? legacy[1] : undefined);
}
__tsn2_set_inspect_fn(inspect);
inspect.custom = Symbol.for("nodejs.util.inspect.custom");
// the tables the runtime's inspector stylizes with (the same objects: changing them changes console.log on a terminal)
inspect.styles = __tsn2_inspect_styles();
inspect.colors = __tsn2_inspect_colors();
inspect.defaultOptions = { showHidden: false, depth: 2, colors: false, customInspect: true, showProxy: false,
  maxArrayLength: 100, maxStringLength: 10000, breakLength: 128, compact: 3, sorted: false, getters: false, numericSeparator: false };

// ---- terminal control characters, colors ----
const ANSI = /(?:\u001B\][\s\S]*?(?:\u0007|\u001B\|\u009C))|[\u001B\u009B][[\]()#;?]*(?:\d{1,4}(?:[;:]\d{0,4})*)?[\dA-PR-TZcf-nq-uy=><~]/g;

export function stripVTControlCharacters(str: string): string {
  if (typeof str !== "string") throw invalidArgType("str", "string", str);
  return str.replace(ANSI, "");
}

// The style table is Node's own: util.inspect.colors, the [open, close] code pairs per name (with the aliases Node has too,
// which the runtime defines as non-enumerable own properties). styleText reads the names, the codes and the validation
// message from it, so they cannot drift from the inspector's.
const kEscape = "\u001b[";
const kEscapeEnd = "m";
// Codes for dim (2) and bold (1): these share close code 22
const kDimCode = 2;
const kBoldCode = 1;
// Close sequence for 24-bit foreground colors (reset to default foreground)
const kHexCloseSeq = kEscape + "39" + kEscapeEnd;

interface ColorStyle {
  openSeq: string;
  closeSeq: string;
  keepClose: boolean;
}

// Node's codesToStyle: dim and bold keep their close code in the text they wrap (a nested bold must not reset to plain)
function codesToStyle(codes: number[]): ColorStyle {
  const openNum = codes[0];
  return {
    openSeq: kEscape + String(openNum) + kEscapeEnd,
    closeSeq: kEscape + String(codes[1]) + kEscapeEnd,
    keepClose: openNum === kDimCode || openNum === kBoldCode,
  };
}

// Matches #RGB or #RRGGBB
const hexColorRegExp = /^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/;

// A hex color as its three RGB components (Node's hexToRgb: #RGB is expanded to #RRGGBB)
function hexToRgb(hex: string): number[] {
  const hexStr = hex.length === 4
    ? hex.charAt(1) + hex.charAt(1) + hex.charAt(2) + hex.charAt(2) + hex.charAt(3) + hex.charAt(3)
    : hex.slice(1);
  const rgb: number[] = [];
  for (let i = 0; i < 6; i += 2) rgb.push(parseInt(hexStr.slice(i, i + 2), 16));
  return rgb;
}

// Node's replaceCloseCode: a close code inside the text would end the style early, so every occurrence is replaced by the
// open code again (dim and bold keep the close code they share with the other one).
function replaceCloseCode(str: string, closeSeq: string, openSeq: string, keepClose: boolean): string {
  const closeLen = closeSeq.length;
  let index = str.indexOf(closeSeq);
  if (index === -1) return str;
  let result = "";
  let lastIndex = 0;
  const replacement = keepClose ? closeSeq + openSeq : openSeq;
  while (index !== -1) {
    const afterClose = index + closeLen;
    if (afterClose < str.length) {
      result += str.slice(lastIndex, index) + replacement;
      lastIndex = afterClose;
    } else {
      break;
    }
    index = str.indexOf(closeSeq, lastIndex);
  }
  return result + str.slice(lastIndex);
}

// Node's internal/streams/utils.js predicates, by duck typing (exactly the tests Node makes: they are copied here because
// Node keeps them in its small internal/streams/utils.js, while this lib's streams implementation is one big module)
function isNodeStream(obj: any): boolean {
  return !!(obj && (obj._readableState || obj._writableState ||
    (typeof obj.write === "function" && typeof obj.on === "function") ||
    (typeof obj.pipe === "function" && typeof obj.on === "function")));
}
function isReadableStream(obj: any): boolean {
  return !!(obj && !isNodeStream(obj) && typeof obj.pipeThrough === "function" &&
    typeof obj.getReader === "function" && typeof obj.cancel === "function");
}
function isWritableStream(obj: any): boolean {
  return !!(obj && !isNodeStream(obj) && typeof obj.getWriter === "function" && typeof obj.abort === "function");
}

// Node's shouldColorize(stream) (internal/util/colors.js): FORCE_COLOR decides alone, through getColorDepth() (which is the
// runtime's colorization decision for a descriptor, __tsn2_should_colorize); otherwise the stream's isTTY decides, and its
// own getColorDepth when it has one.
function shouldColorize(stream: any): boolean {
  if (env.FORCE_COLOR !== undefined) return __tsn2_should_colorize(1);
  return !!(stream && stream.isTTY && (typeof stream.getColorDepth === "function" ? stream.getColorDepth() > 2 : true));
}

// util.styleText(format, text[, options]): the text wrapped in the ANSI sequences of `format` (a name, several names, a
// hex color, or "none"), or the text as it is when the stream it would be written to is not a color terminal.
// options.validateStream: false skips that check; options.stream names the stream (process.stdout by default).
export function styleText(format: string | string[], text: string, options?: { validateStream?: boolean; stream?: unknown }): string {
  const opts: any = options;
  let validateStream = true;
  if (opts !== undefined && opts !== null && opts.validateStream !== undefined && opts.validateStream !== null) {
    validateStream = opts.validateStream;
  }
  validateString(text, "text");
  if (options !== undefined) validateObject(options, "options");
  validateBoolean(validateStream, "options.validateStream");

  let skipColorize = false;
  if (validateStream) {
    const given: any = opts === undefined || opts === null ? undefined : opts.stream;
    const chosen: boolean = given !== undefined && given !== null;
    const stream: any = chosen ? given : getStdio(1);   // process.stdout: a stream of this program's own in Node
    if (chosen && !isReadableStream(stream) && !isWritableStream(stream) && !isNodeStream(stream)) {
      throw codedTypeError("ERR_INVALID_ARG_TYPE",
        'The "stream" argument must be an instance of ReadableStream, WritableStream, or Stream. ' + describeReceived(stream));
    }
    skipColorize = !shouldColorize(stream);
  }

  const colorsTable: any = inspect.colors;
  const formatArray: unknown[] = Array.isArray(format) ? (format as unknown[]) : [format];
  let openCodes = "";
  let closeCodes = "";
  let processedText = text;

  for (const key of formatArray) {
    if (key === "none") continue;

    if (typeof key === "string" && key.charCodeAt(0) === 35 /* # */) {
      if (!hexColorRegExp.test(key)) {
        throw codedTypeError("ERR_INVALID_ARG_VALUE", "The argument 'format' must be a valid hex color (#RGB or #RRGGBB). Received " + inspect(key));
      }
      if (skipColorize) continue;
      const rgb = hexToRgb(key);
      const hexOpenSeq = kEscape + "38;2;" + String(rgb[0]) + ";" + String(rgb[1]) + ";" + String(rgb[2]) + kEscapeEnd;
      openCodes += hexOpenSeq;
      closeCodes = kHexCloseSeq + closeCodes;
      processedText = replaceCloseCode(processedText, kHexCloseSeq, hexOpenSeq, false);
      continue;
    }

    const codes = colorsTable[key as any];
    if (!codes) {
      // Node's validateOneOf(key, 'format', ObjectGetOwnPropertyNames(inspect.colors)): ERR_INVALID_ARG_VALUE with the
      // names quoted, and the received value inspected (inspect is what Node's message uses)
      const allowed: string[] = [];
      for (const name of Object.getOwnPropertyNames(inspect.colors)) allowed.push("'" + name + "'");
      throw codedTypeError("ERR_INVALID_ARG_VALUE", "The argument 'format' must be one of: " + allowed.join(", ") + ". Received " + inspect(key));
    }
    const style = codesToStyle(codes as number[]);
    openCodes += style.openSeq;
    closeCodes = style.closeSeq + closeCodes;
    processedText = replaceCloseCode(processedText, style.closeSeq, style.openSeq, style.keepClose);
  }

  if (skipColorize) return text;

  return openCodes + processedText + closeCodes;
}

// ---- system errors, USV strings ----
function checkErrno(err: number): void {
  if (typeof err !== "number") throw invalidArgType("err", "number", err);
  if (!Number.isInteger(err) || err >= 0) {
    const shown = err === 0 && 1 / err < 0 ? "-0" : String(err);
    throw codedRangeError("ERR_OUT_OF_RANGE", 'The value of "err" is out of range. It must be a negative integer. Received ' + shown);
  }
}

export function getSystemErrorName(err: number): string {
  checkErrno(err);
  const name = __tsn2_errname(-err);
  return name === "UNKNOWN" ? "Unknown system error " + String(err) : name;
}

export function getSystemErrorMessage(err: number): string {
  checkErrno(err);
  const msg = __tsn2_errmsg(-err);
  return msg === "unknown error" ? "Unknown system error " + String(err) : msg;
}

// libuv's error table on Linux, in its order
export function getSystemErrorMap(): Map<number, [string, string]> {
  const m = new Map<number, [string, string]>();
  for (const [n, name, msg] of systemErrors()) m.set(n, [name, msg]);
  return m;
}
function systemErrors(): [number, string, string][] {
  if (processPlatform === "darwin") {
    return [
      [-7, "E2BIG", "argument list too long"], [-13, "EACCES", "permission denied"], [-48, "EADDRINUSE", "address already in use"],
      [-49, "EADDRNOTAVAIL", "address not available"], [-47, "EAFNOSUPPORT", "address family not supported"],
      [-35, "EAGAIN", "resource temporarily unavailable"], [-3000, "EAI_ADDRFAMILY", "address family not supported"],
      [-3001, "EAI_AGAIN", "temporary failure"], [-3002, "EAI_BADFLAGS", "bad ai_flags value"],
      [-3013, "EAI_BADHINTS", "invalid value for hints"], [-3003, "EAI_CANCELED", "request canceled"],
      [-3004, "EAI_FAIL", "permanent failure"], [-3005, "EAI_FAMILY", "ai_family not supported"],
      [-3006, "EAI_MEMORY", "out of memory"], [-3007, "EAI_NODATA", "no address"],
      [-3008, "EAI_NONAME", "unknown node or service"], [-3009, "EAI_OVERFLOW", "argument buffer overflow"],
      [-3014, "EAI_PROTOCOL", "resolved protocol is unknown"], [-3010, "EAI_SERVICE", "service not available for socket type"],
      [-3011, "EAI_SOCKTYPE", "socket type not supported"], [-37, "EALREADY", "connection already in progress"],
      [-9, "EBADF", "bad file descriptor"], [-16, "EBUSY", "resource busy or locked"], [-89, "ECANCELED", "operation canceled"],
      [-4080, "ECHARSET", "invalid Unicode character"], [-53, "ECONNABORTED", "software caused connection abort"],
      [-61, "ECONNREFUSED", "connection refused"], [-54, "ECONNRESET", "connection reset by peer"],
      [-39, "EDESTADDRREQ", "destination address required"], [-17, "EEXIST", "file already exists"],
      [-14, "EFAULT", "bad address in system call argument"], [-27, "EFBIG", "file too large"],
      [-65, "EHOSTUNREACH", "host is unreachable"], [-4, "EINTR", "interrupted system call"], [-22, "EINVAL", "invalid argument"],
      [-5, "EIO", "i/o error"], [-56, "EISCONN", "socket is already connected"],
      [-21, "EISDIR", "illegal operation on a directory"], [-62, "ELOOP", "too many symbolic links encountered"],
      [-24, "EMFILE", "too many open files"], [-40, "EMSGSIZE", "message too long"], [-63, "ENAMETOOLONG", "name too long"],
      [-50, "ENETDOWN", "network is down"], [-51, "ENETUNREACH", "network is unreachable"],
      [-23, "ENFILE", "file table overflow"], [-55, "ENOBUFS", "no buffer space available"], [-19, "ENODEV", "no such device"],
      [-2, "ENOENT", "no such file or directory"], [-12, "ENOMEM", "not enough memory"],
      [-4056, "ENONET", "machine is not on the network"], [-42, "ENOPROTOOPT", "protocol not available"],
      [-28, "ENOSPC", "no space left on device"], [-78, "ENOSYS", "function not implemented"],
      [-57, "ENOTCONN", "socket is not connected"], [-20, "ENOTDIR", "not a directory"],
      [-66, "ENOTEMPTY", "directory not empty"], [-38, "ENOTSOCK", "socket operation on non-socket"],
      [-45, "ENOTSUP", "operation not supported on socket"], [-84, "EOVERFLOW", "value too large for defined data type"],
      [-1, "EPERM", "operation not permitted"], [-32, "EPIPE", "broken pipe"], [-100, "EPROTO", "protocol error"],
      [-43, "EPROTONOSUPPORT", "protocol not supported"], [-41, "EPROTOTYPE", "protocol wrong type for socket"],
      [-34, "ERANGE", "result too large"], [-30, "EROFS", "read-only file system"],
      [-58, "ESHUTDOWN", "cannot send after transport endpoint shutdown"], [-29, "ESPIPE", "invalid seek"],
      [-3, "ESRCH", "no such process"], [-60, "ETIMEDOUT", "connection timed out"], [-26, "ETXTBSY", "text file is busy"],
      [-18, "EXDEV", "cross-device link not permitted"], [-4094, "UNKNOWN", "unknown error"], [-4095, "EOF", "end of file"],
      [-6, "ENXIO", "no such device or address"], [-31, "EMLINK", "too many links"], [-64, "EHOSTDOWN", "host is down"],
      [-4030, "EREMOTEIO", "remote I/O error"], [-25, "ENOTTY", "inappropriate ioctl for device"],
      [-79, "EFTYPE", "inappropriate file type or format"], [-92, "EILSEQ", "illegal byte sequence"],
      [-44, "ESOCKTNOSUPPORT", "socket type not supported"], [-96, "ENODATA", "no data available"],
      [-4023, "EUNATCH", "protocol driver not attached"], [-8, "ENOEXEC", "exec format error"],
    ];
  }
  return [
    [-7, "E2BIG", "argument list too long"], [-13, "EACCES", "permission denied"], [-98, "EADDRINUSE", "address already in use"],
    [-99, "EADDRNOTAVAIL", "address not available"], [-97, "EAFNOSUPPORT", "address family not supported"],
    [-11, "EAGAIN", "resource temporarily unavailable"], [-3000, "EAI_ADDRFAMILY", "address family not supported"],
    [-3001, "EAI_AGAIN", "temporary failure"], [-3002, "EAI_BADFLAGS", "bad ai_flags value"],
    [-3013, "EAI_BADHINTS", "invalid value for hints"], [-3003, "EAI_CANCELED", "request canceled"],
    [-3004, "EAI_FAIL", "permanent failure"], [-3005, "EAI_FAMILY", "ai_family not supported"],
    [-3006, "EAI_MEMORY", "out of memory"], [-3007, "EAI_NODATA", "no address"],
    [-3008, "EAI_NONAME", "unknown node or service"], [-3009, "EAI_OVERFLOW", "argument buffer overflow"],
    [-3014, "EAI_PROTOCOL", "resolved protocol is unknown"], [-3010, "EAI_SERVICE", "service not available for socket type"],
    [-3011, "EAI_SOCKTYPE", "socket type not supported"], [-114, "EALREADY", "connection already in progress"],
    [-9, "EBADF", "bad file descriptor"], [-16, "EBUSY", "resource busy or locked"], [-125, "ECANCELED", "operation canceled"],
    [-4080, "ECHARSET", "invalid Unicode character"], [-103, "ECONNABORTED", "software caused connection abort"],
    [-111, "ECONNREFUSED", "connection refused"], [-104, "ECONNRESET", "connection reset by peer"],
    [-89, "EDESTADDRREQ", "destination address required"], [-17, "EEXIST", "file already exists"],
    [-14, "EFAULT", "bad address in system call argument"], [-27, "EFBIG", "file too large"],
    [-113, "EHOSTUNREACH", "host is unreachable"], [-4, "EINTR", "interrupted system call"], [-22, "EINVAL", "invalid argument"],
    [-5, "EIO", "i/o error"], [-106, "EISCONN", "socket is already connected"],
    [-21, "EISDIR", "illegal operation on a directory"], [-40, "ELOOP", "too many symbolic links encountered"],
    [-24, "EMFILE", "too many open files"], [-90, "EMSGSIZE", "message too long"], [-36, "ENAMETOOLONG", "name too long"],
    [-100, "ENETDOWN", "network is down"], [-101, "ENETUNREACH", "network is unreachable"],
    [-23, "ENFILE", "file table overflow"], [-105, "ENOBUFS", "no buffer space available"], [-19, "ENODEV", "no such device"],
    [-2, "ENOENT", "no such file or directory"], [-12, "ENOMEM", "not enough memory"],
    [-64, "ENONET", "machine is not on the network"], [-92, "ENOPROTOOPT", "protocol not available"],
    [-28, "ENOSPC", "no space left on device"], [-38, "ENOSYS", "function not implemented"],
    [-107, "ENOTCONN", "socket is not connected"], [-20, "ENOTDIR", "not a directory"],
    [-39, "ENOTEMPTY", "directory not empty"], [-88, "ENOTSOCK", "socket operation on non-socket"],
    [-95, "ENOTSUP", "operation not supported on socket"], [-75, "EOVERFLOW", "value too large for defined data type"],
    [-1, "EPERM", "operation not permitted"], [-32, "EPIPE", "broken pipe"], [-71, "EPROTO", "protocol error"],
    [-93, "EPROTONOSUPPORT", "protocol not supported"], [-91, "EPROTOTYPE", "protocol wrong type for socket"],
    [-34, "ERANGE", "result too large"], [-30, "EROFS", "read-only file system"],
    [-108, "ESHUTDOWN", "cannot send after transport endpoint shutdown"], [-29, "ESPIPE", "invalid seek"],
    [-3, "ESRCH", "no such process"], [-110, "ETIMEDOUT", "connection timed out"], [-26, "ETXTBSY", "text file is busy"],
    [-18, "EXDEV", "cross-device link not permitted"], [-4094, "UNKNOWN", "unknown error"], [-4095, "EOF", "end of file"],
    [-6, "ENXIO", "no such device or address"], [-31, "EMLINK", "too many links"], [-112, "EHOSTDOWN", "host is down"],
    [-121, "EREMOTEIO", "remote I/O error"], [-25, "ENOTTY", "inappropriate ioctl for device"],
    [-4028, "EFTYPE", "inappropriate file type or format"], [-84, "EILSEQ", "illegal byte sequence"],
    [-94, "ESOCKTNOSUPPORT", "socket type not supported"], [-61, "ENODATA", "no data available"],
    [-49, "EUNATCH", "protocol driver not attached"], [-8, "ENOEXEC", "exec format error"],
  ];
}

export function toUSVString(str: string): string {
  const s = String(str);
  let out = "";
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff) {
      const d = i + 1 < s.length ? s.charCodeAt(i + 1) : 0;
      if (d >= 0xdc00 && d <= 0xdfff) {
        out += s[i] + s[i + 1];
        i++;
        continue;
      }
      out += "�";
      continue;
    }
    out += c >= 0xdc00 && c <= 0xdfff ? "�" : s[i];
  }
  return out;
}

// ---- inherits, deprecate ----
export function inherits(ctor: unknown, superCtor: unknown): void {
  if (ctor === undefined || ctor === null) throw invalidArgType("ctor", "function", ctor);
  if (superCtor === undefined || superCtor === null) throw invalidArgType("superCtor", "function", superCtor);
  const proto = (superCtor as { prototype?: unknown }).prototype;
  if (proto === undefined) throw invalidArgType("superCtor.prototype", "object", proto);
  Object.defineProperty(ctor, "super_", { value: superCtor, writable: true, configurable: true });
  Object.setPrototypeOf((ctor as { prototype: object }).prototype, proto as object | null);
}

const warnedCodes: string[] = [];

export function deprecate<T extends Function>(fn: T, msg: string, code?: string): T {
  if (typeof fn !== "function") throw invalidArgType("fn", "function", fn);
  let warned = false;
  const wrapped = function (this: unknown, ...args: unknown[]): unknown {
    if (!warned && env.NODE_NO_DEPRECATION === undefined) {
      warned = true;
      if (code === undefined || warnedCodes.indexOf(code) === -1) {
        if (code !== undefined) warnedCodes.push(code);
        __tsn2_emit_warning_text((code !== undefined ? "[" + code + "] " : "") + "DeprecationWarning: " + msg);
      }
    }
    return (fn as unknown as (...a: unknown[]) => unknown).apply(this, args);
  };
  return wrapped as unknown as T;
}

// ---- debuglog (lib/internal/util/debuglog.js): a logger enabled by NODE_DEBUG (comma-separated sections, `*` wildcards,
// case-insensitive); enabled output goes to stderr as "SECTION pid: message" ----
// (Node reads NODE_DEBUG while starting up, before the program runs: here when this module loads)
function makeDebugTest(debugEnv: string | undefined): (s: string) => boolean {
  if (!debugEnv) return () => false;
  const pat = debugEnv.replace(/[|\\{}()[\]^$+?.]/g, "\\$&").replaceAll("*", ".*").replaceAll(",", "$|^");
  const re = new RegExp(`^${pat}$`, "i");
  return (str: string) => re.exec(str) !== null;
}
const testEnabled: (s: string) => boolean = makeDebugTest(env.NODE_DEBUG);
const debugImpls: Record<string, (...args: unknown[]) => void> = {};
function noop(...args: unknown[]): void {}
function debuglogImpl(enabled: boolean, set: string): (...args: unknown[]) => void {
  let impl = debugImpls[set];
  if (impl === undefined) {
    if (enabled) {
      if (set === "HTTP" || set === "HTTP2") {
        emitWarning("Setting the NODE_DEBUG environment variable to '" + set.toLowerCase() +
          "' can expose sensitive data (such as passwords, tokens and authentication headers) in the resulting log.");
      }
      impl = (...args: unknown[]): void => {
        // Node colors the message and the pid when stderr would be colorized (shouldColorize(process.stderr))
        const colors = __tsn2_should_colorize(2);
        // through process.stderr.write, as in Node (a program replacing it sees the line)
        getStdio(2).write(set + " " + __tsn2_inspect_opts(processPid, 2, false, 128, 3, colors) + ": " + __tsn2_format_colors(args, colors) + "\n");
      };
    } else {
      impl = noop;
    }
    debugImpls[set] = impl;
  }
  return impl;
}
export function debuglog(set: string, cb?: (fn: (...args: unknown[]) => void) => void): ((...args: unknown[]) => void) & { enabled: boolean } {
  let enabled = false;
  let inited = false;
  let section = set;
  function init(): void {
    if (inited) return;
    inited = true;
    section = String(set).toUpperCase();
    enabled = testEnabled(section);
  }
  let debug: ((...args: unknown[]) => void) | undefined = undefined;
  const logger = (...args: unknown[]): void => {
    if (debug === undefined) {
      init();
      debug = debuglogImpl(enabled, section);
      if (typeof cb === "function" && enabled) cb(debug);
    }
    debug(...args);
  };
  Object.defineProperty(logger, "enabled", {
    get(): boolean {
      init();
      return enabled;
    },
    configurable: true,
    enumerable: true,
  });
  return logger as ((...args: unknown[]) => void) & { enabled: boolean };
}
export const debug = debuglog;

// ---- promisify, callbackify (lib/internal/util.js, lib/util.js) ----
const kCustomPromisifiedSymbol = Symbol.for("nodejs.util.promisify.custom");
type AnyFn = (...a: unknown[]) => unknown;

// v2: Node copies all the original's own properties onto the result (ObjectDefineProperties), gives it the original's prototype
// and marks it as its own custom form; here it takes the original's name only
export function promisify(original: unknown): AnyFn {
  validateFunction(original, "original");
  const custom = (original as unknown as Record<symbol, unknown>)[kCustomPromisifiedSymbol];
  if (custom !== undefined) {
    validateFunction(custom, "util.promisify.custom");
    return custom as AnyFn;
  }
  const orig = original as AnyFn;
  function fn(this: unknown, ...args: unknown[]): Promise<unknown> {
    return new Promise((resolve, reject) => {
      args.push((err: unknown, ...values: unknown[]) => {
        if (err) {
          return reject(err);
        }
        resolve(values[0]);
      });
      orig.apply(this, args);
    });
  }
  __tsn2_fn_rename(fn, orig.name);
  return fn;
}
(promisify as unknown as Record<string, unknown>).custom = kCustomPromisifiedSymbol;

function callbackifyOnRejected(reason: unknown, cb: AnyFn): unknown {
  // `!reason` guard inspired by bluebird (Ref: https://goo.gl/t5IS6M).
  // Because `null` is a special error value in callbacks which means "no error
  // occurred", we error-wrap so the callback consumer can distinguish between
  // "the promise rejected with null" or "the promise fulfilled with undefined".
  if (!reason) {
    const err = codedError("ERR_FALSY_VALUE_REJECTION", "Promise was rejected with falsy value") as Error & { reason?: unknown };
    err.reason = reason;
    reason = err;
  }
  return cb(reason);
}

export function callbackify(original: unknown): AnyFn {
  validateFunction(original, "original");
  const orig = original as (...a: unknown[]) => Promise<unknown>;
  // We DO NOT return the promise as it gives the user a false sense that
  // the promise is actually somehow related to the callback's execution
  // and that the callback throwing will reject the promise.
  function callbackified(this: unknown, ...args: unknown[]): void {
    const maybeCb = args.pop();
    validateFunction(maybeCb, "last argument");
    const cb = (maybeCb as AnyFn).bind(this) as AnyFn;
    // In true node style we process the callback on `nextTick` with all the
    // implications (stack, `uncaughtException`, `async_hooks`)
    orig.apply(this, args).then(
      (ret: unknown) => process.nextTick(() => cb(null, ret)),
      (rej: unknown) => process.nextTick(() => callbackifyOnRejected(rej, cb)),
    );
  }
  __tsn2_fn_rename(callbackified, orig.name + "Callbackified");
  return callbackified;
}
// ---- util.aborted (Node's internal/abort_controller.js) ----
// Resolves when `signal` aborts (with the abort event, as Node's does), immediately when it already is aborted; a signal
// that is not an AbortSignal rejects with Node's webidl message, a resource that is not an object with the usual one.
export async function aborted(signal: AbortSignal, resource: object): Promise<unknown> {
  if (!(signal instanceof AbortSignal)) throw codedTypeError("ERR_INVALID_ARG_TYPE", "signal is not of type AbortSignal.");
  if (resource === null || typeof resource !== "object") throw invalidArgType("resource", "object", resource);
  // Node returns PromiseResolve() here: the extra adoption is what a caller sees in the microtask order
  if (signal.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    // the listener is a weak handler of `resource` in Node (kWeakHandler): it does not keep it alive
    signal.addEventListener("abort", resolve, { once: true });
  });
}

export function isDeepStrictEqual(a: unknown, b: unknown): boolean {
  return deepEq(a, b, true);
}
// ---- parseArgs (lib/internal/util/parse_args/parse_args.js) ----
export interface ParseArgsOptionConfig {
  type: "string" | "boolean";
  multiple?: boolean;
  short?: string;
  default?: string | boolean | string[] | boolean[];
}

export interface ParseArgsConfig {
  args?: string[];
  options?: Record<string, ParseArgsOptionConfig>;
  strict?: boolean;
  allowPositionals?: boolean;
  allowNegative?: boolean;
  tokens?: boolean;
}

export type ParseArgsToken =
  | { kind: "option"; name: string; rawName: string; index: number; value?: string; inlineValue?: boolean }
  | { kind: "positional"; index: number; value: string }
  | { kind: "option-terminator"; index: number };

export interface ParseArgsResult {
  values: Record<string, string | boolean | (string | boolean)[] | undefined>;
  positionals: string[];
  tokens?: ParseArgsToken[];
}

function optionDisplay(longOption: string, opt: ParseArgsOptionConfig | undefined): string {
  return opt !== undefined && opt.short !== undefined ? `-${opt.short}, --${longOption}` : `--${longOption}`;
}

function parseArgsStoreValue(
  values: Record<string, unknown>,
  longOption: string,
  value: string | boolean,
  multiple: boolean,
): void {
  if (multiple) {
    let arr = values[longOption] as unknown[] | undefined;
    if (!Array.isArray(arr)) {
      arr = [];
      values[longOption] = arr;
    }
    arr.push(value);
  } else {
    values[longOption] = value;
  }
}

export function parseArgs(config?: ParseArgsConfig): ParseArgsResult {
  let cfg: ParseArgsConfig;
  if (config === undefined) {
    cfg = {};
  } else {
    validateObject(config, "config");
    cfg = config;
  }

  let args: string[];
  if (cfg.args === undefined) {
    args = processArgv.slice(2);
  } else {
    if (!Array.isArray(cfg.args)) throw invalidArgInstance("args", "Array", cfg.args);
    args = cfg.args;
  }

  const strict = cfg.strict === undefined ? true : cfg.strict;
  validateBoolean(strict, "strict");

  const allowPositionals = cfg.allowPositionals === undefined ? !strict : cfg.allowPositionals;
  validateBoolean(allowPositionals, "allowPositionals");

  const returnTokens = cfg.tokens === undefined ? false : cfg.tokens;
  validateBoolean(returnTokens, "tokens");

  const allowNegative = cfg.allowNegative === undefined ? false : cfg.allowNegative;
  validateBoolean(allowNegative, "allowNegative");

  const options: Record<string, ParseArgsOptionConfig> = Object.create(null);
  const shortToLong: Record<string, string> = Object.create(null);
  const optionNames: string[] = [];

  if (cfg.options !== undefined) {
    validateObject(cfg.options, "options");
    const keys = Object.keys(cfg.options);
    for (let i = 0; i < keys.length; i++) {
      const longOption = keys[i];
      const opt = (cfg.options as Record<string, unknown>)[longOption];
      validateObject(opt, `options.${longOption}`);
      const o = opt as ParseArgsOptionConfig;
      if (o.type !== "string" && o.type !== "boolean") {
        throw codedTypeError(
          "ERR_INVALID_ARG_TYPE",
          `The "options.${longOption}.type" property must be ('string|boolean'). ${describeReceived(o.type)}`,
        );
      }
      if (o.short !== undefined) {
        if (typeof o.short !== "string") throw invalidArgType(`options.${longOption}.short`, "string", o.short);
        if (o.short.length !== 1) throw invalidArgValue(`options.${longOption}.short`, o.short, "must be a single character");
        shortToLong[o.short] = longOption;
      }
      if (o.multiple !== undefined) {
        validateBoolean(o.multiple, `options.${longOption}.multiple`);
      }
      if (o.default !== undefined) {
        if (o.multiple) {
          if (!Array.isArray(o.default)) {
            throw invalidArgInstance(`options.${longOption}.default`, "Array", o.default);
          }
          for (let j = 0; j < o.default.length; j++) {
            const elem = (o.default as unknown[])[j];
            if (typeof elem !== o.type) {
              throw invalidArgType(`options.${longOption}.default[${j}]`, o.type, elem);
            }
          }
        } else if (typeof o.default !== o.type) {
          throw invalidArgType(`options.${longOption}.default`, o.type, o.default);
        }
      }
      options[longOption] = o;
      optionNames.push(longOption);
    }
  }

  const values: Record<string, unknown> = Object.create(null);
  const positionals: string[] = [];
  const tokens: ParseArgsToken[] = [];

  const checkPositionalAllowed = (val: unknown): void => {
    if (!allowPositionals) {
      throw codedTypeError(
        "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL",
        `Unexpected argument '${String(val)}'. This command does not take positional arguments`,
      );
    }
  };

  for (let i = 0; i < args.length; i++) {
    const arg = args[i];

    // Non-string elements or non-option strings (including lone "-") are positionals
    if (typeof arg !== "string" || arg.length < 2 || arg.charCodeAt(0) !== 45) {
      checkPositionalAllowed(arg);
      positionals.push(arg);
      if (returnTokens) tokens.push({ kind: "positional", index: i, value: arg });
      continue;
    }

    // Option terminator "--"
    if (arg === "--") {
      if (returnTokens) tokens.push({ kind: "option-terminator", index: i });
      for (let j = i + 1; j < args.length; j++) {
        const rest = args[j];
        checkPositionalAllowed(rest);
        positionals.push(rest);
        if (returnTokens) tokens.push({ kind: "positional", index: j, value: rest });
      }
      break;
    }

    // Long option: "--..."
    if (arg.charCodeAt(1) === 45) {
      const eq = arg.indexOf("=");
      const hasInline = eq !== -1;
      const rawName = hasInline ? arg.slice(0, eq) : arg;
      const inlineVal = hasInline ? arg.slice(eq + 1) : undefined;
      let longOption = rawName.slice(2);
      let negated = false;

      if (allowNegative && longOption.startsWith("no-") && longOption.length > 3) {
        const posName = longOption.slice(3);
        const posOpt = options[posName];
        if ((posOpt !== undefined && posOpt.type === "boolean") || (!strict && posOpt === undefined)) {
          longOption = posName;
          negated = true;
        }
      }

      const opt = options[longOption];
      if (opt === undefined) {
        if (strict) {
          throw codedTypeError("ERR_PARSE_ARGS_UNKNOWN_OPTION", `Unknown option '${rawName}'`);
        }
        if (hasInline) {
          parseArgsStoreValue(values, longOption, inlineVal!, false);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: i, value: inlineVal, inlineValue: true });
        } else {
          parseArgsStoreValue(values, longOption, !negated, false);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: i });
        }
        continue;
      }

      const multiple = opt.multiple === true;
      if (opt.type === "boolean") {
        if (hasInline) {
          if (strict) {
            throw codedTypeError("ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${optionDisplay(longOption, opt)}' does not take an argument`);
          }
          parseArgsStoreValue(values, longOption, inlineVal!, multiple);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: i, value: inlineVal, inlineValue: true });
        } else {
          parseArgsStoreValue(values, longOption, !negated, multiple);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: i });
        }
      } else {
        // opt.type === "string"
        if (hasInline) {
          parseArgsStoreValue(values, longOption, inlineVal!, multiple);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: i, value: inlineVal, inlineValue: true });
        } else if (i + 1 < args.length) {
          const next = args[i + 1];
          if (strict && typeof next === "string" && next.length > 1 && next.charCodeAt(0) === 45) {
            throw codedTypeError(
              "ERR_PARSE_ARGS_INVALID_OPTION_VALUE",
              `Option '${rawName}' argument is ambiguous.\nDid you forget to specify the option argument for '${rawName}'?\nTo specify an option argument starting with a dash use '--${longOption}=-XYZ'.`,
            );
          }
          i++;
          parseArgsStoreValue(values, longOption, next, multiple);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: i - 1, value: next, inlineValue: false });
        } else {
          if (strict) {
            throw codedTypeError("ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${optionDisplay(longOption, opt)} <value>' argument missing`);
          }
          parseArgsStoreValue(values, longOption, true, multiple);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: i });
        }
      }
      continue;
    }

    // Short option or short-option cluster: "-x", "-xyz", "-fvalue"
    const idx = i;
    for (let k = 1; k < arg.length; k++) {
      const ch = arg.charAt(k);
      const rawName = "-" + ch;
      const longOption = shortToLong[ch];
      const opt = longOption !== undefined ? options[longOption] : undefined;

      if (opt === undefined) {
        if (strict) {
          throw codedTypeError("ERR_PARSE_ARGS_UNKNOWN_OPTION", `Unknown option '${rawName}'`);
        }
        parseArgsStoreValue(values, ch, true, false);
        if (returnTokens) tokens.push({ kind: "option", name: ch, rawName, index: idx });
        continue;
      }

      const multiple = opt.multiple === true;
      if (opt.type === "boolean") {
        parseArgsStoreValue(values, longOption, true, multiple);
        if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: idx });
      } else {
        // opt.type === "string"
        if (k + 1 < arg.length) {
          const val = arg.slice(k + 1);
          parseArgsStoreValue(values, longOption, val, multiple);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: idx, value: val, inlineValue: true });
          break;
        } else if (i + 1 < args.length) {
          const next = args[i + 1];
          if (strict && typeof next === "string" && next.length > 1 && next.charCodeAt(0) === 45) {
            throw codedTypeError(
              "ERR_PARSE_ARGS_INVALID_OPTION_VALUE",
              `Option '${rawName}' argument is ambiguous.\nDid you forget to specify the option argument for '${rawName}'?\nTo specify an option argument starting with a dash use '--${longOption}=-XYZ' or '${rawName}-XYZ'.`,
            );
          }
          i++;
          parseArgsStoreValue(values, longOption, next, multiple);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: idx, value: next, inlineValue: false });
          break;
        } else {
          if (strict) {
            throw codedTypeError("ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${optionDisplay(longOption, opt)} <value>' argument missing`);
          }
          parseArgsStoreValue(values, longOption, true, multiple);
          if (returnTokens) tokens.push({ kind: "option", name: longOption, rawName, index: idx });
          break;
        }
      }
    }
  }

  for (let i = 0; i < optionNames.length; i++) {
    const longOption = optionNames[i];
    const opt = options[longOption];
    if (opt.default !== undefined && values[longOption] === undefined) {
      values[longOption] = opt.default;
    }
  }

  const out: ParseArgsResult = {
    values: values as Record<string, string | boolean | (string | boolean)[] | undefined>,
    positionals,
  };
  if (returnTokens) out.tokens = tokens;
  return out;
}

export { TextEncoder, TextDecoder, MIMEType, MIMEParams, parseEnv, debounce, throttle };
export const types = typesNs;
export const isArray = deprecate((value: unknown) => Array.isArray(value),
  "The `util.isArray` API is deprecated. Please use `Array.isArray()` instead.", "DEP0044");

export default {
  get debounce() { return debounce; }, get throttle() { return throttle; },
  format: format, formatWithOptions: formatWithOptions, inspect: inspect, stripVTControlCharacters: stripVTControlCharacters,
  styleText: styleText, getSystemErrorName: getSystemErrorName, getSystemErrorMessage: getSystemErrorMessage, getSystemErrorMap: getSystemErrorMap,
  toUSVString: toUSVString, inherits: inherits, deprecate: deprecate, debuglog: debuglog, debug: debuglog, promisify: promisify, callbackify: callbackify,
  aborted: aborted, MIMEType: MIMEType, MIMEParams: MIMEParams,
  isArray: isArray, isDeepStrictEqual: isDeepStrictEqual, parseArgs: parseArgs, parseEnv: parseEnv, TextEncoder: TextEncoder, TextDecoder: TextDecoder, types: types,
};
