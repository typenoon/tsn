// A regular file may have no further readiness event after its last data.
// Exercise the ordinary unbounded stream used to read pi session files.
import { closeSync, createReadStream, fstatSync, mkdtempSync, openSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

const dir = mkdtempSync(join(tmpdir(), "v2-read-eof-"));
const file = join(dir, "session.jsonl");
let stage = "empty file";

function closed(stream: ReturnType<typeof createReadStream>): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    let ends = 0;
    stream.on("error", reject);
    stream.on("end", () => { ends++; });
    stream.on("close", () => {
      if (ends !== 1) reject(new Error("expected exactly one end before close"));
      else resolve();
    });
  });
}

async function checkLines(text: string, expected: string[]): Promise<void> {
  writeFileSync(file, text);
  const input = createReadStream(file, { encoding: "utf8" });
  const done = closed(input);
  const lines = createInterface({ input, crlfDelay: Infinity });
  let n = 0;
  for await (const line of lines) {
    if (line !== expected[n]) throw new Error("wrong line " + n);
    n++;
  }
  await done;
  if (n !== expected.length || input.bytesRead !== text.length) throw new Error("short read");
}

async function main(): Promise<void> {
  await checkLines("", []);
  stage = "caller-owned fd at a chunk boundary";
  writeFileSync(file, "x".repeat(65536));
  const fd = openSync(file, "r");
  const owned = createReadStream(file, { fd, autoClose: false });
  let bytes = 0;
  await new Promise<void>((resolve, reject) => {
    owned.on("error", reject);
    owned.on("open", () => reject(new Error("reopened caller fd")));
    owned.on("data", (chunk: string | Buffer) => { bytes += chunk.length; });
    owned.on("end", () => resolve());
  });
  if (bytes !== 65536 || fstatSync(fd).size !== bytes) throw new Error("incorrect fd read");
  closeSync(fd);
  stage = "multi-chunk JSONL";
  const large = '{"text":"' + "a".repeat(65536) + '"}';
  await checkLines('{"n":1}\r\n' + large + '\n{"n":3}', ['{"n":1}', large, '{"n":3}']);

  stage = "pause and resume";
  const text = "x".repeat(65536) + "y".repeat(65536) + "tail";
  writeFileSync(file, text);
  const input = createReadStream(file, { encoding: "utf8", highWaterMark: 65536 });
  const done = closed(input);
  let chunks = 0;
  let paused = false;
  let data = "";
  input.on("data", (chunk: string | Buffer) => {
    if (paused) throw new Error("data while paused");
    data += chunk;
    if (++chunks === 1) {
      paused = true;
      input.pause();
      setImmediate(() => setImmediate(() => {
        paused = false;
        input.resume();
      }));
    }
  });
  await done;
  if (paused || chunks < 2 || data !== text || input.bytesRead !== text.length) {
    throw new Error("bad resumed stream");
  }
}

function cleanup(): void {
  rmSync(dir, { recursive: true, force: true });
}

const timer = setTimeout(() => {
  console.error("readstream timeout", stage);
  cleanup();
  process.exit(1);
}, 5000);
main().then(() => {
  clearTimeout(timer);
  cleanup();
  console.log("readstream EOF OK");
}, (err) => {
  clearTimeout(timer);
  console.error(stage, err);
  cleanup();
  process.exit(1);
});
