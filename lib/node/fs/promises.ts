// Whole-file reads and writes share the asynchronous node:fs path. Functions
// using settle() still run the synchronous operation before returning.
// The module object (default export, and `fs.promises`) is `api`.
import {
  readFile as readCallback, writeFile as writeCallback, appendFile as appendCallback, statSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, rmdirSync, rmSync,
  unlinkSync, __rmImpl, renameSync, copyFileSync, cpSync, accessSync, chmodSync, chownSync, lchownSync, symlinkSync, linkSync,
  readlinkSync, __realpathNative, utimesSync, lutimesSync, truncateSync, __setPromises, constants, openSync, closeSync, readSync,
  readvSync, writevSync, writeSync, fstatSync, ftruncateSync, fsyncSync, fdatasyncSync, fchmodSync, fchownSync, futimesSync, statfsSync, opendirSync,
  createReadStream, __globAsync, __mkdtempDisposablePath,
} from "../fs.ts";
import { resolve as pathResolve } from "../path.ts";
import { EventEmitter } from "../events.ts";
import { Buffer } from "../buffer.ts";
import { invalidArgType, invalidArgValue, outOfRange } from "../internal/errors.ts";

declare function __tsn2_null_object(): any;
declare function __tsn2_unsupported(what: string): never;

// the synchronous call's result or error as a settled promise. (v2: not `async function` wrappers: a number parameter of an
// async function passed on to another call arrives as 0 — compiler bug reported 2026-12-07)
function settle<T>(fn: () => T): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    try {
      resolve(fn());
    } catch (e) {
      reject(e);
    }
  });
}

function filePromise(file: string | FileHandle, flag: string, data: unknown, options: unknown): Promise<any> {
  return new Promise<any>((resolve, reject) => {
    // Unlike node:fs, the Promise API accepts FileHandle but never a raw fd.
    if (typeof file === "number") throw invalidArgType("path", "string or an instance of Buffer or URL", file);
    const path = file instanceof FileHandle ? file.__fd : file;
    const done = (err: unknown, result?: any): void => {
      if (err) reject(err);
      else resolve(result);
    };
    if (flag === "r") readCallback(path, options, done);
    else if (flag === "a") appendCallback(path, data, options, done);
    else writeCallback(path, data, options, done);
  });
}
export function readFile(path: string | FileHandle, options?: unknown): Promise<any> {
  if (path instanceof FileHandle) return path.readFile(options);
  return filePromise(path, "r", undefined, options);
}
export function writeFile(path: string | FileHandle, data: unknown, options?: unknown): Promise<void> {
  if (path instanceof FileHandle) return path.writeFile(data, options);
  return filePromise(path, "w", data, options);
}
export function appendFile(path: string | FileHandle, data: unknown, options?: unknown): Promise<void> {
  if (path instanceof FileHandle) return path.appendFile(data, options);
  return filePromise(path, "a", data, options);
}
export function stat(path: string, options?: unknown): Promise<any> {
  return settle(() => {
    return statSync(path, options);
  });
}
export function lstat(path: string, options?: unknown): Promise<any> {
  return settle(() => {
    return lstatSync(path, options);
  });
}
export function mkdir(path: string, options?: unknown): Promise<string | undefined> {
  return settle(() => {
    return mkdirSync(path, options);
  });
}
export function mkdtemp(prefix: string, options?: unknown): Promise<string> {
  return settle(() => {
    return mkdtempSync(prefix, options);
  });
}
export function mkdtempDisposable(prefix: unknown, options?: unknown): Promise<{
  path: string; remove(): Promise<void>; [Symbol.asyncDispose](): Promise<void>;
}> {
  return settle(() => {
    const path = __mkdtempDisposablePath(prefix, options);
    // settle runs synchronously, so capture the absolute name before the caller can chdir.
    const fullPath = pathResolve(path);
    const remove = async () => { await rm(fullPath, { recursive: true, force: true }); };
    const result = __tsn2_null_object();
    result.path = path;
    result.remove = remove;
    result[Symbol.asyncDispose] = async () => { await remove(); };
    return result;
  });
}
export function readdir(path: string, options?: unknown): Promise<any[]> {
  return settle(() => {
    return readdirSync(path, options);
  });
}
export function rmdir(path: string, options?: unknown): Promise<void> {
  return settle(() => {
    rmdirSync(path, options);
  });
}
export function rm(path: string, options?: unknown): Promise<void> {
  return settle(() => {
    __rmImpl(path, options, false);
  });
}
export function unlink(path: string): Promise<void> {
  return settle(() => {
    unlinkSync(path);
  });
}
export function rename(oldPath: string, newPath: string): Promise<void> {
  return settle(() => {
    renameSync(oldPath, newPath);
  });
}
export function copyFile(src: string, dest: string, mode?: number): Promise<void> {
  return settle(() => {
    copyFileSync(src, dest, mode);
  });
}
export function cp(src: string, dest: string, options?: unknown): Promise<void> {
  return settle(() => {
    cpSync(src, dest, options);
  });
}
export function access(path: string, mode?: number): Promise<void> {
  return settle(() => {
    accessSync(path, mode);
  });
}
export function chmod(path: string, mode: string | number): Promise<void> {
  return settle(() => {
    chmodSync(path, mode);
  });
}
export function chown(path: string, uid: number, gid: number): Promise<void> {
  return settle(() => {
    chownSync(path, uid, gid);
  });
}
export function lchown(path: string, uid: number, gid: number): Promise<void> {
  return settle(() => {
    lchownSync(path, uid, gid);
  });
}
export function symlink(target: string, path: string, type?: string | null): Promise<void> {
  return settle(() => {
    symlinkSync(target, path, type);
  });
}
export function link(existingPath: string, newPath: string): Promise<void> {
  return settle(() => {
    linkSync(existingPath, newPath);
  });
}
export function readlink(path: string, options?: unknown): Promise<string> {
  return settle(() => {
    return readlinkSync(path, options);
  });
}
export function realpath(path: string, options?: unknown): Promise<string> {
  return settle(() => {
    return __realpathNative(path, options);
  });
}
export function utimes(path: string, atime: unknown, mtime: unknown): Promise<void> {
  return settle(() => {
    utimesSync(path, atime, mtime);
  });
}
export function lutimes(path: string, atime: unknown, mtime: unknown): Promise<void> {
  return settle(() => {
    lutimesSync(path, atime, mtime);
  });
}
export function truncate(path: string, len?: number): Promise<void> {
  return settle(() => {
    truncateSync(path, len);
  });
}

// ---- open / FileHandle (lib/internal/fs/promises.js) ----
// Each method runs the synchronous fd call and settles its promise (see settle above). A closed handle rejects with
// Node's "file closed" error (code EBADF, syscall the method's name).
function closedError(syscall: string): Error {
  const e = new Error("file closed") as Error & { code: string; syscall: string };
  e.code = "EBADF";
  e.syscall = syscall;
  return e;
}

export class FileHandle extends EventEmitter {
  __fd: number;
  constructor(fd: number) {
    super();
    this.__fd = fd;
  }
  get fd(): number {
    return this.__fd;
  }
  private call<T>(syscall: string, fn: (fd: number) => T): Promise<T> {
    if (this.__fd === -1) return Promise.reject(closedError(syscall));
    const fd = this.__fd;
    return settle(() => fn(fd));
  }
  getAsyncId(): number {
    __tsn2_unsupported("FileHandle.getAsyncId");
  }
  // close() waits for outstanding whole-file operations. The native layer
  // duplicates fd on submission, so descriptor reuse cannot redirect them.
  private activeFiles = 0;
  private closing: Promise<void> | undefined;
  private finishClose: (() => void) | undefined;
  private wholeFile(name: string, flag: string, data: unknown, options: unknown): Promise<any> {
    if (this.__fd === -1) return Promise.reject(closedError(name));
    this.activeFiles++;
    return filePromise(this, flag, data, options).finally(() => {
      this.activeFiles--;
      if (this.activeFiles === 0 && this.finishClose !== undefined) {
        const finish = this.finishClose;
        this.finishClose = undefined;
        finish();
      }
    });
  }
  appendFile(data: unknown, options?: unknown): Promise<void> {
    return this.wholeFile("appendFile", "a", data, options);
  }
  chmod(mode: string | number): Promise<void> {
    return this.call("chmod", (fd: number) => {
      fchmodSync(fd, mode);
    });
  }
  chown(uid: number, gid: number): Promise<void> {
    return this.call("chown", (fd: number) => {
      fchownSync(fd, uid, gid);
    });
  }
  datasync(): Promise<void> {
    return this.call("datasync", (fd: number) => {
      fdatasyncSync(fd);
    });
  }
  sync(): Promise<void> {
    return this.call("sync", (fd: number) => {
      fsyncSync(fd);
    });
  }
  // read(buffer[, offset[, length[, position]]]) / read(buffer, options) / read(options) / read()
  read(bufferOrParams?: unknown, offset?: unknown, length?: unknown, position?: unknown): Promise<any> {
    return this.call("read", (fd: number) => {
      let buffer = bufferOrParams;
      let off = offset, len = length, pos = position;
      if (!ArrayBuffer.isView(buffer)) {
        if (bufferOrParams !== undefined && bufferOrParams !== null && typeof bufferOrParams !== "object") {
          throw invalidArgType("options", "object", bufferOrParams);
        }
        const o = (bufferOrParams ?? {}) as { buffer?: unknown; offset?: unknown; length?: unknown; position?: unknown };
        buffer = o.buffer === undefined ? Buffer.alloc(16384) : o.buffer;
        if (!ArrayBuffer.isView(buffer)) throw invalidArgType("buffer", "an instance of Buffer, TypedArray, or DataView", buffer);
        off = o.offset === undefined ? 0 : o.offset;
        len = o.length === undefined ? (buffer as Uint8Array).byteLength - (off as number) : o.length;
        pos = o.position === undefined ? null : o.position;
      }
      if (off !== null && typeof off === "object") {
        const o = off as { offset?: unknown; length?: unknown; position?: unknown };
        off = o.offset === undefined ? 0 : o.offset;
        len = o.length === undefined ? (buffer as Uint8Array).byteLength - (off as number) : o.length;
        pos = o.position === undefined ? null : o.position;
      }
      if (off === undefined || off === null) off = 0;
      const byteLength = (buffer as Uint8Array).byteLength;
      if (len === undefined || len === null) len = byteLength - (off as number);
      const r = __tsn2_null_object();
      if (len === 0) {
        r.bytesRead = 0;
        r.buffer = buffer;
        return r;
      }
      const n = readSync(fd, buffer, off, len, typeof pos === "number" && Number.isSafeInteger(pos) ? pos : null);
      r.bytesRead = n;
      r.buffer = buffer;
      return r;
    });
  }
  readFile(options?: unknown): Promise<any> {
    return this.wholeFile("readFile", "r", undefined, options);
  }
  stat(options?: unknown): Promise<any> {
    return this.call("stat", (fd: number) => fstatSync(fd, options));
  }
  truncate(len?: number): Promise<void> {
    return this.call("truncate", (fd: number) => {
      ftruncateSync(fd, len);
    });
  }
  utimes(atime: unknown, mtime: unknown): Promise<void> {
    return this.call("utimes", (fd: number) => {
      futimesSync(fd, atime as number, mtime as number);
    });
  }
  // write(buffer[, offset[, length[, position]]]) / write(buffer, options) / write(string[, position[, encoding]])
  write(buffer: unknown, offsetOrOptions?: unknown, length?: unknown, position?: unknown): Promise<any> {
    return this.call("write", (fd: number) => {
      const r = __tsn2_null_object();
      if (ArrayBuffer.isView(buffer) && (buffer as Uint8Array).byteLength === 0) {
        r.bytesWritten = 0;
        r.buffer = buffer;
        return r;
      }
      if (ArrayBuffer.isView(buffer)) {
        let off: unknown = offsetOrOptions, len: unknown = length, pos: unknown = position;
        if (typeof offsetOrOptions === "object" && offsetOrOptions !== null) {
          const o = offsetOrOptions as { offset?: unknown; length?: unknown; position?: unknown };
          off = o.offset === undefined ? 0 : o.offset;
          len = o.length === undefined ? (buffer as Uint8Array).byteLength - (off as number) : o.length;
          pos = o.position === undefined ? null : o.position;
        }
        if (off === undefined || off === null) off = 0;
        if (typeof len !== "number") len = (buffer as Uint8Array).byteLength - (off as number);
        if (typeof pos !== "number") pos = null;
        r.bytesWritten = writeSync(fd, buffer, off, len, pos);
        r.buffer = buffer;
        return r;
      }
      if (typeof buffer !== "string") throw invalidArgType("buffer", "string or an instance of Buffer, TypedArray, or DataView", buffer);
      r.bytesWritten = writeSync(fd, buffer, offsetOrOptions, length);
      r.buffer = buffer;
      return r;
    });
  }
  writeFile(data: unknown, options?: unknown): Promise<void> {
    return this.wholeFile("writeFile", "w", data, options);
  }
  // Node v24.22.2 lib/internal/fs/promises.js: return the original views,
  // including for an empty vector, in a null-prototype result.
  readv(buffers: unknown, position?: unknown): Promise<any> {
    return this.call("readv", (fd: number) => {
      const result = __tsn2_null_object();
      result.bytesRead = readvSync(fd, buffers, position);
      result.buffers = buffers;
      return result;
    });
  }
  writev(buffers: unknown, position?: unknown): Promise<any> {
    return this.call("writev", (fd: number) => {
      const result = __tsn2_null_object();
      result.bytesWritten = writevSync(fd, buffers, position);
      result.buffers = buffers;
      return result;
    });
  }
  readLines(options?: unknown): never {
    __tsn2_unsupported("FileHandle.readLines");
  }
  readableWebStream(options?: unknown): never {
    __tsn2_unsupported("FileHandle.readableWebStream");
  }
  // Node: new ReadStream(undefined, { ...options, fd: this }); the stream closing the descriptor (autoClose) closes the handle
  createReadStream(options?: unknown): any {
    const s = createReadStream(undefined, Object.assign({}, options, { fd: this.__fd }));
    const o = options as { autoClose?: unknown } | null | undefined;
    if (o === undefined || o === null || typeof o !== "object" || o.autoClose !== false) {
      s.once("close", () => {
        if (this.__fd !== -1) {
          this.__fd = -1;
          this.emit("close");
        }
      });
    }
    return s;
  }
  createWriteStream(options?: unknown): never {
    __tsn2_unsupported("FileHandle.createWriteStream");
  }
  close(): Promise<void> {
    if (this.closing !== undefined) return this.closing;
    if (this.__fd === -1) return Promise.resolve();
    const fd = this.__fd;
    if (this.activeFiles === 0) {
      this.__fd = -1;
      this.closing = settle(() => closeSync(fd));
    } else {
      this.closing = new Promise<void>((resolve, reject) => {
        // Like Node, emit close now, but keep the descriptor until the last
        // request releases it. Settle that request before the close promise.
        this.finishClose = () => {
          this.__fd = -1;
          setImmediate(() => {
            try {
              closeSync(fd);
              resolve();
            } catch (e) {
              reject(e);
            }
          });
        };
      });
    }
    this.emit("close");
    return this.closing;
  }
}

export function open(path: string, flags?: string | number, mode?: string | number): Promise<FileHandle> {
  return settle(() => new FileHandle(openSync(path, flags, mode)));
}
export function glob(pattern: unknown, options?: unknown): AsyncGenerator<any> {
  return __globAsync(pattern, options);
}

export function statfs(path: string, options?: unknown): Promise<any> {
  return settle(() => {
    return statfsSync(path, options);
  });
}
export function opendir(path: string, options?: unknown): Promise<any> {
  return settle(() => {
    return opendirSync(path, options);
  });
}
const api = {
  access: access, copyFile: copyFile, cp: cp, rename: rename, truncate: truncate, rm: rm, rmdir: rmdir, mkdir: mkdir, readdir: readdir, readlink: readlink,
  symlink: symlink, lstat: lstat, stat: stat, link: link, unlink: unlink, chmod: chmod, lchown: lchown, chown: chown, utimes: utimes, lutimes: lutimes,
  realpath: realpath, mkdtemp: mkdtemp, mkdtempDisposable: mkdtempDisposable, writeFile: writeFile, appendFile: appendFile, readFile: readFile, constants: constants, open: open,
  glob: glob, statfs: statfs, opendir: opendir,
};
export default api;
export { constants };
__setPromises(api);
