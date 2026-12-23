// Streams on file descriptors for v2 (child process pipes; later process.stdin and fs streams). In Node this layer is C++
// (pipe_wrap under net.Socket, libuv reads); here rt/tsn2_fdio.h natives on the event loop's fd watchers (tsn2_io_watch).
// Ported from v1's FdReadable / FdWritable (lib/classes/stream.ts): reads are 64 KiB chunks pushed as Buffers while the
// stream wants data (push() true); at EOF push(null) and the descriptor is closed. FdWritable's writes are blocking and complete
// before the callback, PipeWritable's wait in the event loop; end() closes the descriptor so the reader sees EOF.
import { Duplex, Readable, Writable } from "./streams.ts";
import type { DuplexOptions, StreamCallback } from "./streams.ts";
import { Buffer } from "../buffer.ts";

declare function __tsn2_io_ref(h: number, ref: boolean): void;
declare function __tsn2_set_blocking(fd: number, on: boolean): number;
declare function __tsn2_io_watch(fd: number, events: number, cb: (events: number) => void): number;
declare function __tsn2_io_unwatch(h: number): void;
declare function __tsn2_io_modify(h: number, events: number): void;
declare function __tsn2_sock_shutdown(fd: number, how: number): number;
declare function __tsn2_fd_read_nb(fd: number, view: unknown, off: number, len: number): number;
declare function __tsn2_fd_write_all(fd: number, view: unknown, off: number, len: number): number;
declare function __tsn2_sock_write(fd: number, view: unknown, off: number, len: number): number;
declare function __tsn2_fd_pending(fd: number): number;
declare function __tsn2_fd_close(fd: number): number;
declare function __tsn2_errname(no: number): string;
declare function __tsn2_errmsg(no: number): string;

const kChunk = 65536;
declare function __tsn2_uname(): string[];
const EAGAIN = __tsn2_uname()[0] === "Darwin" ? 35 : 11;
const EIO = 5;
const EPERM = 1;

// Node's uvException for a failed system call: "CODE: description, syscall" with errno / code / syscall
export function uvError(no: number, syscall: string): Error {
  const code = __tsn2_errname(no);
  const e = new Error(`${code}: ${__tsn2_errmsg(no)}, ${syscall}`) as Error & { errno?: number; code?: string; syscall?: string };
  e.errno = -no;
  e.code = code;
  e.syscall = syscall;
  return e;
}

export class FdReadable extends Readable {
  __fd: number;
  __watch: number = -1;
  // whether to close the descriptor at EOF / destroy (process.stdin's 0 is not closed)
  __closeFd: boolean = true;
  // Regular files and descriptors refused by epoll use immediates for reads.
  __sync: boolean = false;
  __queued: boolean = false;
  __bytes: number = 0;

  constructor(fd: number, options?: DuplexOptions) {
    super(options);
    this.__fd = fd;
  }

  _read(_n: number): void {
    this.__startRead();
  }

  __watching(): boolean {
    return this.__watch >= 0;
  }

  // bytes the descriptor has ready that this stream will read (it is being read: flowing or filling its buffer)
  __pending(): number {
    return this.__watch >= 0 && this.__fd >= 0 ? __tsn2_fd_pending(this.__fd) : 0;
  }

  __startRead(): void {
    if (this.__watch >= 0 || this.__fd < 0) return;
    if (this.__sync) {
      this.__schedule();
      return;
    }
    const h = __tsn2_io_watch(this.__fd, 1, (_ev: number) => this.__onReadable());
    if (h === -EPERM) {
      this.__sync = true;
      this.__schedule();
      return;
    }
    if (h < 0) {
      this.destroy(uvError(-h, "read"));
      return;
    }
    this.__watch = h;
  }

  __schedule(): void {
    if (this.__queued) return;
    this.__queued = true;
    setImmediate(() => {
      this.__queued = false;
      this.__onReadable();
    });
  }

  // (no pause(): as with Node's pipe sockets, a paused stream goes on reading until its buffer reaches the high water mark —
  // push() false stops the watcher, the next _read starts it again. Stopping it in pause() left the stream's pending read
  // (state.reading) behind, so resume() never called _read again: a pipe paused before its first data stalled for good.)
  __stopRead(): void {
    if (this.__watch < 0) return;
    __tsn2_io_unwatch(this.__watch);
    this.__watch = -1;
  }

  __onReadable(): void {
    if (this.__fd < 0) return;
    const buf = Buffer.allocUnsafe(kChunk);
    const n = __tsn2_fd_read_nb(this.__fd, buf, 0, kChunk);
    if (n === -EAGAIN) return;
    if (n <= 0) {
      this.__release();
      // a read error ends the stream with it (EIO counts as EOF: what a hung-up terminal gives)
      if (n < 0 && n !== -EIO) {
        this.destroy(uvError(-n, "read"));
        return;
      }
      this.push(null);
      return;
    }
    this.__bytes += n;
    if (!this.push(buf.subarray(0, n))) this.__stopRead();
    else if (this.__sync) this.__schedule();
  }

  __release(): void {
    this.__stopRead();
    if (this.__fd >= 0) {
      if (this.__closeFd) __tsn2_fd_close(this.__fd);
      this.__fd = -1;
    }
  }

  _destroy(err: Error | null, cb: StreamCallback): void {
    this.__release();
    cb(err);
  }
}

export class FdWritable extends Writable {
  __fd: number;
  __closeFd: boolean = true;
  __bytes: number = 0;

  constructor(fd: number, options?: DuplexOptions) {
    super(options);
    this.__fd = fd;
  }

  _write(chunk: unknown, encoding: string, cb: StreamCallback): void {
    if (this.__fd < 0) {
      cb(uvError(9, "write"));
      return;
    }
    const b = typeof chunk === "string" ? Buffer.from(chunk, encoding as BufferEncoding) : (chunk as Buffer);
    const r = __tsn2_fd_write_all(this.__fd, b, 0, b.length);
    if (r < 0) {
      cb(uvError(-r, "write"));
      return;
    }
    this.__bytes += b.length;
    cb();
  }

  _final(cb: StreamCallback): void {
    this.__release();
    cb();
  }

  __release(): void {
    if (this.__fd >= 0) {
      if (this.__closeFd) __tsn2_fd_close(this.__fd);
      this.__fd = -1;
    }
  }

  _destroy(err: Error | null, cb: StreamCallback): void {
    this.__release();
    cb(err);
  }
}

// Node's ErrnoException, what its sockets report: "syscall CODE"
function errnoException(no: number, syscall: string): Error {
  const code = __tsn2_errname(no);
  const e = new Error(`${syscall} ${code}`) as Error & { errno?: number; code?: string; syscall?: string };
  e.errno = -no;
  e.code = code;
  e.syscall = syscall;
  return e;
}

// TypeScript's synchronous RPC channel uses these descriptors directly. Read the
// current fd from the stream so a retained handle cannot operate on a reused fd.
class PipeHandle {
  constructor(public owner: FdReadable | FdWritable) {}
  get fd(): number {
    return this.owner.__fd;
  }
  setBlocking(on: boolean): number {
    return __tsn2_set_blocking(this.fd, on);
  }
}

export class PipeReadable extends FdReadable {
  _handle: PipeHandle | null = new PipeHandle(this);
  __refed: boolean = true;

  ref(): this {
    this.__refed = true;
    if (this.__watch >= 0) __tsn2_io_ref(this.__watch, true);
    return this;
  }

  unref(): this {
    this.__refed = false;
    if (this.__watch >= 0) __tsn2_io_ref(this.__watch, false);
    return this;
  }

  __startRead(): void {
    super.__startRead();
    if (!this.__refed && this.__watch >= 0) __tsn2_io_ref(this.__watch, false);
  }

  __release(): void {
    this._handle = null;
    super.__release();
  }
}

// The write end of a pipe (a child's stdin), non-blocking: what does not fit waits for the reader in the event loop, which
// the pending write keeps alive (libuv: try the write, then queue it).
export class PipeWritable extends FdWritable {
  _handle: PipeHandle | null = new PipeHandle(this);
  // No idle watcher on the write end. Pending writes keep the loop alive.
  ref(): this { return this; }
  unref(): this { return this; }

  __watch: number = -1;
  __data: Buffer | null = null;
  __off: number = 0;
  __cb: StreamCallback | null = null;

  _write(chunk: unknown, encoding: string, cb: StreamCallback): void {
    if (this.__fd < 0) {
      cb(errnoException(9, "write"));
      return;
    }
    this.__data = typeof chunk === "string" ? Buffer.from(chunk, encoding as BufferEncoding) : (chunk as Buffer);
    this.__off = 0;
    this.__cb = cb;
    this.__flush();
  }

  // write until the pipe is full or the chunk is done
  __flush(): void {
    const b = this.__data as Buffer;
    while (this.__off < b.length) {
      const r = __tsn2_sock_write(this.__fd, b, this.__off, b.length - this.__off);
      if (r === -EAGAIN) {
        if (this.__watch >= 0) return;
        const h = __tsn2_io_watch(this.__fd, 2, (_ev: number) => this.__flush());
        if (h < 0) this.__done(errnoException(-h, "write"));
        else this.__watch = h;
        return;
      }
      if (r < 0) {
        this.__done(errnoException(-r, "write"));
        return;
      }
      this.__off += r;
      this.__bytes += r;
    }
    this.__done(null);
  }

  __done(err: Error | null): void {
    this.__unwatch();
    const cb = this.__cb;
    this.__data = null;
    this.__cb = null;
    if (cb !== null) cb(err);
  }

  __unwatch(): void {
    if (this.__watch < 0) return;
    __tsn2_io_unwatch(this.__watch);
    this.__watch = -1;
  }

  __release(): void {
    this.__unwatch();
    this._handle = null;
    super.__release();
  }

  // a write the pipe did not take fails with ECANCELED once the handle is closed, before "close" (libuv's uv__stream_destroy)
  _destroy(err: Error | null, cb: StreamCallback): void {
    this.__release();
    if (this.__cb === null) {
      cb(err);
      return;
    }
    setImmediate(() => {
      this.__done(errnoException(125, "write"));
      cb(err);
    });
  }
}

// Our end of a socket pair (extra stdio or IPC), read and written in the event loop.
export class SocketDuplex extends Duplex {
  __fd: number;
  __watch: number = -1;
  __events: number = 0; // what the watcher waits for: 1 readable, 2 writable
  __data: Buffer | null = null;
  __off: number = 0;
  __cb: StreamCallback | null = null;

  __refed: boolean = true;

  constructor(fd: number) {
    super({ allowHalfOpen: false });
    this.__fd = fd;
  }

  // IPC distinguishes immediate submission errors from completion of a queued write. Try once
  // without passing an immediate error through Writable (which would also destroy the read side).
  __tryIpcWrite(bytes: Buffer): number | Error {
    if (this.__fd < 0 || !this.writable) return errnoException(32, "write"); // EPIPE on a failed spawn
    if (this.writableLength !== 0) return 0; // keep the order of outstanding writes
    const n = __tsn2_sock_write(this.__fd, bytes, 0, bytes.length);
    if (n === -EAGAIN) return 0;
    return n < 0 ? errnoException(-n, "write") : n;
  }

  // libuv's writeQueueSize counts only bytes the OS has not taken, including any partially written chunk.
  __writeQueueSize(): number {
    return this.writableLength - (this.__data === null ? 0 : this.__off);
  }

  __setRef(ref: boolean): void {
    this.__refed = ref;
    if (this.__watch >= 0) __tsn2_io_ref(this.__watch, ref);
  }

  __wait(events: number): void {
    if (events === this.__events || this.__fd < 0) return;
    this.__events = events;
    if (events === 0) {
      __tsn2_io_unwatch(this.__watch);
      this.__watch = -1;
    } else if (this.__watch >= 0) __tsn2_io_modify(this.__watch, events);
    else {
      const h = __tsn2_io_watch(this.__fd, events, (ev: number) => this.__onEvent(ev));
      if (h < 0) this.destroy(errnoException(-h, "read"));
      else {
        this.__watch = h;
        if (!this.__refed) __tsn2_io_ref(h, false);
      }
    }
  }

  __onEvent(ev: number): void {
    if ((this.__events & 2) !== 0 && (ev & 6) !== 0) this.__flush();
    if ((this.__events & 1) !== 0 && (ev & 5) !== 0) this.__onReadable();
  }

  _read(_n: number): void {
    this.__wait(this.__events | 1);
  }

  // (no pause(): reading goes on while paused until push() says the buffer is full, see FdReadable)

  __onReadable(): void {
    if (this.__fd < 0) return;
    const buf = Buffer.allocUnsafe(kChunk);
    const n = __tsn2_fd_read_nb(this.__fd, buf, 0, kChunk);
    if (n === -EAGAIN) return;
    if (n < 0) {
      this.destroy(errnoException(-n, "read"));
      return;
    }
    if (n === 0) {
      this.__wait(this.__events & 2);
      this.push(null);
      this.read(0);
      return;
    }
    if (!this.push(buf.subarray(0, n))) this.__wait(this.__events & 2);
  }

  _write(chunk: unknown, encoding: string, cb: StreamCallback): void {
    if (this.__fd < 0) {
      cb(errnoException(9, "write"));
      return;
    }
    this.__data = typeof chunk === "string" ? Buffer.from(chunk, encoding as BufferEncoding) : (chunk as Buffer);
    this.__off = 0;
    this.__cb = cb;
    this.__flush();
  }

  // write until the socket is full or the chunk is done
  __flush(): void {
    const b = this.__data;
    if (b === null || this.__fd < 0) return;
    while (this.__off < b.length) {
      const r = __tsn2_sock_write(this.__fd, b, this.__off, b.length - this.__off);
      if (r === -EAGAIN) {
        this.__wait(this.__events | 2);
        return;
      }
      if (r < 0) {
        this.__done(errnoException(-r, "write"));
        return;
      }
      this.__off += r;
    }
    this.__done(null);
  }

  __done(err: Error | null): void {
    this.__wait(this.__events & 1);
    const cb = this.__cb;
    this.__data = null;
    this.__cb = null;
    if (cb !== null) cb(err);
  }

  _final(cb: StreamCallback): void {
    if (this.__fd >= 0) __tsn2_sock_shutdown(this.__fd, 1);
    cb();
  }

  _destroy(err: Error | null, cb: StreamCallback): void {
    this.__wait(0);
    if (this.__fd >= 0) __tsn2_fd_close(this.__fd);
    this.__fd = -1;
    if (this.__cb === null) {
      cb(err);
      return;
    }
    setImmediate(() => {
      this.__done(errnoException(125, "write"));
      cb(err);
    });
  }
}
