// UTF-8 reads on either side of the decoder's temporary-buffer boundary.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";

const dir = mkdtempSync(tmpdir() + "/v2-text-");
const path = dir + "/text";
function roundTrip(s: string) {
  writeFileSync(path, s, "utf8");
  const actual = readFileSync(path, "utf8");
  if (actual !== s) throw new Error("text mismatch at length " + s.length);
  return actual.length;
}

try {
  const pattern = "abc\0\x7f\tZ\n";
  for (const n of [0, 1, 7, 8, 255, 256, 257, 263, 264, 265, 65535, 65536, 65537]) {
    const prefix = pattern.repeat(Math.ceil(n / pattern.length)).slice(0, n);
    console.log(roundTrip(prefix), roundTrip(prefix + "é"), roundTrip(prefix + "树🚲!"));
  }
  for (let i = 0; i < 8; ++i) {
    const text = "a".repeat(256 + i) + "㍿" + "b".repeat(512);
    console.log(roundTrip(text), roundTrip("🐣" + text));
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
