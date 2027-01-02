// A file request must release the JS thread. In the first case only this
// process's timer can supply the bytes the pending read needs to finish.
import { AsyncLocalStorage } from "node:async_hooks";
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

async function main() {
  const dir = fs.mkdtempSync(join(tmpdir(), "tsn-async-fs-"));
  const file = join(dir, "bytes");
  const fifo = join(dir, "pipe");
  try {
    execFileSync("mkfifo", [fifo]);
    const read = fsp.readFile(fifo, "utf8");
    setTimeout(() => fs.writeFileSync(fifo, "ready"), 10);
    console.log("fifo", await read);

    const data = Buffer.from([255, 0, 65, 66, 255]);
    await fsp.writeFile(file, data.subarray(1, 4));
    await new Promise<void>((resolve, reject) => {
      fs.appendFile(file, "c3a9", "hex", err => err ? reject(err) : resolve());
    });
    const handle = await fsp.open(file, "r");
    const order: string[] = [];
    const pending = handle.readFile().then(b => { order.push("read"); return b; });
    const closing = handle.close().then(() => { order.push("closed"); });
    console.log("closing", handle.fd !== -1);
    await closing;
    console.log("bytes", (await pending).toString("hex"), handle.fd, order.join(","));

    const storage = new AsyncLocalStorage<number>();
    const requests: Promise<string>[] = [];
    for (let i = 0; i < 8; i++) {
      requests.push(storage.run(i, () => new Promise<string>((resolve, reject) => {
        fs.readFile(file, "hex", (err, result) => {
          if (err) reject(err);
          else resolve(storage.getStore() + "=" + result);
        });
      })));
    }
    console.log("contexts", (await Promise.all(requests)).join(","));

    const signal = AbortSignal.abort("stopped");
    try {
      await fsp.writeFile(file, "overwritten", { signal });
    } catch (e: any) {
      console.log("abort", e.name, e.code, e.cause, fs.readFileSync(file, "hex"));
    }
    // No implicit integer conversion or C-string truncation may redirect
    // invalid inputs to a real file. Promise APIs accept handles, not fds.
    const fd = fs.openSync(file, "r+");
    try {
      for (const bad of [fd + 0.5, fd + 2 ** 32, -1, file + "\0extra"]) {
        try {
          fs.writeFile(bad, "bad", () => console.log("invalid accepted"));
        } catch (e: any) {
          console.log("invalid", e.code);
        }
      }
      try { await fsp.readFile(fd as any); } catch (e: any) { console.log("raw fd", e.code); }
      try { await fsp.writeFile(file + "\0extra", "bad"); } catch (e: any) { console.log("null", e.code); }
      console.log("unchanged", fs.readFileSync(file, "hex"));
    } finally {
      fs.closeSync(fd);
    }
    const malformed = Buffer.from([0xc3, 0x28, 0xed, 0xa0, 0x80]);
    fs.writeFileSync(file, malformed);
    console.log("utf8", fs.readFileSync(file, "utf8"), await fsp.readFile(file, "utf8"));

    let returned = false;
    await new Promise<void>(resolve => {
      fs.readFile(join(dir, "missing"), err => {
        console.log("error", returned, err?.code, err?.syscall, err?.path === join(dir, "missing"));
        resolve();
      });
      returned = true;
    });
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}
main();
