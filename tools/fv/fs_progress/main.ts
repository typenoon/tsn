// Each invocation runs in a fresh directory. Only the test process touches the
// FIFOs. A parent watchdog can stop even a thread blocked in open(2).
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";
import { Buffer } from "node:buffer";

function equal(actual: unknown, expected: unknown, label: string) {
  if (actual !== expected) throw new Error(label + ": expected " + expected + ", got " + actual);
}

function request(api: string, op: string, file: string | number, signal?: AbortSignal) {
  const options = { signal, encoding: "utf8" as const };
  const data = Buffer.from("data");
  if (api === "promise") {
    if (typeof file !== "string") throw new Error("numeric fd requires callback API");
    if (op === "read") return fsp.readFile(file, options);
    if (op === "write") return fsp.writeFile(file, data, options);
    return fsp.appendFile(file, data, options);
  }
  return new Promise<string | void>((resolve, reject) => {
    let returned = false;
    let called = false;
    function done(err: NodeJS.ErrnoException | null, value?: string) {
      // Node may report a pre-aborted signal inline. A Promise wrapper
      // would otherwise conceal both inline and duplicate callbacks.
      if (called || (!returned && !signal?.aborted)) console.log("invalid callback", op, file);
      called = true;
      if (err !== null) reject(err);
      else resolve(value);
    }
    try {
      if (op === "read") fs.readFile(file, options, done);
      else if (op === "write") fs.writeFile(file, data, options, done);
      else fs.appendFile(file, data, options, done);
    } catch (e) {
      throw new Error("callback API threw: " + e);
    }
    returned = true;
  });
}

async function fifo(api: string, op: string) {
  let reader = -1;
  let paired = false;
  setTimeout(() => {
    if (op === "read") fs.writeFileSync("pipe", "data");
    // Open only. A synchronous read here could prevent Node from
    // dispatching the write after its asynchronous open completes.
    else reader = fs.openSync("pipe", "r");
    paired = true;
  }, 15);
  const result = await request(api, op, "pipe");
  equal(paired, true, "timer paired");
  if (op === "read") equal(result, "data", "FIFO read");
  else {
    equal(result, undefined, "write result");
    equal(fs.readFileSync(reader, "utf8"), "data", "FIFO bytes");
    fs.closeSync(reader);
  }
}

async function batch(count: number) {
  const reads: Promise<void>[] = [];
  const pending: string[] = [];
  for (let i = 0; i < count; ++i) {
    const name = "pipe" + i;
    pending.push(name);
    reads.push(request(i % 2 ? "promise" : "callback", "read", name).then(
      value => equal(value, name, "batch " + name)));
  }

  // Allocate while all requests are pending. The runner reduces the tsn
  // nursery and enables heap verification for this case.
  const junk: string[] = [];
  for (let i = 0; i < 4096; ++i) junk.push("pressure" + i);
  equal(junk[4095], "pressure4095", "allocation");

  function pairReady() {
    // Never block on a specific queued job. Workers may open in any order.
    for (let i = pending.length - 1; i >= 0; --i) {
      const name = pending[i];
      let fd: number;
      try {
        fd = fs.openSync(name, fs.constants.O_WRONLY | fs.constants.O_NONBLOCK);
      } catch (e) {
        if ((e as NodeJS.ErrnoException).code === "ENXIO") continue;
        throw e;
      }
      fs.writeFileSync(fd, name);
      fs.closeSync(fd);
      pending.splice(i, 1);
    }
    if (pending.length) setTimeout(pairReady, 2);
  }
  setTimeout(pairReady, 5);
  await Promise.all(reads);
  equal(pending.length, 0, "unpaired");
}

async function regular(api: string) {
  for (const op of ["read", "write", "append"]) {
    const failure = request(api, op, "missing/file");
    try {
      await failure;
      throw new Error("unexpected success");
    } catch (e) {
      const err = e as NodeJS.ErrnoException;
      equal(err.code, "ENOENT", op + " error " + e);
      equal(err.syscall, "open", op + " syscall");
      equal(err.path, "missing/file", op + " path");
    }
  }
  fs.writeFileSync("file", "overwrite me");
  await request(api, "write", "file");
  await request(api, "append", "file");
  equal(await request(api, "read", "file"), "datadata", "round trip");
  equal(fs.readFileSync("file", "utf8"), "datadata", "file contents");
}

async function descriptor() {
  const writer = fs.openSync("file", "w");
  fs.writeFileSync(writer, "x");
  await request("callback", "write", writer);
  await request("callback", "append", writer);
  fs.closeSync(writer);
  const reader = fs.openSync("file", "r");
  fs.readSync(reader, Buffer.alloc(1), 0, 1, null);
  equal(await request("callback", "read", reader), "datadata", "fd position");
  fs.closeSync(reader);
}

async function handle() {
  const writer = await fsp.open("file", "w");
  await writer.writeFile("one");
  await writer.appendFile("two");
  await writer.close();
  const reader = await fsp.open("file", "r");
  equal(await reader.readFile("utf8"), "onetwo", "FileHandle contents");
  await reader.close();
  try {
    await reader.readFile();
    throw new Error("read after close");
  } catch (e) {
    equal((e as NodeJS.ErrnoException).code, "EBADF", "closed handle");
  }
}

async function abort(api: string, op: string, before: boolean) {
  fs.writeFileSync("file", "seed");
  const ac = new AbortController();
  if (before) ac.abort();
  const p = request(api, op, "file", ac.signal);
  if (!before) ac.abort();
  try {
    const value = await p;
    equal(value, op === "read" ? "seed" : undefined, "uncancelled result");
    equal(fs.readFileSync("file", "utf8"), op === "read" ? "seed" :
      op === "write" ? "data" : "seeddata", "uncancelled contents");
    console.log("signal ignored");
  } catch (e) {
    equal((e as Error).name, "AbortError", "abort name");
    equal((e as NodeJS.ErrnoException).code, "ABORT_ERR", "abort code");
    equal(fs.readFileSync("file", "utf8"), "seed", "aborted contents");
  }
}

async function run(mode: string, api: string, op: string) {
  if (mode === "fifo") await fifo(api, op);
  else if (mode === "batch") await batch(Number(api));
  else if (mode === "regular") await regular(api);
  else if (mode === "fd") await descriptor();
  else if (mode === "handle") await handle();
  else if (mode === "preabort" || mode === "abort") await abort(api, op, mode === "preabort");
  else throw new Error("unknown case " + mode);
}

run(process.argv[2], process.argv[3], process.argv[4]).then(
  () => console.log("ok"),
  e => console.error("failed", e));
