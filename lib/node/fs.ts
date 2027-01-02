// Node's fs module for v2: the synchronous API (the promise API is fs/promises.ts). Real Node signatures: one function per
// API, options and overloads decided from the values. Logic ported from v1's lib/node/fs.ts (checked against Node 24);
// system calls are rt/tsn2_node.h natives that throw Node's errors themselves (code / errno / syscall / path / dest).
import { AbortError, validateAbortSignal, invalidArgType, invalidArgValue, codedError, codedTypeError, describeReceived, outOfRange } from "./internal/errors.ts";
import { validateString, validateObject } from "./internal/validators.ts";
import { pathFromFileURL } from "./internal/file_url.ts";
import { Buffer, normalizeEncoding } from "./buffer.ts";
import { ArrayBuffer } from "./internal/bytes.ts";
import { resolve as pathResolve, dirname as pathDirname, join as pathJoin, basename as pathBasename, isAbsolute as pathIsAbsolute } from "./path.ts";
import { Minimatch, GLOBSTAR } from "./internal/glob.ts";

declare function __tsn2_fs_read_all(fd: number): ArrayBuffer;
declare function __tsn2_fs_async(file: string | number, flags: number, mode: number, bytes: Uint8Array | null | undefined, flush: boolean, callback: (err: unknown, result: any) => void): number;
declare function __tsn2_fs_cancel(token: number): void;
declare function __tsn2_fs_read_into(fd: number, view: unknown, offset: number, length: number, position: number): number;
declare function __tsn2_fs_write_from(fd: number, view: unknown, offset: number, length: number, position: number): number;
import promisesApi from "./fs/promises.ts";
import { EventEmitter, addAbortListener } from "./events.ts";
import { UnrefTimer } from "./internal/unref_timer.ts";

declare function __tsn2_fs_open(path: string, flags: number, mode: number): number;
declare function __tsn2_fs_close(fd: number): void;
declare function __tsn2_fs_fsync(fd: number): void;
declare function __tsn2_fs_fdatasync(fd: number): void;
declare function __tsn2_fs_ftruncate(fd: number, len: number): void;
declare function __tsn2_fs_fchmod(fd: number, mode: number): void;
declare function __tsn2_fs_fchown(fd: number, uid: number, gid: number): void;
declare function __tsn2_fs_read_text(fd: number): string;
declare function __tsn2_fs_write_str(fd: number, s: string, pos: number | null | undefined): number;
declare function __tsn2_fs_mkdir(path: string, mode: number): void;
declare function __tsn2_fs_mkdir_try(path: string, mode: number): number;
declare function __tsn2_fs_rmdir(path: string): void;
declare function __tsn2_fs_unlink(path: string): void;
declare function __tsn2_fs_rename(from: string, to: string): void;
declare function __tsn2_fs_access(path: string, mode: number): void;
declare function __tsn2_fs_access_ok(path: string, mode: number): boolean;
declare function __tsn2_fs_chmod(path: string, mode: number): void;
declare function __tsn2_fs_chown(path: string, uid: number, gid: number, follow: boolean): void;
declare function __tsn2_fs_symlink(target: string, path: string): void;
declare function __tsn2_fs_link(from: string, to: string): void;
declare function __tsn2_fs_readlink(path: string): string;
declare function __tsn2_fs_realpath(path: string): string;
declare function __tsn2_fs_mkdtemp(prefix: string): string;
declare function __tsn2_fs_readdir(path: string, types: boolean): (string | number)[];
declare function __tsn2_fs_stat(path: string, follow: boolean, throwMissing: boolean, big?: boolean): number[] | undefined;
declare function __tsn2_fs_fstat(fd: number, big?: boolean): number[];
declare function __tsn2_fs_utimes(path: string, atime: number, mtime: number, follow: boolean): void;
declare function __tsn2_fs_futimes(fd: number, atime: number, mtime: number): void;
declare function __tsn2_uv_throw(errno: number, syscall: string, path: string): never;
declare function __tsn2_err_code_header(e: Error, code: string): void;
declare function __tsn2_fs_copyfile(src: string, dest: string, mode: number): void;

// fs.promises: set here when fs/promises.ts ran first, else by fs/promises.ts (the two import each other; a program that
// imports node:fs/promises first evaluates fs.ts before fs/promises' module object exists)
export let promises = promisesApi;
export function __setPromises(api: typeof promisesApi): void {
  promises = api;
}

declare function __tsn2_uname(): string[];
const isDarwin = __tsn2_uname()[0] === "Darwin";
// tsn runs on POSIX hosts only (the win32 half of path is a reimplementation, not a native Windows runtime)
const isWindows = false;

// (fs.F_OK / R_OK / W_OK / X_OK are gone in Node 24: fs.constants only)
export const constants = {
  UV_FS_SYMLINK_DIR: 1, UV_FS_SYMLINK_JUNCTION: 2, O_RDONLY: 0, O_WRONLY: 1, O_RDWR: 2,
  UV_DIRENT_UNKNOWN: 0, UV_DIRENT_FILE: 1, UV_DIRENT_DIR: 2, UV_DIRENT_LINK: 3, UV_DIRENT_FIFO: 4, UV_DIRENT_SOCKET: 5, UV_DIRENT_CHAR: 6, UV_DIRENT_BLOCK: 7,
  EXTENSIONLESS_FORMAT_JAVASCRIPT: 0, EXTENSIONLESS_FORMAT_WASM: 1,
  S_IFMT: 61440, S_IFREG: 32768, S_IFDIR: 16384, S_IFCHR: 8192, S_IFBLK: 24576, S_IFIFO: 4096, S_IFLNK: 40960, S_IFSOCK: 49152,
  O_CREAT: isDarwin ? 512 : 64, O_EXCL: isDarwin ? 2048 : 128, UV_FS_O_FILEMAP: 0,
  O_NOCTTY: isDarwin ? 131072 : 256, O_TRUNC: isDarwin ? 1024 : 512, O_APPEND: isDarwin ? 8 : 1024,
  O_DIRECTORY: isDarwin ? 1048576 : 65536, O_NOATIME: isDarwin ? 0 : 262144,
  O_NOFOLLOW: isDarwin ? 256 : 131072, O_SYNC: isDarwin ? 128 : 1052672,
  O_DSYNC: isDarwin ? 4194304 : 4096, O_DIRECT: isDarwin ? 0 : 16384, O_NONBLOCK: isDarwin ? 4 : 2048,
  S_IRWXU: 448, S_IRUSR: 256, S_IWUSR: 128, S_IXUSR: 64, S_IRWXG: 56, S_IRGRP: 32, S_IWGRP: 16, S_IXGRP: 8, S_IRWXO: 7, S_IROTH: 4, S_IWOTH: 2, S_IXOTH: 1,
  F_OK: 0, R_OK: 4, W_OK: 2, X_OK: 1, UV_FS_COPYFILE_EXCL: 1, COPYFILE_EXCL: 1, UV_FS_COPYFILE_FICLONE: 2, COPYFILE_FICLONE: 2,
  UV_FS_COPYFILE_FICLONE_FORCE: 4, COPYFILE_FICLONE_FORCE: 4,
};

const ENOENT = 2;
const EEXIST = 17;
const ENOTDIR = 20;

type PathLike = string;

function noBytes(what: string): never {
  throw new Error(`v2: ${what} with Buffer data not supported yet`);
}

// ---- options ----
function encodingOf(options: unknown, def: string | null): string | null {
  if (options === undefined || options === null) return def;
  if (typeof options === "string") return options;
  if (typeof options === "object") {
    const e = (options as { encoding?: string | null }).encoding;
    return e === undefined ? def : e;
  }
  throw invalidArgType("options", "string or an instance of Object", options);
}
function optionOf<T>(options: unknown, key: string, def: T): T {
  if (options === null || typeof options !== "object") return def;
  const v = (options as Record<string, unknown>)[key];
  return v === undefined ? def : (v as T);
}
function isUtf8(e: string): boolean {
  const l = e.toLowerCase();
  return l === "utf8" || l === "utf-8";
}
// a Buffer encoding (Node: ERR_INVALID_ARG_VALUE "The argument 'encoding' is invalid encoding. Received ...")
function checkTextEncoding(e: string): void {
  if (normalizeEncoding(e) === undefined) throw invalidArgValue("encoding", e, "is invalid encoding");
}
// the bytes of a write's data: a string in an encoding, or any byte view
function dataBytes(data: unknown, enc: string | null): Uint8Array {
  if (typeof data === "string") return Buffer.from(data, enc ?? "utf8");
  if (ArrayBuffer.isView(data)) {
    const v = data as Uint8Array;
    return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
  }
  throw invalidArgType("data", "string or an instance of Buffer, TypedArray, or DataView", data);
}
// write all of bytes (write(2) may write less)
function writeAllBytes(fd: number, b: Uint8Array, position: number): void {
  let off = 0;
  while (off < b.length) {
    const n = __tsn2_fs_write_from(fd, b, off, b.length - off, position < 0 ? -1 : position + off);
    off += n;
  }
}

// stringToFlags (lib/internal/fs/utils.js)
function stringToFlags(flags: unknown, name: string): number {
  if (typeof flags === "number") return flags;
  if (flags === undefined || flags === null) return 0;
  // The host open(2) flags differ on Darwin and Linux.
  const create = constants.O_CREAT, excl = constants.O_EXCL, sync = constants.O_SYNC;
  const write = constants.O_TRUNC | create, append = constants.O_APPEND | create;
  switch (flags) {
    case "r": return 0;
    case "rs": case "sr": return sync;
    case "r+": return 2;
    case "rs+": case "sr+": return 2 | sync;
    case "w": return write | 1;
    case "wx": case "xw": return write | 1 | excl;
    case "w+": return write | 2;
    case "wx+": case "xw+": return write | 2 | excl;
    case "a": return append | 1;
    case "ax": case "xa": return append | 1 | excl;
    case "as": case "sa": return append | 1 | sync;
    case "a+": return append | 2;
    case "ax+": case "xa+": return append | 2 | excl;
    case "as+": case "sa+": return append | 2 | sync;
  }
  throw invalidArgValue(name, flags, "is invalid");
}
function modeOf(mode: unknown, def: number): number {
  if (mode === undefined || mode === null) return def;
  if (typeof mode === "number") return mode;
  if (typeof mode === "string") return parseInt(mode, 8);
  throw invalidArgType("mode", "number", mode);
}
function pathOf(p: unknown, name: string): string {
  if (p !== null && typeof p === "object" && typeof (p as { href?: unknown }).href === "string" && (p as { protocol?: string }).protocol === "file:") {
    p = pathFromFileURL(p as { protocol: string; hostname: string; pathname: string });
  }
  if (typeof p !== "string") throw invalidArgType(name, "string or an instance of Buffer or URL", p);
  if (p.includes("\0")) throw invalidArgValue(name, p, "must be a string, Uint8Array, or URL without null bytes");
  return p;
}

// ---- fs streams: internal/fs_streams.ts (loaded when a source file mentions createReadStream / createWriteStream:
// src/nodelib.rs ON_DEMAND, so programs without fs streams do not compile node:stream) registers them here ----
declare function __tsn2_unsupported(what: string): never;
type StreamFactory = (path: unknown, options?: unknown) => any;
let readStreamImpl: StreamFactory | undefined;
let writeStreamImpl: StreamFactory | undefined;
// fs.ReadStream / fs.WriteStream: the classes once internal/fs_streams.ts has registered them (it runs before the program;
// it is loaded when a source file mentions them). Without it nothing can have made one: a stand-in whose construction
// says not supported (so `x instanceof fs.ReadStream` is false, as it must be then).
class FsStreamNotLoaded {
  constructor(...args: unknown[]) {
    __tsn2_unsupported("fs.ReadStream / fs.WriteStream reached without their names in the program");
  }
}
export let ReadStream: any = FsStreamNotLoaded;
export let WriteStream: any = FsStreamNotLoaded;
export function __setFsStreams(r: StreamFactory, w: StreamFactory, rc: unknown, wc: unknown): void {
  readStreamImpl = r;
  writeStreamImpl = w;
  ReadStream = rc;
  WriteStream = wc;
}
export function createReadStream(path: unknown, options?: unknown): any {
  if (readStreamImpl === undefined) return __tsn2_unsupported("fs.createReadStream reached without the name createReadStream in the program");
  return readStreamImpl(path, options);
}
export function createWriteStream(path: unknown, options?: unknown): any {
  if (writeStreamImpl === undefined) return __tsn2_unsupported("fs.createWriteStream reached without the name createWriteStream in the program");
  return writeStreamImpl(path, options);
}

// ---- open / close / fd operations ----
export function openSync(path: PathLike, flags?: string | number, mode?: string | number): number {
  return __tsn2_fs_open(pathOf(path, "path"), stringToFlags(flags ?? "r", "flags"), modeOf(mode, 0o666));
}
export function closeSync(fd: number): void {
  __tsn2_fs_close(fd);
}
export function fsyncSync(fd: number): void {
  __tsn2_fs_fsync(fd);
}
export function fdatasyncSync(fd: number): void {
  __tsn2_fs_fdatasync(fd);
}
export function fchmodSync(fd: number, mode: string | number): void {
  __tsn2_fs_fchmod(fd, modeOf(mode, 0));
}
export function fchownSync(fd: number, uid: number, gid: number): void {
  __tsn2_fs_fchown(fd, uid, gid);
}
export function ftruncateSync(fd: number, len?: number): void {
  __tsn2_fs_ftruncate(fd, len === undefined || len < 0 ? 0 : len);
}
export function truncateSync(path: PathLike | number, len?: number): void {
  if (typeof path === "number") return ftruncateSync(path, len);
  const fd = __tsn2_fs_open(pathOf(path, "path"), 2, 0o666);
  try {
    ftruncateSync(fd, len);
  } finally {
    __tsn2_fs_close(fd);
  }
}

// ---- exists / access ----
export function existsSync(path: unknown): boolean {
  if (typeof path !== "string") return false;
  return __tsn2_fs_access_ok(path, 0);
}
export function accessSync(path: PathLike, mode?: number): void {
  __tsn2_fs_access(pathOf(path, "path"), mode ?? 0);
}

// ---- read / write whole files ----
export function readFileSync(path: PathLike | number, options?: unknown): any {
  const enc = encodingOf(options, null);
  if (enc !== null && enc !== "buffer") checkTextEncoding(enc);
  if (typeof path === "number") return readFd(path, enc);
  const flags = stringToFlags(optionOf(options, "flag", "r"), "flags");
  const fd = __tsn2_fs_open(pathOf(path, "path"), flags, 0o666);
  try {
    return readFd(fd, enc);
  } finally {
    __tsn2_fs_close(fd);
  }
}
// the rest of fd: a string in enc (UTF-8 straight from C), or a Buffer
function readFd(fd: number, enc: string | null): any {
  if (enc !== null && enc !== "buffer" && isUtf8(enc)) return __tsn2_fs_read_text(fd);
  const b = Buffer.from(__tsn2_fs_read_all(fd));
  return enc === null || enc === "buffer" ? b : b.toString(enc);
}

function writeAll(file: PathLike | number, data: unknown, options: unknown, defFlag: string, what: string): void {
  const enc = encodingOf(options, "utf8");
  if (enc !== null) checkTextEncoding(enc);
  const b = dataBytes(data, enc);
  if (typeof file === "number") {
    writeAllBytes(file, b, -1);
    return;
  }
  const flags = stringToFlags(optionOf(options, "flag", defFlag), "flags");
  const fd = __tsn2_fs_open(pathOf(file, "path"), flags, modeOf(optionOf(options, "mode", undefined), 0o666));
  try {
    writeAllBytes(fd, b, -1);
  } finally {
    __tsn2_fs_close(fd);
  }
}
export function writeFileSync(file: PathLike | number, data: unknown, options?: unknown): void {
  writeAll(file, data, options, "w", "fs.writeFileSync");
}
export function appendFileSync(file: PathLike | number, data: unknown, options?: unknown): void {
  writeAll(file, data, options, "a", "fs.appendFileSync");
}
// writeSync(fd, string[, position[, encoding]]) / writeSync(fd, buffer[, offset[, length[, position]]]) /
// writeSync(fd, buffer, { offset, length, position }): one write(2), the bytes written
export function writeSync(fd: number, data: unknown, a?: unknown, b?: unknown, c?: unknown): number {
  if (typeof data === "string") {
    const enc = typeof b === "string" ? b : "utf8";
    checkTextEncoding(enc);
    const bytes = Buffer.from(data, enc);
    return __tsn2_fs_write_from(fd, bytes, 0, bytes.length, typeof a === "number" ? a : -1);
  }
  const v = dataBytes(data, null);
  let offset: unknown = a, length: unknown = b, position: unknown = c;
  if (a !== null && typeof a === "object") {
    const o = a as { offset?: unknown; length?: unknown; position?: unknown };
    offset = o.offset; length = o.length; position = o.position;
  }
  const off = offset === undefined || offset === null ? 0 : checkInt(offset, "offset", 0, v.length);
  const len = length === undefined || length === null ? v.length - off : checkInt(length, "length", 0, v.length - off);
  return __tsn2_fs_write_from(fd, v, off, len, typeof position === "number" ? position : -1);
}
// readSync(fd, buffer[, offset[, length[, position]]]) / readSync(fd, buffer, { offset, length, position }): one read(2)
export function readSync(fd: number, buffer: unknown, a?: unknown, b?: unknown, c?: unknown): number {
  if (!ArrayBuffer.isView(buffer)) throw invalidArgType("buffer", "an instance of Buffer, TypedArray, or DataView", buffer);
  const v = dataBytes(buffer, null);
  let offset: unknown = a, length: unknown = b, position: unknown = c;
  if (a !== null && typeof a === "object") {
    const o = a as { offset?: unknown; length?: unknown; position?: unknown };
    offset = o.offset; length = o.length; position = o.position;
  }
  // Node: offset is any integer >= 0, length is coerced with `| 0`, then offset + length must fit the buffer
  const off = offset === undefined || offset === null ? 0 : checkInt(offset, "offset", 0, Number.MAX_SAFE_INTEGER);
  const len = length === undefined ? v.length - off : (length as number) | 0;
  if (len === 0) return 0;
  if (v.length === 0) throw invalidArgValue("buffer", buffer, "is empty and cannot be written");
  if (len < 0) throw outOfRange("length", ">= 0", len);
  if (off + len > v.length) throw outOfRange("length", `<= ${v.length - off}`, len);
  const pos = typeof position === "number" && position >= 0 ? position : -1;
  return __tsn2_fs_read_into(fd, v, off, len, pos);
}
function checkInt(v: unknown, name: string, min: number, max: number): number {
  if (typeof v !== "number") throw invalidArgType(name, "number", v);
  if (!Number.isInteger(v)) throw outOfRange(name, "an integer", v);
  if (v < min || v > max) throw outOfRange(name, `>= ${min} && <= ${max}`, v);
  return v;
}

// ---- Stats ----
function fileType(mode: number): number {
  return mode & 61440;
}
export class Stats {
  dev: number;
  mode: number;
  nlink: number;
  uid: number;
  gid: number;
  rdev: number;
  blksize: number;
  ino: number;
  size: number;
  blocks: number;
  atimeMs: number;
  mtimeMs: number;
  ctimeMs: number;
  birthtimeMs: number;
  constructor(dev: number, mode: number, nlink: number, uid: number, gid: number, rdev: number, blksize: number, ino: number, size: number, blocks: number, atimeMs: number, mtimeMs: number, ctimeMs: number, birthtimeMs: number) {
    this.dev = dev;
    this.mode = mode;
    this.nlink = nlink;
    this.uid = uid;
    this.gid = gid;
    this.rdev = rdev;
    this.blksize = blksize;
    this.ino = ino;
    this.size = size;
    this.blocks = blocks;
    this.atimeMs = atimeMs;
    this.mtimeMs = mtimeMs;
    this.ctimeMs = ctimeMs;
    this.birthtimeMs = birthtimeMs;
  }
  get atime(): Date {
    return new Date(Math.round(this.atimeMs));
  }
  get mtime(): Date {
    return new Date(Math.round(this.mtimeMs));
  }
  get ctime(): Date {
    return new Date(Math.round(this.ctimeMs));
  }
  get birthtime(): Date {
    return new Date(Math.round(this.birthtimeMs));
  }
  isDirectory(): boolean {
    return fileType(this.mode) === 16384;
  }
  isFile(): boolean {
    return fileType(this.mode) === 32768;
  }
  isBlockDevice(): boolean {
    return fileType(this.mode) === 24576;
  }
  isCharacterDevice(): boolean {
    return fileType(this.mode) === 8192;
  }
  isSymbolicLink(): boolean {
    return fileType(this.mode) === 40960;
  }
  isFIFO(): boolean {
    return fileType(this.mode) === 4096;
  }
  isSocket(): boolean {
    return fileType(this.mode) === 49152;
  }
}
function mkStats(v: number[]): Stats {
  return new Stats(v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11], v[12], v[13]);
}
// fs.BigIntStats (Node's lib/internal/fs/utils.js): every number a bigint, times also in exact nanoseconds (*Ns)
function bigFileType(mode: bigint): number {
  return Number(mode) & 61440;
}
class BigIntStats {
  dev: bigint;
  mode: bigint;
  nlink: bigint;
  uid: bigint;
  gid: bigint;
  rdev: bigint;
  blksize: bigint;
  ino: bigint;
  size: bigint;
  blocks: bigint;
  atimeMs: bigint;
  mtimeMs: bigint;
  ctimeMs: bigint;
  birthtimeMs: bigint;
  atimeNs: bigint;
  mtimeNs: bigint;
  ctimeNs: bigint;
  birthtimeNs: bigint;
  constructor(v: bigint[]) {
    this.dev = v[0];
    this.mode = v[1];
    this.nlink = v[2];
    this.uid = v[3];
    this.gid = v[4];
    this.rdev = v[5];
    this.blksize = v[6];
    this.ino = v[7];
    this.size = v[8];
    this.blocks = v[9];
    this.atimeMs = v[10];
    this.mtimeMs = v[11];
    this.ctimeMs = v[12];
    this.birthtimeMs = v[13];
    this.atimeNs = v[14];
    this.mtimeNs = v[15];
    this.ctimeNs = v[16];
    this.birthtimeNs = v[17];
  }
  get atime(): Date {
    return new Date(Number(this.atimeMs));
  }
  get mtime(): Date {
    return new Date(Number(this.mtimeMs));
  }
  get ctime(): Date {
    return new Date(Number(this.ctimeMs));
  }
  get birthtime(): Date {
    return new Date(Number(this.birthtimeMs));
  }
  isDirectory(): boolean {
    return bigFileType(this.mode) === 16384;
  }
  isFile(): boolean {
    return bigFileType(this.mode) === 32768;
  }
  isBlockDevice(): boolean {
    return bigFileType(this.mode) === 24576;
  }
  isCharacterDevice(): boolean {
    return bigFileType(this.mode) === 8192;
  }
  isSymbolicLink(): boolean {
    return bigFileType(this.mode) === 40960;
  }
  isFIFO(): boolean {
    return bigFileType(this.mode) === 4096;
  }
  isSocket(): boolean {
    return bigFileType(this.mode) === 49152;
  }
}
function statImpl(path: PathLike, options: unknown, follow: boolean): Stats | undefined {
  const big = optionOf(options, "bigint", false) as boolean;
  const v = __tsn2_fs_stat(pathOf(path, "path"), follow, optionOf(options, "throwIfNoEntry", true), big);
  if (v === undefined) return undefined;
  return big ? (new BigIntStats(v as unknown as bigint[]) as unknown as Stats) : mkStats(v);
}
export function statSync(path: PathLike, options?: unknown): Stats | undefined {
  return statImpl(path, options, true);
}
export function lstatSync(path: PathLike, options?: unknown): Stats | undefined {
  return statImpl(path, options, false);
}
export function fstatSync(fd: number, options?: unknown): Stats {
  if (optionOf(options, "bigint", false)) return new BigIntStats(__tsn2_fs_fstat(fd, true) as unknown as bigint[]) as unknown as Stats;
  return mkStats(__tsn2_fs_fstat(fd));
}

// ---- directories ----
// mkdir -p (lib/internal/fs/utils? no: libuv-side MKDirpSync in node_file.cc): returns the first directory created
function mkdirp(path: string, mode: number): string | undefined {
  const pending: string[] = [path];
  let first: string | undefined = undefined;
  while (pending.length > 0) {
    const next = pending.pop() as string;
    let err = __tsn2_fs_mkdir_try(next, mode);
    if (err === 0) {
      if (first === undefined) first = next;
      continue;
    }
    if (err === ENOENT) {
      const slash = next.lastIndexOf("/");
      const parent = slash <= 0 ? (slash === 0 ? "/" : next) : next.slice(0, slash);
      if (parent !== next) {
        pending.push(next);
        pending.push(parent);
        continue;
      }
      err = EEXIST;
    }
    // something is there: a directory is fine; otherwise EEXIST (the path itself) or ENOTDIR (a parent)
    const st = __tsn2_fs_stat(next, true, false);
    if (st === undefined) __tsn2_uv_throw(err, "mkdir", path);
    else if (fileType(st[1]) !== 16384) __tsn2_uv_throw(pending.length > 0 ? ENOTDIR : EEXIST, "mkdir", path);
  }
  return first;
}
export function mkdirSync(path: PathLike, options?: unknown): string | undefined {
  const p = pathOf(path, "path");
  const mode = typeof options === "number" || typeof options === "string" ? modeOf(options, 0o777) : modeOf(optionOf(options, "mode", undefined), 0o777);
  if (optionOf(options, "recursive", false)) return mkdirp(p, mode);
  __tsn2_fs_mkdir(p, mode);
  return undefined;
}
export function mkdtempSync(prefix: string, options?: unknown): string {
  validateString(prefix, "prefix");
  const enc = encodingOf(options, "utf8");
  if (enc !== null) checkTextEncoding(enc);
  if (enc === null || !isUtf8(enc)) throw new Error(`v2: fs.mkdtempSync with the encoding '${enc}' not supported yet`);
  return __tsn2_fs_mkdtemp(prefix);
}
// Node 24.22.2 lib/fs.js and lib/internal/fs/promises.js validate options before the prefix.
// Only create a directory when the returned path can safely round-trip through our UTF-8 filesystem API.
export function __mkdtempDisposablePath(prefix: unknown, options?: unknown): string {
  if (options !== undefined && typeof options !== "object" && typeof options !== "function" && typeof options !== "string")
    throw codedTypeError("ERR_INVALID_ARG_TYPE", `The "options" argument must be one of type string or object. ${describeReceived(options)}`);
  const enc = typeof options === "string" ? options : optionOf<unknown>(options, "encoding", undefined);
  if (enc && enc !== "buffer" && !Buffer.isEncoding(enc)) throw invalidArgValue("encoding", enc, "is invalid encoding");
  validateAbortSignal(optionOf(options, "signal", undefined), "options.signal");
  let p: string;
  if (prefix instanceof Uint8Array || Buffer.isBuffer(prefix)) {
    const bytes = Buffer.from(prefix as Uint8Array);
    p = bytes.toString("utf8");
    if (!bytes.equals(Buffer.from(p))) return __tsn2_unsupported("fs.mkdtempDisposable with non-UTF-8 prefix");
  } else {
    p = pathOf(toPathIfFileURL(prefix), "prefix");
  }
  if (p.includes("\0")) throw invalidArgValue("prefix", prefix, "must be a string, Uint8Array, or URL without null bytes");
  // Node's path.resolve rejects a Buffer result. Fail before mkdtemp to avoid leaking the directory.
  if (enc === "buffer") throw invalidArgType("paths[1]", "string", Buffer.from(p));
  const encoding = normalizeEncoding(enc || "utf8");
  if (encoding !== "utf8" && !((encoding === "ascii" || encoding === "latin1") && Buffer.byteLength(p) === p.length))
    return __tsn2_unsupported("fs.mkdtempDisposable with non-UTF-8 paths");
  return __tsn2_fs_mkdtemp(p);
}
export function mkdtempDisposableSync(prefix: unknown, options?: unknown) {
  const path = __mkdtempDisposablePath(prefix, options);
  // Both methods close over the original absolute path, even after chdir or reassignment.
  const fullPath = pathResolve(path);
  const remove = () => rmSync(fullPath, { recursive: true, force: true });
  return { path, remove, [Symbol.dispose]() { remove(); } };
}
export function rmdirSync(path: PathLike, options?: unknown): void {
  if (optionOf(options, "recursive", false)) return rmSync(path, { recursive: true, force: true });
  __tsn2_fs_rmdir(pathOf(path, "path"));
}

// Dirent: a directory entry with the type read with it (UV_DIRENT_*)
export class Dirent {
  name: string;
  parentPath: string;
  #type: number;
  constructor(name: string, type: number, parentPath: string) {
    this.name = name;
    this.parentPath = parentPath;
    this.#type = type;
  }
  isDirectory(): boolean {
    return this.#type === 2;
  }
  isFile(): boolean {
    return this.#type === 1;
  }
  isBlockDevice(): boolean {
    return this.#type === 7;
  }
  isCharacterDevice(): boolean {
    return this.#type === 6;
  }
  isSymbolicLink(): boolean {
    return this.#type === 3;
  }
  isFIFO(): boolean {
    return this.#type === 4;
  }
  isSocket(): boolean {
    return this.#type === 5;
  }
}
// A Dirent from a stat result (Node's internal DirentFromStats): the directory-entry type derived from the mode.
export function direntFromStats(name: string, st: Stats, parentPath: string): Dirent {
  const t = fileType(st.mode);
  return new Dirent(name, t === 32768 ? 1 : t === 16384 ? 2 : t === 40960 ? 3 : t === 4096 ? 4 : t === 49152 ? 5 : t === 8192 ? 6 : t === 24576 ? 7 : 0, parentPath);
}

function readdirOne(dir: string, withTypes: boolean, out: unknown[], prefix: string, recursive: boolean, base: string): void {
  const raw = __tsn2_fs_readdir(dir, true);
  for (let i = 0; i + 1 < raw.length; i += 2) {
    const name = raw[i] as string;
    let type = raw[i + 1] as number;
    if (type === 0) {
      const st = __tsn2_fs_stat(dir + "/" + name, false, false);
      if (st !== undefined) {
        const t = fileType(st[1]);
        type = t === 32768 ? 1 : t === 16384 ? 2 : t === 40960 ? 3 : t === 4096 ? 4 : t === 49152 ? 5 : t === 8192 ? 6 : t === 24576 ? 7 : 0;
      }
    }
    out.push(withTypes ? new Dirent(name, type, dir) : prefix + name);
    if (recursive && type === 2) readdirOne(dir + "/" + name, withTypes, out, prefix + name + "/", true, base);
  }
}
export function readdirSync(path: PathLike, options?: unknown): any[] {
  const p = pathOf(path, "path");
  const enc = encodingOf(options, "utf8");
  if (enc === null || enc === "buffer") noBytes("fs.readdirSync with encoding 'buffer'");
  checkTextEncoding(enc);
  if (!isUtf8(enc)) throw new Error(`v2: fs.readdirSync with the encoding '${enc}' not supported yet`);
  const out: unknown[] = [];
  readdirOne(p, optionOf(options, "withFileTypes", false), out, "", optionOf(options, "recursive", false), p);
  return out;
}

// ---- remove / rename / copy / links ----
export function unlinkSync(path: PathLike): void {
  __tsn2_fs_unlink(pathOf(path, "path"));
}
function rmIgnorable(e: unknown, force: boolean, swallowEnotdir: boolean): boolean {
  if (!force) return false;
  const code = (e as { code?: string } | null)?.code;
  return code === "ENOENT" || (swallowEnotdir && code === "ENOTDIR");
}
function rmRetryable(e: unknown): boolean {
  const code = (e as { code?: string } | null)?.code;
  return code === "EBUSY" || code === "EMFILE" || code === "ENFILE" || code === "ENOTEMPTY" || code === "EPERM";
}
function rmIntOption(options: unknown, name: string, def: number, max: number): number {
  if (options === undefined || options === null || typeof options !== "object") return def;
  const v = (options as Record<string, unknown>)[name];
  if (v === undefined) return def;
  if (typeof v !== "number") throw invalidArgType(`options.${name}`, "number", v);
  if (!Number.isInteger(v)) throw outOfRange(`options.${name}`, "an integer", v);
  if (v < 0 || v > max) throw outOfRange(`options.${name}`, `>= 0 && <= ${max}`, v);
  return v;
}
function removeTree(path: string, force: boolean, swallowEnotdir: boolean): void {
  let st: number[] | undefined;
  try {
    st = __tsn2_fs_stat(path, false, false) as number[] | undefined;
  } catch (e) {
    if (rmIgnorable(e, force, swallowEnotdir)) return;
    throw e;
  }
  if (st === undefined) return;
  if (fileType(st[1]) !== 16384) {
    try {
      __tsn2_fs_unlink(path);
    } catch (e) {
      if (rmIgnorable(e, force, swallowEnotdir)) return;
      throw e;
    }
    return;
  }
  let raw: unknown[];
  try {
    raw = __tsn2_fs_readdir(path, false);
  } catch (e) {
    if (rmIgnorable(e, force, swallowEnotdir)) return;
    throw e;
  }
  for (let i = 0; i < raw.length; i++) removeTree(path + "/" + (raw[i] as string), force, swallowEnotdir);
  try {
    __tsn2_fs_rmdir(path);
  } catch (e) {
    if (rmIgnorable(e, force, swallowEnotdir)) return;
    throw e;
  }
}
// Node's rmSync: a directory without recursive is ERR_FS_EISDIR (a SystemError)
export function rmSync(path: PathLike, options?: unknown): void {
  __rmImpl(path, options, true);
}
// force: tolerates ENOENT across stat/unlink/readdir/rmdir (TOCTOU concurrent rm); rmSync with recursive + force also tolerates ENOTDIR
export function __rmImpl(path: PathLike, options: unknown, sync: boolean): void {
  const p = pathOf(path, "path");
  const recursive = optionOf(options, "recursive", false);
  const force = optionOf(options, "force", false);
  const maxRetries = rmIntOption(options, "maxRetries", 0, 4294967295);
  rmIntOption(options, "retryDelay", 100, 2147483647);
  const swallowEnotdir = force && sync && recursive;
  for (let attempt = 0; ; attempt++) {
    let st: number[] | undefined;
    try {
      st = __tsn2_fs_stat(p, false, !force) as number[] | undefined;
    } catch (e) {
      if (rmIgnorable(e, force, swallowEnotdir)) return;
      throw e;
    }
    if (st === undefined) return;
    if (fileType(st[1]) === 16384 && !recursive) {
      const e = codedError("ERR_FS_EISDIR", `Path is a directory: rm returned EISDIR (is a directory) ${p}`);
      const x = e as unknown as Record<string, unknown>;
      x.name = "SystemError";
      x.info = { code: "EISDIR", message: "is a directory", path: p, syscall: "rm", errno: 21 };
      x.errno = 21;
      x.syscall = "rm";
      x.path = p;
      __tsn2_err_code_header(e, "ERR_FS_EISDIR");  // the header again, now with the name SystemError
      throw e;
    }
    try {
      if (fileType(st[1]) !== 16384) __tsn2_fs_unlink(p);
      else removeTree(p, force, swallowEnotdir);
      return;
    } catch (e) {
      if (rmIgnorable(e, force, swallowEnotdir)) return;
      if (attempt < maxRetries && rmRetryable(e)) continue;
      throw e;
    }
  }
}
export function renameSync(oldPath: PathLike, newPath: PathLike): void {
  __tsn2_fs_rename(pathOf(oldPath, "oldPath"), pathOf(newPath, "newPath"));
}
export function copyFileSync(src: PathLike, dest: PathLike, mode?: number): void {
  __tsn2_fs_copyfile(pathOf(src, "src"), pathOf(dest, "dest"), mode ?? 0);
}
export function cpSync(src: PathLike, dest: PathLike, options?: unknown): void {
  const s = pathOf(src, "src");
  const d = pathOf(dest, "dest");
  const deref = optionOf(options, "dereference", false);
  // filter(src, dest) first, for the top and every nested entry (a promise is Node's ERR_INVALID_RETURN_VALUE)
  const filter = optionOf(options, "filter", undefined) as unknown;
  if (typeof filter === "function") {
    const keep = (filter as (a: string, b: string) => unknown)(s, d);
    if (keep instanceof Promise) {
      throw codedTypeError("ERR_INVALID_RETURN_VALUE", `Expected a boolean to be returned from the "filter" function but got an instance of Promise.`);
    }
    if (!keep) return;
  }
  const st = __tsn2_fs_stat(s, deref, true) as number[];
  // cpSyncCheckPaths: a directory onto a non-directory and the reverse
  const dt = __tsn2_fs_stat(d, deref, false) as number[] | undefined;
  if (dt !== undefined) {
    const srcDir = fileType(st[1]) === 16384, destDir = fileType(dt[1]) === 16384;
    if (srcDir && !destDir) throw codedError("ERR_FS_CP_DIR_TO_NON_DIR", `Cannot overwrite non-directory ${d} with directory ${s}`);
    if (!srcDir && destDir) throw codedError("ERR_FS_CP_NON_DIR_TO_DIR", `Cannot overwrite directory ${d} with non-directory ${s}`);
  }
  if (fileType(st[1]) === 40960) {
    // a symlink is copied as a link; verbatimSymlinks: false resolves a relative target against the source's directory
    let target = __tsn2_fs_readlink(s);
    if (!optionOf(options, "verbatimSymlinks", false)) target = pathResolve(pathDirname(s), target);
    if (__tsn2_fs_stat(d, false, false) !== undefined) {
      if (!optionOf(options, "force", true)) {
        if (optionOf(options, "errorOnExist", false)) throw codedError("ERR_FS_CP_EEXIST", `Target already exists: cp returned EEXIST (${d} already exists) ${d}`);
        return;
      }
      __tsn2_fs_unlink(d);
    }
    __tsn2_fs_symlink(target, d);
    return;
  }
  if (fileType(st[1]) === 16384) {
    if (!optionOf(options, "recursive", false)) {
      throw codedError("ERR_FS_EISDIR", `Recursive option is required to copy a directory: cp returned EISDIR (${s} is a directory (not copied)) ${s}`);
    }
    mkdirp(d, 0o777);
    const raw = __tsn2_fs_readdir(s, false);
    for (let i = 0; i < raw.length; i++) cpSync(s + "/" + (raw[i] as string), d + "/" + (raw[i] as string), options);
    return;
  }
  const force = optionOf(options, "force", true);
  if (!force && __tsn2_fs_stat(d, false, false) !== undefined) {
    if (optionOf(options, "errorOnExist", false)) throw codedError("ERR_FS_CP_EEXIST", `Target already exists: cp returned EEXIST (${d} already exists) ${d}`);
    return;
  }
  __tsn2_fs_copyfile(s, d, 0);
}
export function symlinkSync(target: PathLike, path: PathLike, type?: string | null): void {
  __tsn2_fs_symlink(pathOf(target, "target"), pathOf(path, "path"));
}
export function linkSync(existingPath: PathLike, newPath: PathLike): void {
  __tsn2_fs_link(pathOf(existingPath, "existingPath"), pathOf(newPath, "newPath"));
}
export function readlinkSync(path: PathLike, options?: unknown): string {
  return __tsn2_fs_readlink(pathOf(path, "path"));
}
function realpathImpl(path: PathLike, options?: unknown): string {
  const p = pathOf(path, "path");
  try {
    return __tsn2_fs_realpath(p);
  } catch (e) {
    realpathError(p);
    throw e;
  }
}
// Node's fs.realpathSync is the JS walk of lib/fs.js: it lstats each component and stats a symlink before reading it,
// so a failure names that syscall and the component's path. Replays the walk to throw that error.
function realpathError(p: string): void {
  const parts = pathResolve(p).split("/");
  let base = "/";
  for (let i = 1; i < parts.length; i++) {
    if (parts[i] === "") continue;
    const cur = base === "/" ? "/" + parts[i] : base + "/" + parts[i];
    const st = __tsn2_fs_stat(cur, false, true) as number[];
    if (fileType(st[1]) === 40960) {
      __tsn2_fs_stat(cur, true, true);
      base = __tsn2_fs_realpath(cur);
    } else base = cur;
  }
}
// realpathSync.native, fs.realpath.native and fs.promises.realpath: libuv's realpath(3) (the error names syscall "realpath")
export function __realpathNative(path: PathLike, options?: unknown): string {
  return __tsn2_fs_realpath(pathOf(path, "path"));
}
export const realpathSync = Object.assign(realpathImpl, { native: __realpathNative });
export function chmodSync(path: PathLike, mode: string | number): void {
  __tsn2_fs_chmod(pathOf(path, "path"), modeOf(mode, 0));
}
export function chownSync(path: PathLike, uid: number, gid: number): void {
  __tsn2_fs_chown(pathOf(path, "path"), uid, gid, true);
}
export function lchownSync(path: PathLike, uid: number, gid: number): void {
  __tsn2_fs_chown(pathOf(path, "path"), uid, gid, false);
}

// ---- statfs (Node 24's StatFs: type, bsize, frsize, blocks, bfree, bavail, files, ffree) ----
declare function __tsn2_fs_statfs(path: string, big: boolean): any[];
class StatFs {
  type: number;
  bsize: number;
  frsize: number;
  blocks: number;
  bfree: number;
  bavail: number;
  files: number;
  ffree: number;
  constructor(v: any[]) {
    this.type = v[0];
    this.bsize = v[1];
    this.frsize = v[2];
    this.blocks = v[3];
    this.bfree = v[4];
    this.bavail = v[5];
    this.files = v[6];
    this.ffree = v[7];
  }
}
export function statfsSync(path: PathLike, options?: unknown): StatFs {
  const big = optionOf(options, "bigint", false) as boolean;
  return new StatFs(__tsn2_fs_statfs(pathOf(path, "path"), !!big));
}

// ---- opendir: Node's Dir (lib/internal/fs/dir.js) — entries one at a time in the directory's own order ----
declare function __tsn2_fs_opendir(path: string): number;
declare function __tsn2_fs_dir_read(h: number): [string, number] | null;
declare function __tsn2_fs_dir_close(h: number): void;
function dirClosed(): Error {
  return codedError("ERR_DIR_CLOSED", "Directory handle was closed");
}
export class Dir {
  #handle: number;
  #path: string;
  #closed: boolean;
  constructor(handle: number, path: string) {
    this.#handle = handle;
    this.#path = path;
    this.#closed = false;
  }
  get path(): string {
    return this.#path;
  }
  readSync(): Dirent | null {
    if (this.#closed) throw dirClosed();
    const e = __tsn2_fs_dir_read(this.#handle);
    if (e === null) return null;
    let type = e[1];
    if (type === 0) {
      const st = __tsn2_fs_stat(this.#path + "/" + e[0], false, false);
      if (st !== undefined) {
        const t = fileType(st[1]);
        type = t === 32768 ? 1 : t === 16384 ? 2 : t === 40960 ? 3 : t === 4096 ? 4 : t === 49152 ? 5 : t === 8192 ? 6 : t === 24576 ? 7 : 0;
      }
    }
    return new Dirent(e[0], type, this.#path);
  }
  read(callback?: unknown): Promise<Dirent | null> | void {
    if (callback !== undefined) {
      if (this.#closed) throw dirClosed();
      if (typeof callback !== "function") throw invalidArgType("callback", "function", callback);
      let e: Dirent | null = null, err: unknown = null;
      try {
        e = this.readSync();
      } catch (x) {
        err = x;
      }
      setImmediate(() => (err === null ? callback(null, e) : callback(err)));
      return;
    }
    return new Promise<Dirent | null>((resolve, reject) => {
      try {
        resolve(this.readSync());
      } catch (err) {
        reject(err);
      }
    });
  }
  closeSync(): void {
    if (this.#closed) throw dirClosed();
    this.#closed = true;
    __tsn2_fs_dir_close(this.#handle);
  }
  close(callback?: unknown): Promise<void> | void {
    if (callback !== undefined) {
      if (typeof callback !== "function") throw invalidArgType("callback", "function", callback);
      if (this.#closed) {
        process.nextTick(callback as () => void, dirClosed());
        return;
      }
      this.closeSync();
      setImmediate(() => callback(null));
      return;
    }
    return new Promise<void>((resolve, reject) => {
      try {
        this.closeSync();
        resolve();
      } catch (err) {
        reject(err);
      }
    });
  }
  // for await (const e of dir): reads to the end, then closes (Node's entries())
  [Symbol.asyncIterator](): AsyncIterator<Dirent> {
    const dir = this;
    return {
      next(): Promise<IteratorResult<Dirent>> {
        return new Promise<IteratorResult<Dirent>>((resolve, reject) => {
          try {
            const e = dir.readSync();
            if (e === null) {
              dir.closeSync();
              resolve({ value: undefined, done: true });
            } else resolve({ value: e, done: false });
          } catch (err) {
            reject(err);
          }
        });
      },
      return(): Promise<IteratorResult<Dirent>> {
        return new Promise<IteratorResult<Dirent>>((resolve) => {
          try {
            dir.closeSync();
          } catch {
            // already closed at the end of the entries
          }
          resolve({ value: undefined, done: true });
        });
      },
    };
  }
}
export function opendirSync(path: PathLike, options?: unknown): Dir {
  const p = pathOf(path, "path");
  const enc = encodingOf(options, "utf8");
  if (enc !== "utf8") __tsn2_unsupported(`fs.opendirSync with encoding '${enc}'`);
  if (optionOf(options, "recursive", false)) __tsn2_unsupported("fs.opendirSync with recursive: true");
  return new Dir(__tsn2_fs_opendir(p), p);
}

// ---- times (toUnixTimestamp: numbers are seconds, Dates their time, numeric strings numbers) ----
function toUnixTimestamp(t: unknown, name: string = "time"): number {
  // Node's toUnixTimestamp (lib/internal/fs/utils.js); an invalid Date gives NaN, which libuv turns into UTIME_OMIT
  if (typeof t === "string" && +t == (t as unknown as number)) return +t;
  if (typeof t === "number" && Number.isFinite(t)) {
    if (t < 0) return Date.now() / 1000;
    return t;
  }
  if (t instanceof Date) return t.getTime() / 1000;
  throw codedTypeError("ERR_INVALID_ARG_TYPE", `The "${name}" argument must be an instance of Date or an Time in seconds. ${describeReceived(t)}`);
}
export function utimesSync(path: PathLike, atime: unknown, mtime: unknown): void {
  __tsn2_fs_utimes(pathOf(path, "path"), toUnixTimestamp(atime), toUnixTimestamp(mtime), true);
}
export function lutimesSync(path: PathLike, atime: unknown, mtime: unknown): void {
  __tsn2_fs_utimes(pathOf(path, "path"), toUnixTimestamp(atime), toUnixTimestamp(mtime), false);
}
export function futimesSync(fd: number, atime: unknown, mtime: unknown): void {
  __tsn2_fs_futimes(fd, toUnixTimestamp(atime), toUnixTimestamp(mtime));
}

// ---- watchFile / unwatchFile: Node's StatWatcher over libuv's fs_poll (stat every `interval` ms; the first stat is the
// baseline; "change" (current, previous) when a compared field differs; a failing stat reports once per distinct error,
// with zeroed Stats) ----
const zeroStats = (): Stats => new Stats(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
function statsEqual(a: Stats, b: Stats): boolean {
  return a.ctimeMs === b.ctimeMs && a.mtimeMs === b.mtimeMs && a.birthtimeMs === b.birthtimeMs && a.size === b.size &&
    a.mode === b.mode && a.uid === b.uid && a.gid === b.gid && a.ino === b.ino && a.dev === b.dev;
}
export class StatWatcher extends EventEmitter {
  __path = "";
  __interval = 5007;
  __ref = true;
  __timer: { close(): void } | null = null;
  __prev: Stats = zeroStats();
  __busy = 0;          // libuv's busy_polling: 0 before the first stat, 1 after a good one, the error after a failure
  __oldStatus = -1;    // Node's kOldStatus
  __refs = 1;
  constructor(bigint?: boolean) {
    super();
    if (bigint) __tsn2_unsupported("fs.watchFile with bigint: true");
  }
  __start(path: string, persistent: boolean, interval: number): void {
    this.__path = path;
    this.__interval = interval;
    this.__ref = persistent;
    // the first stat completes on a later loop turn (libuv runs it on the thread pool)
    setImmediate(() => {
      if (this.__timer) this.__poll();
    });
    this.__arm();
  }
  __arm(): void {
    if (this.__timer) this.__timer.close();
    const tick = () => this.__poll();
    if (this.__ref) {
      const t = setInterval(tick, this.__interval);
      this.__timer = { close: () => clearInterval(t) };
    } else {
      this.__timer = new UnrefTimer(tick, this.__interval, true);
    }
  }
  __poll(): void {
    let cur: Stats | undefined = undefined;
    let status = 0;
    try {
      cur = statSync(this.__path);
    } catch (e) {
      const errno = (e as { errno?: number }).errno;
      status = typeof errno === "number" ? errno : -2;
    }
    if (cur === undefined) {
      if (this.__busy !== status) {
        const prev = this.__busy === 1 ? this.__prev : zeroStats();
        this.__busy = status;
        this.__change(status, zeroStats(), prev);
      }
      return;
    }
    if (this.__busy !== 0 && (this.__busy < 0 || !statsEqual(this.__prev, cur))) this.__change(0, cur, this.__prev);
    this.__prev = cur;
    this.__busy = 1;
  }
  __change(newStatus: number, cur: Stats, prev: Stats): void {
    if (this.__oldStatus === -1 && newStatus === -1 && cur.nlink === prev.nlink) return;
    this.__oldStatus = newStatus;
    this.emit("change", cur, prev);
  }
  start(): void {}
  stop(): void {
    if (this.__timer === null) return;
    this.__timer.close();
    this.__timer = null;
    process.nextTick(() => this.emit("stop"));
  }
  ref(): this {
    if (!this.__ref) {
      this.__ref = true;
      if (this.__timer) this.__arm();
    }
    return this;
  }
  unref(): this {
    if (this.__ref) {
      this.__ref = false;
      if (this.__timer) this.__arm();
    }
    return this;
  }
}
const statWatchers = new Map<string, StatWatcher>();
type WatchFileListener = (curr: Stats, prev: Stats) => void;
export function watchFile(filename: PathLike, options?: unknown, listener?: unknown): StatWatcher {
  const p = pathResolve(pathOf(filename, "filename"));
  let opts = options;
  let l = listener;
  if (opts === null || typeof opts !== "object") {
    l = opts;
    opts = null;
  }
  const o = { interval: 5007, persistent: true, bigint: false };
  if (opts) Object.assign(o, opts);
  if (typeof l !== "function") throw invalidArgType("listener", "function", l);
  let stat = statWatchers.get(p);
  if (stat === undefined) {
    stat = new StatWatcher(o.bigint);
    stat.__start(p, o.persistent, o.interval);
    statWatchers.set(p, stat);
  } else {
    stat.__refs++;
  }
  stat.addListener("change", l as WatchFileListener);
  return stat;
}
export function unwatchFile(filename: PathLike, listener?: unknown): void {
  const p = pathResolve(pathOf(filename, "filename"));
  const stat = statWatchers.get(p);
  if (stat === undefined) return;
  if (typeof listener === "function") {
    stat.removeListener("change", listener as WatchFileListener);
  } else {
    stat.removeAllListeners("change");
  }
  if (stat.listenerCount("change") === 0) {
    stat.stop();
    statWatchers.delete(p);
  }
}
// ---- fs.watch: Node's FSWatcher (lib/internal/fs/watchers.js) over libuv's Linux uv_fs_event: one inotify descriptor for
// the process (rt/tsn2_fswatch.h) read by a loop fd watcher, kept referenced while a persistent watcher is active; a
// watch descriptor shared by the handles watching the same path; 'change' (eventType, filename): "rename" when the
// inotify event is anything but IN_ATTRIB / IN_MODIFY, the entry's name or the watched path's base name ----
declare function __tsn2_inotify_init(): number;
declare function __tsn2_inotify_add(fd: number, path: string): number;
declare function __tsn2_inotify_rm(fd: number, wd: number): void;
declare function __tsn2_inotify_read(fd: number): (number | string | null)[];
declare function __tsn2_io_watch(fd: number, events: number, cb: (events: number) => void): number;
declare function __tsn2_io_unwatch(h: number): void;
declare function __tsn2_io_ref(h: number, ref: boolean): void;
let inotifyFd = -1;
let inotifyWatch = -1;
const fsEventsByWd = new Map<number, FSEvent[]>();
let fsEventsRefd = 0;
let fsEventsActive = 0;
function fsEventsUpdate(): void {
  if (fsEventsActive === 0) {
    if (inotifyWatch >= 0) __tsn2_io_unwatch(inotifyWatch);
    inotifyWatch = -1;
    return;
  }
  if (inotifyWatch < 0) inotifyWatch = __tsn2_io_watch(inotifyFd, 1, () => fsEventsRead());
  if (inotifyWatch >= 0) __tsn2_io_ref(inotifyWatch, fsEventsRefd > 0);
}
function fsEventsRead(): void {
  const evs = __tsn2_inotify_read(inotifyFd);
  for (let i = 0; i + 2 < evs.length; i += 3) {
    const list = fsEventsByWd.get(evs[i] as number);
    if (list === undefined) continue;  // stale: no watchers left
    const ev = evs[i + 1] as number;
    const name = evs[i + 2];
    for (const h of list.slice()) {
      if (h.__wd < 0) continue;
      h.__event(ev, name === null ? pathBasename(h.__path) : (name as string));
    }
  }
}
// Node's FSEvent handle (src/fs_event_wrap.cc)
class FSEvent {
  __path = "";
  __wd = -1;
  __refd = true;
  __encoding: string = "utf8";
  onchange: ((status: number, eventType: string, filename: string | Buffer) => void) | null = null;
  start(path: string, persistent: boolean, encoding: string): number {
    if (inotifyFd < 0) {
      const fd = __tsn2_inotify_init();
      if (fd < 0) return fd;
      inotifyFd = fd;
    }
    const wd = __tsn2_inotify_add(inotifyFd, path);
    if (wd < 0) return wd;
    this.__path = path;
    this.__wd = wd;
    this.__refd = persistent;
    this.__encoding = encoding;
    let list = fsEventsByWd.get(wd);
    if (list === undefined) {
      list = [];
      fsEventsByWd.set(wd, list);
    }
    list.push(this);
    fsEventsActive++;
    if (persistent) fsEventsRefd++;
    fsEventsUpdate();
    return 0;
  }
  __event(ev: number, name: string): void {
    const type = ev & 2 ? "rename" : "change";
    const filename = this.__encoding === "buffer" ? Buffer.from(name) : this.__encoding === "utf8" || this.__encoding === "utf-8" ? name : Buffer.from(name).toString(this.__encoding as BufferEncoding);
    if (this.onchange) this.onchange(0, type, filename);
  }
  close(): void {
    if (this.__wd < 0) return;
    const list = fsEventsByWd.get(this.__wd);
    if (list !== undefined) {
      const i = list.indexOf(this);
      if (i >= 0) list.splice(i, 1);
      if (list.length === 0) {
        fsEventsByWd.delete(this.__wd);
        __tsn2_inotify_rm(inotifyFd, this.__wd);
      }
    }
    this.__wd = -1;
    fsEventsActive--;
    if (this.__refd) fsEventsRefd--;
    fsEventsUpdate();
  }
  ref(): void {
    if (this.__refd) return;
    this.__refd = true;
    if (this.__wd >= 0) {
      fsEventsRefd++;
      fsEventsUpdate();
    }
  }
  unref(): void {
    if (!this.__refd) return;
    this.__refd = false;
    if (this.__wd >= 0) {
      fsEventsRefd--;
      fsEventsUpdate();
    }
  }
}
function pathBasename(p: string): string {
  const i = p.lastIndexOf("/");
  return i < 0 ? p : p.slice(i + 1);
}
export class FSWatcher extends EventEmitter {
  _handle: FSEvent | null;
  constructor() {
    super();
    this._handle = new FSEvent();
    this._handle.onchange = (status: number, eventType: string, filename: string | Buffer): void => {
      this.emit("change", eventType, filename);
    };
  }
  __start(filename: string, persistent: boolean, encoding: string): void {
    if (this._handle === null) return;
    const err = this._handle.start(filename, persistent, encoding);
    if (err) {
      try {
        __tsn2_uv_throw(-err, "watch", filename);
      } catch (e) {
        const ex = e as Error & { filename?: string };
        if (err === -28) {
          ex.message = `ENOSPC: inotify limit reached, watch '${filename}'`;
          ex.stack = `Error: ${ex.message}`;
        }
        ex.filename = filename;
        throw ex;
      }
    }
  }
  close(): void {
    if (this._handle === null) return;
    this._handle.close();
    this._handle = null;
    process.nextTick(() => this.emit("close"));
  }
  ref(): this {
    if (this._handle) this._handle.ref();
    return this;
  }
  unref(): this {
    if (this._handle) this._handle.unref();
    return this;
  }
}
export function watch(filename: unknown, options?: unknown, listener?: unknown): FSWatcher {
  let l = listener;
  let o: unknown = options;
  if (typeof o === "function") {
    l = o;
    o = undefined;
  }
  let opts: { persistent?: boolean; recursive?: boolean; encoding?: string; signal?: unknown } = {};
  if (o === undefined || o === null) opts = {};
  else if (typeof o === "string") opts = { encoding: o };
  else if (typeof o === "object") opts = Object.assign({}, o);
  else throw invalidArgType("options", "string or an instance of Object", o);
  if (opts.encoding !== undefined && opts.encoding !== "buffer" && normalizeEncoding(opts.encoding) === undefined) {
    throw invalidArgValue("encoding", opts.encoding, "is invalid encoding");
  }
  const persistent = opts.persistent === undefined ? true : opts.persistent;
  const path = pathOf(filename, "filename");
  if (opts.recursive) __tsn2_unsupported("fs.watch with recursive: true");
  const signal = opts.signal as AbortSignal | undefined;
  validateAbortSignal(signal, "options.signal");
  const watcher = new FSWatcher();
  watcher.__start(path, persistent, opts.encoding === undefined ? "utf8" : opts.encoding);
  if (l) watcher.addListener("change", l as (...a: any[]) => void);
  // Node v24.22.2 lib/fs.js watch: let callers attach close handlers even
  // when the signal was already aborted. Manual close detaches the listener.
  if (signal !== undefined) {
    if (signal.aborted) process.nextTick(() => watcher.close());
    else {
      const listener = addAbortListener(signal, () => watcher.close());
      watcher.once("close", () => listener[Symbol.dispose]());
    }
  }
  return watcher;
}
// ---- fs.glob (Node's lib/internal/fs/glob.js v24.22.2, ported; the matcher is internal/glob.ts) ----
function validateStringArray(value: unknown, name: string): void {
  if (!Array.isArray(value)) throw invalidArgType(name, "string[]", value);
  for (let i = 0; i < value.length; i++) validateString(value[i], `${name}[${i}]`);
}
function validateStringArrayOrFunction(value: unknown, name: string): void {
  if (Array.isArray(value)) {
    for (let i = 0; i < value.length; i++) {
      if (typeof value[i] !== "string") throw invalidArgType(`${name}[${i}]`, "string", value[i]);
    }
    return;
  }
  if (typeof value !== "function") throw invalidArgType(name, "string[] or function", value);
}
// toPathIfFileURL (internal/url.js): a file: URL becomes its path, anything else passes through
function toPathIfFileURL(p: unknown): unknown {
  if (p !== null && typeof p === "object" && typeof (p as { href?: unknown }).href === "string") {
    return pathFromFileURL(p as { protocol: string; hostname: string; pathname: string });
  }
  return p;
}
function getDirentSync(path: string): Dirent | null {
  let stat: Stats;
  try {
    stat = lstatSync(path) as Stats;
  } catch {
    return null;
  }
  return direntFromStats(pathBasename(path), stat, pathDirname(path));
}
async function getDirent(path: string): Promise<Dirent | null> {
  let stat: Stats;
  try {
    stat = lstatSync(path) as Stats;
  } catch {
    return null;
  }
  return direntFromStats(pathBasename(path), stat, pathDirname(path));
}
function createGlobMatcher(pattern: string, options: Record<string, unknown> = {}): Minimatch {
  const opts: Record<string, unknown> = {
    nocase: isDarwin,
    windowsPathsNoEscape: true,
    nonegate: true,
    nocomment: true,
    optimizationLevel: 2,
    platform: "posix",
    nocaseMagicOnly: true,
  };
  for (const k of Object.keys(options)) opts[k] = options[k];
  return new Minimatch(pattern, opts);
}
function cloneSet(values: Set<number>): Set<number> {
  const cloned = new Set<number>();
  for (const value of values) cloned.add(value);
  return cloned;
}
type GlobPart = string | RegExp | typeof GLOBSTAR | false;
type GlobStat = Dirent | null;
class GlobCache {
  #cache = new Map<string, Set<string>>();
  #statsCache = new Map<string, Promise<GlobStat> | GlobStat>();
  #followStatsCache = new Map<string, Promise<Stats | null> | Stats | null>();
  #readdirCache = new Map<string, Promise<Dirent[]> | Dirent[]>();
  #realpathCache = new Map<string, Promise<string | null> | string | null>();
  stat(path: string): Promise<GlobStat> | GlobStat {
    const cached = this.#statsCache.get(path);
    if (cached) return cached;
    const promise = getDirent(path);
    this.#statsCache.set(path, promise);
    return promise;
  }
  statSync(path: string): GlobStat {
    const cached = this.#statsCache.get(path);
    if (cached && !(cached instanceof Promise)) return cached;
    const val = getDirentSync(path);
    this.#statsCache.set(path, val);
    return val;
  }
  followStat(path: string): Promise<Stats | null> | Stats | null {
    const cached = this.#followStatsCache.get(path);
    if (cached) return cached;
    const promise = Promise.resolve().then((): Stats | null => {
      try {
        return statSync(path) as Stats;
      } catch {
        return null;
      }
    });
    this.#followStatsCache.set(path, promise);
    return promise;
  }
  followStatSync(path: string): Stats | null {
    const cached = this.#followStatsCache.get(path);
    if (cached && !(cached instanceof Promise)) return cached;
    let val: Stats | null;
    try {
      val = statSync(path) as Stats;
    } catch {
      val = null;
    }
    this.#followStatsCache.set(path, val);
    return val;
  }
  realpath(path: string): Promise<string | null> | string | null {
    const cached = this.#realpathCache.get(path);
    if (cached) return cached;
    const promise = Promise.resolve().then((): string | null => {
      try {
        return realpathSync(path);
      } catch {
        return null;
      }
    });
    this.#realpathCache.set(path, promise);
    return promise;
  }
  realpathSync(path: string): string | null {
    const cached = this.#realpathCache.get(path);
    if (cached && !(cached instanceof Promise)) return cached;
    let val: string | null;
    try {
      val = realpathSync(path);
    } catch {
      val = null;
    }
    this.#realpathCache.set(path, val);
    return val;
  }
  addToStatCache(path: string, val: Dirent): void {
    this.#statsCache.set(path, val);
  }
  async readdir(path: string): Promise<Dirent[]> {
    const cached = this.#readdirCache.get(path);
    if (cached !== undefined) return await cached;
    const promise = Promise.resolve().then((): Dirent[] => {
      try {
        return readdirSync(path, { withFileTypes: true }) as Dirent[];
      } catch {
        return [];
      }
    });
    this.#readdirCache.set(path, promise);
    return promise;
  }
  readdirSync(path: string): Dirent[] {
    const cached = this.#readdirCache.get(path);
    if (cached !== undefined) return cached as Dirent[];
    let val: Dirent[];
    try {
      val = readdirSync(path, { withFileTypes: true }) as Dirent[];
    } catch {
      val = [];
    }
    this.#readdirCache.set(path, val);
    return val;
  }
  add(path: string, pattern: GlobPattern): boolean {
    let cache = this.#cache.get(path);
    if (!cache) {
      cache = new Set<string>();
      this.#cache.set(path, cache);
    }
    const originalSize = cache.size;
    for (const index of pattern.indexes) cache.add(pattern.cacheKey(index));
    return cache.size !== originalSize + pattern.indexes.size;
  }
  seen(path: string, pattern: GlobPattern, index: number): boolean {
    const c = this.#cache.get(path);
    return c !== undefined && c.has(pattern.cacheKey(index));
  }
}
class GlobPattern {
  #pattern: GlobPart[];
  #globStrings: string[];
  indexes: Set<number>;
  symlinks: Set<number>;
  realpaths: Set<number>;
  last: number;
  constructor(pattern: GlobPart[], globStrings: string[], indexes: Set<number>, symlinks: Set<number>, realpaths: Set<number> = new Set<number>()) {
    this.#pattern = pattern;
    this.#globStrings = globStrings;
    this.indexes = indexes;
    this.symlinks = symlinks;
    this.realpaths = realpaths;
    this.last = pattern.length - 1;
  }
  isLast(isDirectory: boolean): boolean {
    return this.indexes.has(this.last) ||
      (this.at(-1) === "" && isDirectory && this.indexes.has(this.last - 1) && this.at(-2) === GLOBSTAR);
  }
  isFirst(): boolean {
    return this.indexes.has(0);
  }
  get hasSeenSymlinks(): boolean {
    for (const i of Array.from(this.indexes)) if (!this.symlinks.has(i)) return true;
    return false;
  }
  at(index: number): GlobPart {
    // Array.prototype.at: a negative index counts back from the end
    return index < 0 ? this.#pattern[this.#pattern.length + index] : this.#pattern[index];
  }
  child(indexes: Set<number>, symlinks: Set<number> = new Set<number>(), realpaths: Set<number> = this.realpaths): GlobPattern {
    return new GlobPattern(this.#pattern, this.#globStrings, indexes, symlinks, realpaths);
  }
  test(index: number, path: string): boolean {
    if (index > this.#pattern.length) return false;
    const pattern = this.#pattern[index];
    if (pattern === GLOBSTAR) return true;
    if (typeof pattern === "string") return pattern === path;
    if (typeof pattern === "object" && typeof (pattern as RegExp).test === "function") return (pattern as RegExp).test(path);
    return false;
  }
  cacheKey(index: number): string {
    let key = "";
    for (let i = index; i < this.#globStrings.length; i++) {
      key += this.#globStrings[i];
      if (i !== this.#globStrings.length - 1) key += "/";
    }
    return key;
  }
}
class GlobResultSet extends Set<string> {
  #root = ".";
  #isExcluded = (): boolean => false;
  setup(root: string, isExcludedFn: (value: string) => boolean): void {
    this.#root = root;
    this.#isExcluded = isExcludedFn;
  }
  add(value: string): boolean {
    if (this.#isExcluded(pathResolve(this.#root, value))) return false;
    return super.add(value);
  }
}
class Glob {
  #root: string;
  #exclude: ((entry: unknown) => boolean) | undefined;
  #cache = new GlobCache();
  #results = new GlobResultSet();
  #queue: { path: string; patterns: GlobPattern[] }[] = [];
  #subpatterns = new Map<string, GlobPattern[]>();
  #patterns: GlobPattern[];
  #withFileTypes: boolean;
  #followSymlinks = false;
  #isExcluded = (): boolean => false;
  matchers: Minimatch[];
  constructor(pattern: unknown, options: Record<string, unknown> = {}) {
    validateObject(options, "options");
    const exclude = options.exclude;
    const cwd = options.cwd;
    const followSymlinks = options.followSymlinks;
    this.#root = (toPathIfFileURL(cwd) ?? ".") as string;
    if (followSymlinks != null) {
      if (typeof followSymlinks !== "boolean") throw invalidArgType("options.followSymlinks", "boolean", followSymlinks);
      this.#followSymlinks = followSymlinks;
    }
    this.#withFileTypes = !!options.withFileTypes;
    if (exclude != null) {
      validateStringArrayOrFunction(exclude, "options.exclude");
      if (Array.isArray(exclude)) {
        const matchers = (exclude as string[])
          .map((p) => pathResolve(this.#root, p))
          .map((p) => createGlobMatcher(p, { nocaseMagicOnly: false }));
        this.#isExcluded = (value: string) => matchers.some((matcher) => matcher.match(value));
        this.#results.setup(this.#root, this.#isExcluded);
      } else {
        this.#exclude = exclude as (entry: unknown) => boolean;
      }
    }
    let patterns: string[];
    if (typeof pattern === "object" && pattern !== null) {
      validateStringArray(pattern, "patterns");
      patterns = pattern as unknown as string[];
    } else {
      validateString(pattern, "patterns");
      patterns = [pattern as string];
    }
    this.matchers = patterns.map((p) => createGlobMatcher(p));
    this.#patterns = this.matchers.flatMap((matcher) =>
      matcher.set.map((parts, i) => new GlobPattern(parts, matcher.globParts[i], new Set<number>([0]), new Set<number>())));
  }
  globSync(): (string | Dirent)[] {
    this.#queue.push({ path: ".", patterns: this.#patterns });
    while (this.#queue.length > 0) {
      const item = this.#queue.pop() as { path: string; patterns: GlobPattern[] };
      for (let i = 0; i < item.patterns.length; i++) {
        this.#addSubpatterns(item.path, item.patterns[i]);
      }
      this.#subpatterns.forEach((patterns, path) => this.#queue.push({ path, patterns }));
      this.#subpatterns.clear();
    }
    return this.#withFileTypes
      ? Array.from(this.#results, (path) => this.#cache.statSync(pathIsAbsolute(path) ? path : pathJoin(this.#root, path))) as (string | Dirent)[]
      : Array.from(this.#results);
  }
  #isDirectorySync(path: string, stat: GlobStat, pattern: GlobPattern): boolean {
    if (stat !== null && stat.isDirectory()) return true;
    if (stat === null || !stat.isSymbolicLink()) return false;
    if (this.#followSymlinks) {
      const st = this.#cache.followStatSync(path);
      return st !== null && st.isDirectory();
    }
    return pattern.hasSeenSymlinks;
  }
  async #isDirectory(path: string, stat: GlobStat, pattern: GlobPattern): Promise<boolean> {
    if (stat !== null && stat.isDirectory()) return true;
    if (stat === null || !stat.isSymbolicLink()) return false;
    if (this.#followSymlinks) {
      const st = await this.#cache.followStat(path);
      return st !== null && st.isDirectory();
    }
    return pattern.hasSeenSymlinks;
  }
  #nextRealpathsSync(path: string, isDirectory: boolean, pattern: GlobPattern): Set<number> {
    if (!this.#followSymlinks || !isDirectory) return pattern.realpaths;
    const real = this.#cache.realpathSync(path);
    if (real === null) return pattern.realpaths;
    const realpaths = cloneSet(pattern.realpaths);
    realpaths.add(real);
    return realpaths;
  }
  async #nextRealpaths(path: string, isDirectory: boolean, pattern: GlobPattern): Promise<Set<number>> {
    if (!this.#followSymlinks || !isDirectory) return pattern.realpaths;
    const real = await this.#cache.realpath(path);
    if (real === null) return pattern.realpaths;
    const realpaths = cloneSet(pattern.realpaths);
    realpaths.add(real);
    return realpaths;
  }
  async #isCyclic(path: string, isDirectory: boolean, pattern: GlobPattern): Promise<boolean> {
    if (!this.#followSymlinks || !isDirectory) return false;
    const real = await this.#cache.realpath(path);
    return real !== null && pattern.realpaths.has(real);
  }
  #isCyclicSync(path: string, isDirectory: boolean, pattern: GlobPattern): boolean {
    if (!this.#followSymlinks || !isDirectory) return false;
    const real = this.#cache.realpathSync(path);
    return real !== null && pattern.realpaths.has(real);
  }
  #addSubpattern(path: string, pattern: GlobPattern): void {
    if (this.#isExcluded(path)) return;
    const fullpath = pathResolve(this.#root, path);
    if (this.#isExcluded(`${fullpath}/`) && (this.#cache.statSync(fullpath) as Dirent).isDirectory()) {
      return;
    }
    if (this.#exclude) {
      if (this.#withFileTypes) {
        const stat = this.#cache.statSync(path);
        if (stat !== null) {
          if (this.#exclude(stat)) return;
        }
      } else if (this.#exclude(path)) {
        return;
      }
    }
    if (!this.#subpatterns.has(path)) {
      this.#subpatterns.set(path, [pattern]);
    } else {
      (this.#subpatterns.get(path) as GlobPattern[]).push(pattern);
    }
  }
  #addSubpatterns(path: string, pattern: GlobPattern): void {
    const seen = this.#cache.add(path, pattern);
    if (seen) return;
    const fullpath = pathResolve(this.#root, path);
    const stat = this.#cache.statSync(fullpath);
    const last = pattern.last;
    const isDirectory = this.#isDirectorySync(fullpath, stat, pattern);
    const isLast = pattern.isLast(isDirectory);
    const isFirst = pattern.isFirst();
    if (this.#isExcluded(fullpath)) return;
    if (isFirst && isWindows && typeof pattern.at(0) === "string" && (pattern.at(0) as string).endsWith(":")) {
      this.#addSubpattern(`${pattern.at(0)}\\`, pattern.child(new Set<number>([1])));
      return;
    }
    if (isFirst && pattern.at(0) === "") {
      this.#addSubpattern("/", pattern.child(new Set<number>([1])));
      return;
    }
    if (isFirst && pattern.at(0) === "..") {
      this.#addSubpattern("../", pattern.child(new Set<number>([1])));
      return;
    }
    if (isFirst && pattern.at(0) === ".") {
      this.#addSubpattern(".", pattern.child(new Set<number>([1])));
      return;
    }
    if (isLast && typeof pattern.at(-1) === "string") {
      const p = pattern.at(-1) as string;
      const st = this.#cache.statSync(pathJoin(fullpath, p));
      if (st !== null && (p || isDirectory)) {
        this.#results.add(pathJoin(path, p));
      }
      if (pattern.indexes.size === 1 && pattern.indexes.has(last)) return;
    } else if (isLast && pattern.at(-1) === GLOBSTAR &&
      (path !== "." || pattern.at(0) === "." || (last === 0 && stat !== null))) {
      this.#results.add(path);
    }
    if (!isDirectory || this.#isCyclicSync(fullpath, isDirectory, pattern)) return;
    const nextRealpaths = this.#nextRealpathsSync(fullpath, isDirectory, pattern);
    let children: Dirent[];
    const firstPattern = pattern.indexes.size === 1 ? pattern.at(pattern.indexes.values().next().value as number) : undefined;
    if (typeof firstPattern === "string") {
      const st = this.#cache.statSync(pathJoin(fullpath, firstPattern));
      if (st !== null) {
        st.name = firstPattern;
        children = [st];
      } else {
        return;
      }
    } else {
      children = this.#cache.readdirSync(fullpath);
    }
    for (let i = 0; i < children.length; i++) {
      const entry = children[i];
      const entryPath = pathJoin(path, entry.name);
      const entryFullpath = pathJoin(fullpath, entry.name);
      this.#cache.addToStatCache(entryFullpath, entry);
      let entryIsDirectory = entry.isDirectory();
      if (!entryIsDirectory && this.#followSymlinks && entry.isSymbolicLink()) {
        const st = this.#cache.followStatSync(entryFullpath);
        entryIsDirectory = st !== null && st.isDirectory();
      }
      const subPatterns = new Set<number>();
      const nSymlinks = new Set<number>();
      for (const index of Array.from(pattern.indexes)) {
        const current = pattern.at(index);
        const nextIndex = index + 1;
        const next = pattern.at(nextIndex);
        const fromSymlink = !this.#followSymlinks && pattern.symlinks.has(index);
        if (current === GLOBSTAR) {
          const isDot = entry.name[0] === ".";
          const nextMatches = pattern.test(nextIndex, entry.name);
          let nextNonGlobIndex = nextIndex;
          while (pattern.at(nextNonGlobIndex) === GLOBSTAR) {
            nextNonGlobIndex++;
          }
          const matchesDot = isDot && pattern.test(nextNonGlobIndex, entry.name);
          if ((isDot && !matchesDot) ||
            (this.#exclude && this.#exclude(this.#withFileTypes ? entry : entry.name))) {
            continue;
          }
          if (!fromSymlink && entryIsDirectory) {
            subPatterns.add(index);
          } else if (!fromSymlink && index === last) {
            this.#results.add(entryPath);
          }
          if (nextMatches && nextIndex === last && !isLast) {
            this.#results.add(entryPath);
          } else if (nextMatches && entryIsDirectory) {
            subPatterns.add(index + 2);
          }
          if ((nextMatches || pattern.at(0) === ".") &&
            entryIsDirectory && !fromSymlink) {
            subPatterns.add(nextIndex);
          }
          if (!this.#followSymlinks && entry.isSymbolicLink()) {
            nSymlinks.add(index);
          }
          if (next === ".." && entryIsDirectory) {
            const parent = pathJoin(path, "..");
            if (nextIndex < last) {
              if (!this.#subpatterns.has(path) && !this.#cache.seen(path, pattern, nextIndex + 1)) {
                this.#subpatterns.set(path, [pattern.child(new Set<number>([nextIndex + 1]))]);
              }
              if (!this.#subpatterns.has(parent) && !this.#cache.seen(parent, pattern, nextIndex + 1)) {
                this.#subpatterns.set(parent, [pattern.child(new Set<number>([nextIndex + 1]))]);
              }
            } else {
              if (!this.#cache.seen(path, pattern, nextIndex)) {
                this.#cache.add(path, pattern.child(new Set<number>([nextIndex])));
                this.#results.add(path);
              }
              if (!this.#cache.seen(path, pattern, nextIndex) || !this.#cache.seen(parent, pattern, nextIndex)) {
                this.#cache.add(parent, pattern.child(new Set<number>([nextIndex])));
                this.#results.add(parent);
              }
            }
          }
        }
        if (typeof current === "string") {
          if (pattern.test(index, entry.name) && index !== last) {
            subPatterns.add(nextIndex);
          } else if (current === "." && pattern.test(nextIndex, entry.name)) {
            if (nextIndex === last) {
              this.#results.add(entryPath);
            } else {
              subPatterns.add(nextIndex + 1);
            }
          }
        }
        if (typeof current === "object" && current !== null && pattern.test(index, entry.name)) {
          if (index === last) {
            this.#results.add(entryPath);
          } else if (entryIsDirectory) {
            subPatterns.add(nextIndex);
          }
        }
      }
      if (subPatterns.size > 0) {
        this.#addSubpattern(entryPath, pattern.child(subPatterns, nSymlinks, nextRealpaths));
      }
    }
  }
  async *glob(): AsyncGenerator<string | Dirent> {
    this.#queue.push({ path: ".", patterns: this.#patterns });
    while (this.#queue.length > 0) {
      const item = this.#queue.pop() as { path: string; patterns: GlobPattern[] };
      for (let i = 0; i < item.patterns.length; i++) {
        yield* this.#iterateSubpatterns(item.path, item.patterns[i]);
      }
      this.#subpatterns.forEach((patterns, path) => this.#queue.push({ path, patterns }));
      this.#subpatterns.clear();
    }
  }
  async *#iterateSubpatterns(path: string, pattern: GlobPattern): AsyncGenerator<string | Dirent> {
    const seen = this.#cache.add(path, pattern);
    if (seen) return;
    const fullpath = pathResolve(this.#root, path);
    const stat = await this.#cache.stat(fullpath);
    const last = pattern.last;
    const isDirectory = await this.#isDirectory(fullpath, stat, pattern);
    const isLast = pattern.isLast(isDirectory);
    const isFirst = pattern.isFirst();
    if (this.#isExcluded(fullpath)) return;
    if (isFirst && isWindows && typeof pattern.at(0) === "string" && (pattern.at(0) as string).endsWith(":")) {
      this.#addSubpattern(`${pattern.at(0)}\\`, pattern.child(new Set<number>([1])));
      return;
    }
    if (isFirst && pattern.at(0) === "") {
      this.#addSubpattern("/", pattern.child(new Set<number>([1])));
      return;
    }
    if (isFirst && pattern.at(0) === "..") {
      this.#addSubpattern("../", pattern.child(new Set<number>([1])));
      return;
    }
    if (isFirst && pattern.at(0) === ".") {
      this.#addSubpattern(".", pattern.child(new Set<number>([1])));
      return;
    }
    if (isLast && typeof pattern.at(-1) === "string") {
      const p = pattern.at(-1) as string;
      const st = await this.#cache.stat(pathJoin(fullpath, p));
      if (st !== null && (p || isDirectory)) {
        const result = pathJoin(path, p);
        if (!this.#results.has(result)) {
          if (this.#results.add(result)) {
            yield this.#withFileTypes ? st : result;
          }
        }
      }
      if (pattern.indexes.size === 1 && pattern.indexes.has(last)) return;
    } else if (isLast && pattern.at(-1) === GLOBSTAR &&
      (path !== "." || pattern.at(0) === "." || (last === 0 && stat !== null))) {
      if (!this.#results.has(path)) {
        if (this.#results.add(path)) {
          yield this.#withFileTypes ? stat : path;
        }
      }
    }
    if (!isDirectory || await this.#isCyclic(fullpath, isDirectory, pattern)) return;
    const nextRealpaths = await this.#nextRealpaths(fullpath, isDirectory, pattern);
    let children: Dirent[];
    const firstPattern = pattern.indexes.size === 1 ? pattern.at(pattern.indexes.values().next().value as number) : undefined;
    if (typeof firstPattern === "string") {
      const st = await this.#cache.stat(pathJoin(fullpath, firstPattern));
      if (st !== null) {
        st.name = firstPattern;
        children = [st];
      } else {
        return;
      }
    } else {
      children = await this.#cache.readdir(fullpath);
    }
    for (let i = 0; i < children.length; i++) {
      const entry = children[i];
      const entryPath = pathJoin(path, entry.name);
      const entryFullpath = pathJoin(fullpath, entry.name);
      this.#cache.addToStatCache(entryFullpath, entry);
      let entryIsDirectory = entry.isDirectory();
      if (!entryIsDirectory && this.#followSymlinks && entry.isSymbolicLink()) {
        const st = await this.#cache.followStat(entryFullpath);
        entryIsDirectory = st !== null && st.isDirectory();
      }
      const subPatterns = new Set<number>();
      const nSymlinks = new Set<number>();
      for (const index of Array.from(pattern.indexes)) {
        const current = pattern.at(index);
        const nextIndex = index + 1;
        const next = pattern.at(nextIndex);
        const fromSymlink = !this.#followSymlinks && pattern.symlinks.has(index);
        if (current === GLOBSTAR) {
          const isDot = entry.name[0] === ".";
          const nextMatches = pattern.test(nextIndex, entry.name);
          let nextNonGlobIndex = nextIndex;
          while (pattern.at(nextNonGlobIndex) === GLOBSTAR) {
            nextNonGlobIndex++;
          }
          const matchesDot = isDot && pattern.test(nextNonGlobIndex, entry.name);
          if ((isDot && !matchesDot) ||
            (this.#exclude && this.#exclude(this.#withFileTypes ? entry : entry.name))) {
            continue;
          }
          if (!fromSymlink && entryIsDirectory) {
            subPatterns.add(index);
          } else if (!fromSymlink && index === last) {
            if (!this.#results.has(entryPath)) {
              if (this.#results.add(entryPath)) {
                yield this.#withFileTypes ? entry : entryPath;
              }
            }
          }
          if (nextMatches && nextIndex === last && !isLast) {
            if (!this.#results.has(entryPath)) {
              if (this.#results.add(entryPath)) {
                yield this.#withFileTypes ? entry : entryPath;
              }
            }
          } else if (nextMatches && entryIsDirectory) {
            subPatterns.add(index + 2);
          }
          if ((nextMatches || pattern.at(0) === ".") &&
            entryIsDirectory && !fromSymlink) {
            subPatterns.add(nextIndex);
          }
          if (!this.#followSymlinks && entry.isSymbolicLink()) {
            nSymlinks.add(index);
          }
          if (next === ".." && entryIsDirectory) {
            const parent = pathJoin(path, "..");
            if (nextIndex < last) {
              if (!this.#subpatterns.has(path) && !this.#cache.seen(path, pattern, nextIndex + 1)) {
                this.#subpatterns.set(path, [pattern.child(new Set<number>([nextIndex + 1]))]);
              }
              if (!this.#subpatterns.has(parent) && !this.#cache.seen(parent, pattern, nextIndex + 1)) {
                this.#subpatterns.set(parent, [pattern.child(new Set<number>([nextIndex + 1]))]);
              }
            } else {
              if (!this.#cache.seen(path, pattern, nextIndex)) {
                this.#cache.add(path, pattern.child(new Set<number>([nextIndex])));
                if (!this.#results.has(path)) {
                  if (this.#results.add(path)) {
                    yield this.#withFileTypes ? this.#cache.statSync(fullpath) : path;
                  }
                }
              }
              if (!this.#cache.seen(path, pattern, nextIndex) || !this.#cache.seen(parent, pattern, nextIndex)) {
                this.#cache.add(parent, pattern.child(new Set<number>([nextIndex])));
                if (!this.#results.has(parent)) {
                  if (this.#results.add(parent)) {
                    yield this.#withFileTypes ? this.#cache.statSync(pathJoin(this.#root, parent)) : parent;
                  }
                }
              }
            }
          }
        }
        if (typeof current === "string") {
          if (pattern.test(index, entry.name) && index !== last) {
            subPatterns.add(nextIndex);
          } else if (current === "." && pattern.test(nextIndex, entry.name)) {
            if (nextIndex === last) {
              if (!this.#results.has(entryPath)) {
                if (this.#results.add(entryPath)) {
                  yield this.#withFileTypes ? entry : entryPath;
                }
              }
            } else {
              subPatterns.add(nextIndex + 1);
            }
          }
        }
        if (typeof current === "object" && current !== null && pattern.test(index, entry.name)) {
          if (index === last) {
            if (!this.#results.has(entryPath)) {
              if (this.#results.add(entryPath)) {
                yield this.#withFileTypes ? entry : entryPath;
              }
            }
          } else if (entryIsDirectory) {
            subPatterns.add(nextIndex);
          }
        }
      }
      if (subPatterns.size > 0) {
        this.#addSubpattern(entryPath, pattern.child(subPatterns, nSymlinks, nextRealpaths));
      }
    }
  }
}
export function globSync(pattern: unknown, options?: unknown): (string | Dirent)[] {
  return new Glob(pattern, (options ?? {}) as Record<string, unknown>).globSync();
}
// the shared synchronous walk; fs.glob's callback form and fs.promises.glob both run it (its result order and dedup match
// Node's async walk)
export function __globImpl(pattern: unknown, options?: unknown): (string | Dirent)[] {
  return new Glob(pattern, (options ?? {}) as Record<string, unknown>).globSync();
}
// fs.promises.glob: Node returns the Glob's own async generator (lazy, yields in walk order)
export function __globAsync(pattern: unknown, options?: unknown): AsyncGenerator<string | Dirent> {
  return new Glob(pattern, (options ?? {}) as Record<string, unknown>).glob();
}
export function glob(pattern: unknown, options: unknown, callback: unknown): void {
  if (typeof options === "function") {
    callback = options;
    options = undefined;
  }
  const cb = maybeCallback(callback);
  // validate options and patterns synchronously, like Node's `new Glob(...)` before the async walk starts
  const g = new Glob(pattern, (options ?? {}) as Record<string, unknown>);
  setImmediate(() => {
    let result: (string | Dirent)[];
    try {
      result = g.globSync();
    } catch (e) {
      cb(e);
      return;
    }
    cb(null, result);
  });
}

// ---- the callback forms (lib/fs.js): whole-file reads and writes complete in the poll phase.
// Calls using later() still run their synchronous twin and deliver via setImmediate. Argument errors
// (ERR_* codes, thrown before Node dispatches the request) are thrown synchronously; system errors (uvException, which
// has a syscall) go to the callback. The callback is Node's `cb` argument (maybeCallback). ----
type FsCb = (...args: any[]) => void;
function maybeCallback(cb: unknown): FsCb {
  if (typeof cb !== "function") throw invalidArgType("cb", "function", cb);
  return cb as FsCb;
}
// the callback is the last argument; what comes before it are the optional arguments given
function splitCb(rest: unknown[]): [FsCb, unknown[]] {
  return [maybeCallback(rest[rest.length - 1]), rest.slice(0, rest.length - 1)];
}
function isSystemError(e: unknown): boolean {
  return e !== null && typeof e === "object" && typeof (e as { syscall?: unknown }).syscall === "string";
}
// run the work now; report on a later turn: (err) or (null, ...results)
function later(cb: FsCb, work: () => unknown[] | undefined): void {
  let res: unknown[] | undefined;
  try {
    res = work();
  } catch (e) {
    if (!isSystemError(e)) throw e;
    setImmediate(() => cb(e));
    return;
  }
  setImmediate(() => {
    if (res === undefined) cb(null);
    else cb(null, ...res);
  });
}
export function access(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => {
    accessSync(path, a[0] as number | undefined);
    return undefined;
  });
}
export function exists(path: unknown, callback: unknown): void {
  const cb = maybeCallback(callback);
  const r = existsSync(path);
  setImmediate(() => cb(r));
}
// Keep option parsing and encoding on the JS thread. A successful submission
// owns its input bytes and calls finish exactly once, including on abort.
function fileRequest(file: PathLike | number, options: unknown, flag: string, data: unknown, cb: FsCb): void {
  const reading = flag === "r";
  const enc = encodingOf(options, reading ? null : "utf8");
  if (enc !== null && !(reading && enc === "buffer")) checkTextEncoding(enc);
  const text = reading && enc !== null && enc !== "buffer" && isUtf8(enc);
  const bytes = reading ? (text ? null : undefined) : dataBytes(data, enc);
  // Node only dispatches int32 arguments as descriptors. A fractional or
  // wrapping number must never reach the native ToInt32 conversion.
  const fd = typeof file === "number" && Number.isInteger(file) && file >= -2147483648 && file <= 2147483647;
  const flags = fd ? 0 : stringToFlags(optionOf(options, "flag", flag), "flags");
  const mode = fd || reading ? 0o666 : modeOf(optionOf(options, "mode", undefined), 0o666);
  const path = fd ? checkInt(file, "fd", 0, 2147483647) : pathOf(file, "path");
  const flush = reading ? false : optionOf<unknown>(options, "flush", false);
  if (typeof flush !== "boolean") throw invalidArgType("options.flush", "boolean", flush);
  const signal = optionOf<AbortSignal | undefined>(options, "signal", undefined);
  validateAbortSignal(signal, "options.signal");
  if (signal?.aborted) {
    cb(new AbortError(undefined, signal.reason));
    return;
  }
  let token = 0;
  let listener: Disposable | undefined;
  const finish = (err: unknown, result: any): void => {
    if (listener !== undefined) listener[Symbol.dispose]();
    if (signal?.aborted) {
      cb(new AbortError(undefined, signal.reason));
    } else if (err) {
      cb(err);
    } else if (!reading) {
      cb(null);
    } else if (typeof result === "number") {
      cb(codedError("ERR_FS_FILE_TOO_LARGE", `File size (${result}) is greater than 2 GiB`));
    } else {
      let value: any;
      try {
        if (text) value = result;
        else {
          const b = Buffer.from(result);
          value = enc === null || enc === "buffer" ? b : b.toString(enc);
        }
      } catch (e) {
        cb(e);
        return;
      }
      cb(null, value);
    }
  };
  if (signal !== undefined) listener = addAbortListener(signal, () => __tsn2_fs_cancel(token));
  try {
    token = __tsn2_fs_async(path, flags, mode, bytes, flush, finish);
  } catch (e) {
    if (listener !== undefined) listener[Symbol.dispose]();
    if (!isSystemError(e)) throw e;
    setImmediate(() => cb(e));
    return;
  }
  if (token === 0) {
    // Embedded libraries have no descriptor poll phase. Preserve their
    // synchronous I/O with deferred notification on the host's next step.
    if (listener !== undefined) listener[Symbol.dispose]();
    later(cb, () => {
      if (reading) return [readFileSync(file, options)];
      writeAll(file, data, options, flag, "fs.writeFile");
      return undefined;
    });
  }
}
export function readFile(path: PathLike | number, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  fileRequest(path, a[0], "r", undefined, cb);
}
export function writeFile(file: PathLike | number, data: unknown, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  fileRequest(file, a[0], "w", data, cb);
}
export function appendFile(file: PathLike | number, data: unknown, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  fileRequest(file, a[0], "a", data, cb);
}
export function open(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [openSync(path, a[0] as string | number | undefined, a[1] as string | number | undefined)]);
}
// close(fd[, cb]): Node's default callback rethrows an error
export function close(fd: number, callback?: unknown): void {
  const cb: FsCb = callback === undefined ? (err: unknown) => {
    if (err) throw err;
  } : maybeCallback(callback);
  later(cb, () => {
    closeSync(fd);
    return undefined;
  });
}
export function fsync(fd: number, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    fsyncSync(fd);
    return undefined;
  });
}
export function fdatasync(fd: number, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    fdatasyncSync(fd);
    return undefined;
  });
}
export function fchmod(fd: number, mode: string | number, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    fchmodSync(fd, mode);
    return undefined;
  });
}
export function fchown(fd: number, uid: number, gid: number, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    fchownSync(fd, uid, gid);
    return undefined;
  });
}
export function ftruncate(fd: number, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => {
    ftruncateSync(fd, a[0] as number | undefined);
    return undefined;
  });
}
export function truncate(path: PathLike | number, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => {
    truncateSync(path, a[0] as number | undefined);
    return undefined;
  });
}
export function futimes(fd: number, atime: unknown, mtime: unknown, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    futimesSync(fd, atime, mtime);
    return undefined;
  });
}
export function utimes(path: PathLike, atime: unknown, mtime: unknown, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    utimesSync(path, atime, mtime);
    return undefined;
  });
}
export function lutimes(path: PathLike, atime: unknown, mtime: unknown, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    lutimesSync(path, atime, mtime);
    return undefined;
  });
}
// read(fd, buffer, offset, length, position, cb) / read(fd, buffer[, options], cb) / read(fd[, options], cb):
// cb(err, bytesRead, buffer)
export function read(fd: number, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  let buffer = a[0];
  let args = a.slice(1);
  if (buffer === undefined || (buffer !== null && typeof buffer === "object" && !ArrayBuffer.isView(buffer))) {
    // the options form: { buffer = Buffer.alloc(16384), offset = 0, length = buffer.byteLength - offset, position = null }
    const o = (buffer ?? {}) as { buffer?: unknown; offset?: unknown; length?: unknown; position?: unknown };
    buffer = o.buffer ?? Buffer.alloc(16384);
    const off = o.offset ?? 0;
    args = [off, o.length ?? (buffer as Uint8Array).byteLength - (off as number), o.position ?? null];
  }
  later(cb, () => [readSync(fd, buffer, args[0], args[1], args[2]), buffer]);
}
// write(fd, buffer[, offset[, length[, position]]], cb) / write(fd, string[, position[, encoding]], cb):
// cb(err, bytesWritten, buffer or string)
export function write(fd: number, data: unknown, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [writeSync(fd, data, a[0], a[1], a[2]), data]);
}
// Node v24.22.2 lib/fs.js readv / readvSync. Use one read even on a pipe:
// a second read after a short one could block waiting for the next message.
export function readvSync(fd: number, buffers: unknown, position?: unknown): number {
  checkBuffers(buffers);
  checkInt(fd, "fd", 0, 2147483647);
  if (buffers.length === 1) return readSync(fd, buffers[0], 0, buffers[0].byteLength, position);
  let length = 0;
  for (const view of buffers) length += view.byteLength;
  if (!length) return 0;
  const bytes = Buffer.allocUnsafe(length);
  const n = readSync(fd, bytes, 0, length, position);
  let offset = 0;
  for (const view of buffers) {
    if (offset >= n) break;
    const count = Math.min(view.byteLength, n - offset);
    dataBytes(view, null).set(bytes.subarray(offset, offset + count));
    offset += count;
  }
  return n;
}
export function readv(fd: number, buffers: unknown, position: unknown, callback?: unknown): void {
  checkInt(fd, "fd", 0, 2147483647);
  checkBuffers(buffers);
  const cb = maybeCallback(callback || position);
  later((err: unknown, n?: unknown) => cb(err, n || 0, buffers), () => [readvSync(fd, buffers, position)]);
}

// writevSync(fd, buffers[, position]) / writev(fd, buffers[, position], cb): one write(2) of the buffers' bytes in order;
// cb(err, bytesWritten, buffers)
function checkBuffers(buffers: unknown): asserts buffers is ArrayBufferView[] {
  if (Array.isArray(buffers) && buffers.every((b) => ArrayBuffer.isView(b))) return;
  throw codedTypeError("ERR_INVALID_ARG_TYPE", `The "buffers" argument must be an ArrayBufferView[]. ${describeReceived(buffers)}`);
}
export function writevSync(fd: number, buffers: unknown, position?: unknown): number {
  checkBuffers(buffers);
  if (buffers.length === 0) return 0;
  const all = buffers.length === 1 ? dataBytes(buffers[0], null) : Buffer.concat(buffers.map((b) => dataBytes(b, null)));
  return __tsn2_fs_write_from(fd, all, 0, all.length, typeof position === "number" ? position : -1);
}
export function writev(fd: number, buffers: unknown, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  checkBuffers(buffers);
  later((err: unknown, n?: unknown) => cb(err, n || 0, buffers), () => [writevSync(fd, buffers, a[0])]);
}
export function stat(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [statSync(path, a[0])]);
}
export function lstat(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [lstatSync(path, a[0])]);
}
export function fstat(fd: number, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [fstatSync(fd, a[0])]);
}
export function statfs(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [statfsSync(path, a[0])]);
}
// mkdir(path[, options], cb): the first directory created goes to the callback only with recursive
export function mkdir(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  const recursive = optionOf(a[0], "recursive", false);
  later(cb, () => {
    const first = mkdirSync(path, a[0]);
    return recursive ? [first] : undefined;
  });
}
export function mkdtemp(prefix: string, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [mkdtempSync(prefix, a[0])]);
}
export function rmdir(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => {
    rmdirSync(path, a[0]);
    return undefined;
  });
}
export function rm(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => {
    __rmImpl(path, a[0], false);
    return undefined;
  });
}
export function readdir(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [readdirSync(path, a[0])]);
}
export function opendir(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [opendirSync(path, a[0])]);
}
export function unlink(path: PathLike, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    unlinkSync(path);
    return undefined;
  });
}
export function rename(oldPath: PathLike, newPath: PathLike, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    renameSync(oldPath, newPath);
    return undefined;
  });
}
export function copyFile(src: PathLike, dest: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => {
    copyFileSync(src, dest, a[0] as number | undefined);
    return undefined;
  });
}
export function cp(src: PathLike, dest: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => {
    cpSync(src, dest, a[0]);
    return undefined;
  });
}
export function symlink(target: PathLike, path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => {
    symlinkSync(target, path, a[0] as string | null | undefined);
    return undefined;
  });
}
export function link(existingPath: PathLike, newPath: PathLike, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    linkSync(existingPath, newPath);
    return undefined;
  });
}
export function readlink(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [readlinkSync(path, a[0])]);
}
export function chmod(path: PathLike, mode: string | number, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    chmodSync(path, mode);
    return undefined;
  });
}
export function chown(path: PathLike, uid: number, gid: number, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    chownSync(path, uid, gid);
    return undefined;
  });
}
export function lchown(path: PathLike, uid: number, gid: number, callback: unknown): void {
  const cb = maybeCallback(callback);
  later(cb, () => {
    lchownSync(path, uid, gid);
    return undefined;
  });
}
function realpathCb(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [realpathSync(path, a[0])]);
}
function realpathNativeCb(path: PathLike, ...rest: unknown[]): void {
  const [cb, a] = splitCb(rest);
  later(cb, () => [__realpathNative(path, a[0])]);
}
export const realpath = Object.assign(realpathCb, { native: realpathNativeCb });
