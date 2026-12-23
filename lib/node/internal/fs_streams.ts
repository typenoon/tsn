// fs.ReadStream / fs.WriteStream (fs.createReadStream / createWriteStream) and process.stdin, on internal/fdstream.ts.
// Loaded on demand (src/nodelib.rs ON_DEMAND: a source file mentions createReadStream / createWriteStream / stdin) and
// registered into fs.ts / process.ts, so programs without them do not compile node:stream.
// As Node 24's lib/internal/fs/streams.js: the file is opened in _construct (then "open" (fd) and "ready"); an open failure
// destroys the stream with the error ("error", then "close"). Regular files are read from immediates. Writes are
// synchronous. A read range (start / end) reads at positions, like Node's ReadStream.
// Not supported yet: WriteStream's start, the fs option, signal, flush.
import { FdReadable, FdWritable } from "./fdstream.ts";
import type { StreamCallback } from "./streams.ts";
import { fstatSync, openSync, readSync, __setFsStreams } from "../fs.ts";
import { Buffer } from "../buffer.ts";
import { invalidArgType, outOfRange } from "./errors.ts";
import { pathFromFileURL } from "./file_url.ts";

declare function __tsn2_unsupported(what: string): never;

type StreamOptions = {
  flags?: string | number;
  encoding?: BufferEncoding | null;
  fd?: number | null;
  mode?: number;
  autoClose?: boolean;
  emitClose?: boolean;
  start?: number;
  end?: number;
  highWaterMark?: number;
  fs?: unknown;
  signal?: unknown;
  flush?: boolean;
};

function optionsOf(options: unknown, what: string): StreamOptions {
  if (options === undefined || options === null) return {};
  if (typeof options === "string") return { encoding: options as BufferEncoding };
  if (typeof options !== "object") throw invalidArgType("options", "string or an instance of Object", options);
  const o = options as StreamOptions;
  for (const k of what === "createReadStream" ? ["fs", "signal"] : ["start", "end", "fs", "signal", "flush"]) {
    if ((o as Record<string, unknown>)[k] !== undefined) __tsn2_unsupported(`fs.${what} with the option ${k}`);
  }
  return o;
}
function pathArg(p: unknown): string {
  if (typeof p === "string") return p;
  if (p !== null && typeof p === "object" && (p as { protocol?: string }).protocol === "file:") {
    return pathFromFileURL(p as { protocol: string; hostname: string; pathname: string });
  }
  throw invalidArgType("path", "string or an instance of Buffer or URL", p);
}

// Node's validateInteger(value, name, min)
function integerOption(v: unknown, name: string): number {
  if (typeof v !== "number") throw invalidArgType(name, "number", v);
  if (!Number.isInteger(v)) throw outOfRange(name, "an integer", v);
  if (v < 0 || v > Number.MAX_SAFE_INTEGER) throw outOfRange(name, `>= 0 && <= ${Number.MAX_SAFE_INTEGER}`, v);
  return v;
}

export class ReadStream extends FdReadable {
  path: string | undefined;
  flags: string | number;
  mode: number;
  pending: boolean;
  start: number | undefined;
  end: number;
  // the next read position (a start was given), else reads continue at the descriptor's position
  pos: number | undefined;
  constructor(path: unknown, options?: unknown) {
    const o = optionsOf(options, "createReadStream");
    const start = o.start === undefined ? undefined : integerOption(o.start, "start");
    let end = Infinity;
    if (o.end !== undefined && o.end !== Infinity) {
      end = integerOption(o.end, "end");
      if (start !== undefined && start > end) throw outOfRange("start", `<= "end" (here: ${end})`, start);
    }
    const fd = o.fd === undefined || o.fd === null ? -1 : o.fd;
    super(fd, {
      highWaterMark: o.highWaterMark === undefined ? 64 * 1024 : o.highWaterMark,
      encoding: o.encoding === undefined ? null : o.encoding,
      emitClose: o.emitClose !== false,
      autoDestroy: o.autoClose !== false,
    });
    this.path = fd >= 0 ? undefined : pathArg(path);
    this.flags = o.flags === undefined ? "r" : o.flags;
    this.mode = o.mode === undefined ? 0o666 : o.mode;
    this.pending = fd < 0;
    this.__closeFd = o.autoClose !== false;
    this.start = start;
    this.end = end;
    this.pos = start;
  }
  _read(n: number): void {
    if (this.start === undefined && this.end === Infinity) {
      super._read(n);
      return;
    }
    // a range: positioned reads up to end (inclusive), as Node's ReadStream._read
    const want = Math.min(this.end - (this.pos !== undefined ? this.pos : this.__bytes) + 1, n > 0 ? n : this.readableHighWaterMark);
    if (want <= 0) {
      this.push(null);
      return;
    }
    const buf = Buffer.allocUnsafeSlow(want);
    let got: number;
    try {
      got = readSync(this.__fd, buf, 0, want, this.pos === undefined ? null : this.pos);
    } catch (e) {
      this.destroy(e as Error);
      return;
    }
    if (got === 0) {
      this.push(null);
      return;
    }
    if (this.pos !== undefined) this.pos += got;
    this.__bytes += got;
    this.push(got === want ? buf : buf.subarray(0, got));
  }
  _construct(cb: StreamCallback): void {
    const opening = this.__fd < 0;
    if (opening) {
      try {
        this.__fd = openSync(this.path as string, this.flags, this.mode);
      } catch (e) {
        cb(e as Error);
        return;
      }
      this.pending = false;
    }
    // kqueue accepts regular files but need not signal again after the last byte.
    // Schedule reads until read returns zero, including for a caller-supplied fd.
    if (this.start === undefined && this.end === Infinity) {
      try {
        this.__sync = fstatSync(this.__fd).isFile();
      } catch {
        // Let the usual watch/read path report descriptor errors.
      }
    }
    if (opening) {
      this.emit("open", this.__fd);
      this.emit("ready");
    }
    cb();
  }
  get fd(): number | null {
    return this.__fd >= 0 ? this.__fd : null;
  }
  // a plain data property in Node (process.stdin's setup assigns it)
  set fd(v: number | null) {
    this.__fd = v === null ? -1 : v;
  }
  get bytesRead(): number {
    return this.__bytes;
  }
}

export class WriteStream extends FdWritable {
  path: string | undefined;
  flags: string | number;
  mode: number;
  pending: boolean;
  constructor(path: unknown, options?: unknown) {
    const o = optionsOf(options, "createWriteStream");
    const fd = o.fd === undefined || o.fd === null ? -1 : o.fd;
    super(fd, {
      highWaterMark: o.highWaterMark,
      defaultEncoding: o.encoding === undefined || o.encoding === null ? "utf8" : o.encoding,
      decodeStrings: true,
      emitClose: o.emitClose !== false,
      autoDestroy: o.autoClose !== false,
    });
    this.path = fd >= 0 ? undefined : pathArg(path);
    this.flags = o.flags === undefined ? "w" : o.flags;
    this.mode = o.mode === undefined ? 0o666 : o.mode;
    this.pending = fd < 0;
    this.__closeFd = o.autoClose !== false;
  }
  _construct(cb: StreamCallback): void {
    if (this.__fd >= 0) {
      cb();
      return;
    }
    try {
      this.__fd = openSync(this.path as string, this.flags, this.mode);
    } catch (e) {
      cb(e as Error);
      return;
    }
    this.pending = false;
    this.emit("open", this.__fd);
    this.emit("ready");
    cb();
  }
  get fd(): number | null {
    return this.__fd >= 0 ? this.__fd : null;
  }
  // a plain data property in Node (process.stdin's setup assigns it)
  set fd(v: number | null) {
    this.__fd = v === null ? -1 : v;
  }
  get bytesWritten(): number {
    return this.__bytes;
  }
}

__setFsStreams(
  (path: unknown, options?: unknown) => new ReadStream(path, options),
  (path: unknown, options?: unknown) => new WriteStream(path, options),
  ReadStream,
  WriteStream,
);
