// Adapted from Node.js v24.22.2 lib/wasi.js, MIT (THIRD_PARTY_NOTICES.md).
// The guest uses tsn's ahead-of-time WebAssembly runtime. The host bindings
// below implement argument and environment vectors and returning proc_exit.
// Other imports remain absent so a module requiring them fails at link time.
import { codedError, codedTypeError, describeReceived, invalidArgInstance, invalidArgValue, outOfRange } from "./internal/errors.ts";
import { validateBoolean, validateFunction, validateNumber, validateObject, validateString } from "./internal/validators.ts";
import { TextEncoder } from "./internal/bytes.ts";
import { WebAssembly as wasm } from "./internal/webassembly.ts";

declare function __tsn2_unsupported(what: string): never;

type Options = {
  version?: string;
  args?: string[];
  env?: Record<string, string | undefined>;
  preopens?: Record<string, string>;
  stdin?: number;
  stdout?: number;
  stderr?: number;
  returnOnExit?: boolean;
};

function checkFd(value: number, name: string) {
  validateNumber(value, name);
  if (!Number.isInteger(value)) throw outOfRange(name, "an integer", value);
  if (value < 0 || value > 2147483647) throw outOfRange(name, ">= 0 && <= 2147483647", value);
}

function checkUndefined(value: unknown, name: string) {
  if (value !== undefined) {
    throw codedTypeError("ERR_INVALID_ARG_TYPE", `The "${name}" property must be undefined. ${describeReceived(value)}`);
  }
}

// Snapshot strings once, with the terminating NUL included in the byte count.
// Always obtain a fresh buffer in each call since the guest can grow memory.
function vector(values: string[], memory: () => ArrayBuffer) {
  const offsets: number[] = [];
  const encoder = new TextEncoder();
  const strings: Uint8Array[] = [];
  let size = 0;
  for (const value of values) {
    const nul = value.indexOf("\0");
    const bytes = encoder.encode((nul < 0 ? value : value.slice(0, nul)) + "\0");
    offsets.push(size);
    strings.push(bytes);
    size += bytes.byteLength;
  }
  const overflow = 61;
  const invalid = 28;
  function sizes(count: number, length: number): number {
    const data = new DataView(memory());
    count >>>= 0;
    length >>>= 0;
    if (count + 4 > data.byteLength || length + 4 > data.byteLength) return overflow;
    data.setUint32(count, offsets.length, true);
    data.setUint32(length, size, true);
    return 0;
  }
  function get(table: number, buffer: number): number {
    const mem = memory();
    table >>>= 0;
    buffer >>>= 0;
    if (offsets.length === 0) return invalid;
    if (table + 4 * offsets.length > mem.byteLength || buffer + size > mem.byteLength) return overflow;
    const bytes = new Uint8Array(mem);
    const data = new DataView(mem);
    for (let i = 0; i < strings.length; i++) bytes.set(strings[i], buffer + offsets[i]);
    for (let i = 0; i < offsets.length; i++) data.setUint32(table + 4 * i, buffer + offsets[i], true);
    return 0;
  }
  return { sizes, get };
}

export class WASI {
  #binding: string;
  #memory?: WebAssembly.Memory;
  #exit = Symbol("WASI exit");
  #code = 0;
  readonly wasiImport: Record<string, Function>;

  constructor(options: Options = Object.create(null)) {
    validateObject(options, "options");
    validateString(options.version, "options.version");
    switch (options.version) {
      case "unstable": this.#binding = "wasi_unstable"; break;
      case "preview1": this.#binding = "wasi_snapshot_preview1"; break;
      default: throw invalidArgValue("options.version", options.version, "unsupported WASI version");
    }
    if (options.args !== undefined && !Array.isArray(options.args))
      throw invalidArgInstance("options.args", "Array", options.args);
    const args = Array.prototype.map.call(options.args || [], String) as string[];
    const env: string[] = [];
    if (options.env !== undefined) {
      validateObject(options.env, "options.env");
      for (const [key, value] of Object.entries(options.env)) {
        if (value !== undefined) env.push(key + "=" + value);
      }
    }
    if (options.preopens !== undefined) {
      validateObject(options.preopens, "options.preopens");
      if (Object.keys(options.preopens).length) __tsn2_unsupported("wasi directory preopens");
    }
    const { stdin = 0, stdout = 1, stderr = 2 } = options;
    checkFd(stdin, "options.stdin");
    checkFd(stdout, "options.stdout");
    checkFd(stderr, "options.stderr");
    if (stdin !== 0 || stdout !== 1 || stderr !== 2) __tsn2_unsupported("wasi descriptor redirection");
    const { returnOnExit = true } = options;
    validateBoolean(returnOnExit, "options.returnOnExit");
    const memory = () => {
      if (!this.#memory) throw codedError("ERR_WASI_NOT_STARTED", "WASI instance has not started");
      return this.#memory.buffer;
    };
    const argv = vector(args, memory);
    const environ = vector(env, memory);
    this.wasiImport = {
      args_get: argv.get, args_sizes_get: argv.sizes,
      environ_get: environ.get, environ_sizes_get: environ.sizes,
      proc_exit: (code: number) => {
        if (!returnOnExit) __tsn2_unsupported("wasi.proc_exit with returnOnExit: false");
        this.#code = code;
        throw this.#exit;
      },
    };
  }

  finalizeBindings(instance: any, { memory = instance?.exports?.memory }: {memory?: WebAssembly.Memory} = {}): void {
    if (this.#memory) throw codedError("ERR_WASI_ALREADY_STARTED", "WASI instance has already started");
    validateObject(instance, "instance");
    validateObject(instance.exports, "instance.exports");
    if (!(memory instanceof wasm.Memory)) {
      throw codedTypeError("ERR_INVALID_ARG_TYPE", '"instance.exports.memory" property must be a WebAssembly.Memory object');
    }
    this.#memory = memory;
  }

  start(instance: any): number {
    this.finalizeBindings(instance);
    const { _start, _initialize } = instance.exports;
    validateFunction(_start, "instance.exports._start");
    checkUndefined(_initialize, "instance.exports._initialize");
    try {
      _start();
    } catch (e) {
      if (e !== this.#exit) throw e;
    }
    return this.#code;
  }

  initialize(instance: any): void {
    this.finalizeBindings(instance);
    const { _start, _initialize } = instance.exports;
    checkUndefined(_start, "instance.exports._start");
    if (_initialize !== undefined) {
      validateFunction(_initialize, "instance.exports._initialize");
      _initialize();
    }
  }

  getImportObject() { return { [this.#binding]: this.wasiImport }; }
}
export default { WASI };
