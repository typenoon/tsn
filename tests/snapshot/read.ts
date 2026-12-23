import { readFileSync } from "node:fs";
import process from "node:process";
import { NONE, readSnapshot, type Snapshot } from "../../compiler/ts/snapshot.ts";
import { Cached, OsFs } from "../../compiler/ts/resolve.ts";
import { runtimeTarget } from "../../compiler/ts/resolve-snapshot.ts";

function assert(ok: boolean, message: string): void {
  if (!ok) throw new Error(message);
}

function row(tag: string, values: number[]): void {
  console.log(tag + " [" + values.join(", ") + "]");
}

// Byte-for-byte comparison with the Rust in-memory tables, including all strings.
function dump(s: Snapshot): void {
  console.log("symbols " + s.symbolCount);
  for (let i = 0; i < s.fileCount; i++) {
    const f = s.file(i);
    row("file", [f.path, f.source, f.root, f.nodeCount, f.firstSpecifier, f.specifierCount]);
  }
  for (let i = 0; i < s.nodeCount; i++) {
    const n = s.node(i);
    row("node", [n.file, n.kind, n.start, n.end, n.firstChild, n.childCount, n.text, n.type, n.symbol]);
  }
  for (let i = 0; i < s.specifierCount; i++) {
    const spec = s.specifier(i);
    row("spec", [spec.node, ["import", "export", "dynamic", "require"].indexOf(spec.kind),
      (spec.json ? 1 : 0) + (spec.textAttribute ? 2 : 0) + (spec.probeSubpath ? 4 : 0), spec.target]);
  }
  for (let i = 0; i < s.diagnosticCount; i++) {
    const d = s.diagnostic(i);
    row("diag", [d.file, d.start, d.end, d.category, d.code, d.message]);
  }
  for (let i = 0; i < s.typeCount; i++) row("type", [s.typeLabel(i)]);
  for (let i = 0; i < s.stringCount; i++) console.log("string " + s.string(i));
}

function rejects(fn: () => void, message: string): void {
  try {
    fn();
  } catch {
    return;
  }
  throw new Error("accepted " + message);
}

function fixture(s: Snapshot): void {
  assert(s.fileCount === 4, "expected imported dep.ts and three roots");
  const names = ["broken.ts", "dep.ts", "loader.cjs", "main.ts"];
  for (let i = 0; i < s.fileCount; i++) {
    const f = s.file(i);
    const path = s.string(f.path);
    assert(path.endsWith("/" + names[i]), "file order");
    assert(s.string(f.source) === readFileSync(path, "utf8"), "source");
    const queue = [f.root];
    for (let j = 0; j < queue.length; j++) {
      const id = queue[j];
      const n = s.node(id);
      assert(n.file === i && id === f.root + j, "child identity");
      for (let k = 0; k < n.childCount; k++) queue.push(s.child(id, k));
    }
    assert(queue.length === f.nodeCount, "unreachable nodes");
  }
  const main = s.specifiers(3);
  assert(main.map((m) => m.kind + "/" + m.text).join(",") ===
    "dynamic/./dep.ts,import/./dep.ts,export/./dep.ts,import/./data.json,import/./note.txt,import/./bad", "ESM");
  assert(main[1].target === 1 && main[2].target === 1 && main[3].target === NONE, "resolution");
  assert(main[3].json && main[4].textAttribute, "import attributes");
  const js = s.specifiers(2);
  assert(js.map((m) => m.loader + "/" + m.text).join(",") ===
    "require/aliased,require/direct,require/direct,import/dynamic", "CJS");
  assert(js[1].node !== js[2].node, "distinct identical specifiers");

  const resolver = new Cached(new OsFs());
  assert(runtimeTarget(s, resolver, main[1]) === undefined, "checker owns TS imports");
  const missing = runtimeTarget(s, resolver, main[4]);
  assert(missing !== undefined && !missing.ok, "missing text asset");
  const dir = s.string(s.file(3).path).slice(0, -"main.ts".length);
  // A virtual package installed next to the real CJS fixture.
  const pkg = dir + "node_modules/direct";
  const virtual = new Cached({
    isFile: (path: string) => path === pkg + "/index.js" || path === pkg + "/package.json",
    isDir: (path: string) => path === pkg,
    read: (path: string) => path === pkg + "/package.json" ? '{"exports":{"require":"./index.js"}}' : undefined,
    real: (path: string) => path,
  });
  const direct = runtimeTarget(s, virtual, js[1]);
  assert(direct !== undefined && direct.ok && direct.path === pkg + "/index.js", "require condition");
  assert(runtimeTarget(s, virtual, js[2]) === direct, "two sites share a cached target");

  const resultStart = new TextEncoder().encode(s.string(s.file(3).source).split("result =")[0]).length;
  let symbol = NONE;
  let uses = 0;
  for (let i = s.file(3).root; i < s.nodeCount; i++) {
    const n = s.node(i);
    if (n.text === NONE || s.string(n.text) !== "answer") continue;
    if (n.start < resultStart) continue;
    assert(s.string(s.typeLabel(n.type)) === "number", "checker type");
    if (uses === 0) symbol = n.symbol;
    assert(n.symbol === symbol && symbol !== NONE, "checker symbol");
    uses++;
  }
  assert(uses === 2, "identifier uses");
  let syntax = false;
  let semantic = false;
  let badAttribute = false;
  for (let i = 0; i < s.diagnosticCount; i++) {
    const d = s.diagnostic(i);
    if (d.file === 0 && d.code === 1109) syntax = true;
    if (d.file === 3 && d.code === 2858) badAttribute = true;
    if (d.file === 3 && d.code === 2322 && d.category === 1 && s.string(d.message).includes("number")) {
      const src = readFileSync(s.string(s.file(3).path));
      assert(src.subarray(d.start, d.end).toString().trim() === "wrong", "UTF-8 diagnostic range");
      semantic = true;
    }
  }
  assert(syntax && semantic && badAttribute, "diagnostics");
  rejects(() => s.child(0, s.node(0).childCount), "past child end");
  rejects(() => s.file(-1), "negative index");
  rejects(() => s.node(1.5), "fractional index");
  rejects(() => s.string(NONE), "absent string");
  rejects(() => s.typeLabel(s.typeCount), "past type end");
}

function malformed(input: Uint8Array, s: Snapshot): void {
  for (let i = 0; i < input.length; i++) {
    const prefix = input.subarray(0, i);
    rejects(() => readSnapshot(prefix), "prefix " + i);
  }
  const change = (offset: number, value: number): void => {
    const bad = new Uint8Array(input);
    new DataView(bad.buffer).setUint32(offset, value, true);
    rejects(() => readSnapshot(bad), "bad field " + offset);
  };
  for (let i = 0; i < 40; i += 4) change(i, NONE);
  const nodes = 40 + s.fileCount * 24;
  const specs = nodes + s.nodeCount * 36;
  const diags = specs + s.specifierCount * 16;
  const types = diags + s.diagnosticCount * 24;
  const offsets = types + s.typeCount * 4;
  change(40, NONE);
  change(44, NONE);
  change(48, 1);
  change(52, 0);
  change(56, 1);
  change(nodes, 1);
  change(nodes + 4, 352);
  change(nodes + 8, 999999);
  change(nodes + 12, 0);
  change(nodes + 16, 0);
  change(nodes + 20, NONE);
  change(nodes + 24, 0);
  for (let i = 0; i < s.nodeCount; i++) {
    if (s.node(i).type === NONE) continue;
    change(nodes + i * 36 + 28, s.typeCount);
    change(nodes + i * 36 + 32, s.symbolCount);
    break;
  }
  change(specs, s.specifier(4).node);
  change(specs + 4, 4);
  change(specs + 8, 1);
  change(specs + 12, s.fileCount);
  change(diags, s.fileCount);
  change(diags + 8, 999999);
  change(diags + 12, 4);
  change(diags + 20, NONE);
  change(types, NONE);
  change(offsets, 1);
  change(offsets + 4, NONE);
  change(offsets + 8, 0);
  change(offsets + s.stringCount * 4, 0);
  const invalid = new Uint8Array(input);
  invalid[invalid.length - 1] = 0xff;
  rejects(() => readSnapshot(invalid), "invalid UTF-8");
  const cut = new Uint8Array(input.subarray(0, input.length - 1));
  new DataView(cut.buffer).setUint32(8, cut.length, true);
  rejects(() => readSnapshot(cut), "truncated string pool with patched header");
  const excess = new Uint8Array(input.length + 1);
  excess.set(input);
  new DataView(excess.buffer).setUint32(8, excess.length, true);
  rejects(() => readSnapshot(excess), "trailing byte");
}

const bytes = readFileSync(process.argv[2]);
const s = readSnapshot(bytes);
if (process.argv[3] === "--fixture") {
  fixture(s);
  malformed(bytes, s);
  const padded = new Uint8Array(bytes.length + 4);
  padded.set(bytes, 3);
  const owned = readSnapshot(padded.subarray(3, 3 + bytes.length));
  padded.fill(0);
  fixture(owned);
}
dump(s);
