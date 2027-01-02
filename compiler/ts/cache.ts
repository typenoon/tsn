import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync, writeFileSync, utimesSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import process from "node:process";
import { cCompiler, findProgram, isFile } from "./env.ts";

export function readText(path: string): string {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return "";
  }
}

export function dependencyList(path: string): string[] {
  return readText(path).split("\n").filter((line) => line.length > 0);
}

// Shared with src/driver.rs. Generated outputs and module lookups rely on absent paths.
const absent = "!absent:";
// A lookup directory may be replaced by a file. Ignore changes to its contents.
const directory = "!dir:";

// Real paths decide module identity and the base directory for nested imports.
function pathSensitive(name: string): boolean {
  return name.endsWith(".ts") || name.endsWith(".mts") || name.endsWith(".cts") || name.endsWith(".tsx")
    || name.endsWith(".json") || name.endsWith(".json.node") || name.endsWith(".js") || name.endsWith(".mjs") || name.endsWith(".cjs");
}

function stamp(path: string): string {
  if (path.startsWith(directory)) {
    return statSync(path.slice(directory.length), { throwIfNoEntry: false })?.isDirectory() ? "dir" : "";
  }
  if (path.startsWith(absent)) path = path.slice(absent.length);
  const stat = statSync(path, { throwIfNoEntry: false });
  return stat ? `${stat.size}:${stat.mtimeMs}` : "";
}

export function snapshot(files: string[]): string {
  return JSON.stringify(files.map(file => {
    const time = stamp(file);
    if (!time || file.startsWith(absent) || file.startsWith(directory) || !pathSensitive(file)) return time;
    try { return [time, realpathSync(file)]; } catch { return ""; }
  }));
}

export function projectFiles(project: string): string[] {
  const files = [project];
  let directory = dirname(project);
  for (;;) {
    files.push(join(directory, "tsconfig.json"), join(directory, "package.json"),
      join(directory, "node_modules/@types"));
    const parent = dirname(directory);
    if (parent === directory) break;
    directory = parent;
  }

  // Include local configs named by `extends` so compiler options affect the key.
  for (let i = 0; i < files.length; i++) {
    const file = files[i];
    if (!file.endsWith(".json")) continue;
    const match = /"extends"\s*:\s*"([^"]+)"/.exec(readText(file));
    if (!match) continue;
    const path = match[1].startsWith("/") ? match[1] : join(dirname(file), match[1]);
    const extended = isFile(path) ? path : path + ".json";
    if (isFile(extended) && !files.includes(extended)) files.push(extended);
  }
  return files;
}

export function cacheKey(home: string, core: string, project: string, forge: boolean, flags: string[]): string {
  const env = process.env;
  const settings = Object.keys(env).filter((key) => key.startsWith("TSN_") || key.startsWith("V2_")
    || key === "CC" || key === "PATH").sort();
  const hash = createHash("sha256");
  hash.update(JSON.stringify([core, home, project, forge, flags, settings.map((key) => [key, env[key]])]));
  const paths = [core, process.execPath, findProgram(cCompiler(forge)) ?? cCompiler(forge)];
  for (const root of ["rt", "tools/forge"]) {
    const directory = join(home, root);
    for (const name of readdirSync(directory, { recursive: true, encoding: "utf8" }).sort()) {
      if (isFile(join(directory, name))) paths.push(join(directory, name));
    }
  }
  const triple = env.TSN_FORGE_TRIPLE ? env.TSN_FORGE_TRIPLE + "/" : "";
  for (const path of ["tools/v2-libs.sh", "tools/v2-rtpgo-cc.sh",
    `net/target/${triple}release/libtsn_net.a`, `icu/target/${triple}release/libtsn_icu.a`]) {
    paths.push(join(home, path));
  }
  for (const path of paths) hash.update(JSON.stringify([relative(home, path), stamp(path)]));
  return hash.digest("hex");
}

function fingerprint(key: string, deps: string[], project: string[]): string {
  const hash = createHash("sha256").update(key);
  for (const file of deps) {
    hash.update(JSON.stringify(file));
    if (file.startsWith(absent)) {
      if (stamp(file)) throw new Error("Module lookup path now exists");
    } else if (file.startsWith(directory)) {
      if (!stamp(file)) throw new Error("Lookup directory changed");
    } else {
      hash.update(readFileSync(file));
      // Match the real-path check in src/driver.rs.
      if (pathSensitive(file)) {
        const target = realpathSync(file);
        if (target !== file) hash.update(JSON.stringify(["json-realpath", target]));
      }
    }
  }
  for (const file of project) {
    hash.update(JSON.stringify([file, stamp(file)]));
    if (file.endsWith(".json") && isFile(file)) hash.update(readFileSync(file));
  }
  return hash.digest("hex");
}

export interface CachedBuild {
  executable: string;
  deps: string[];
}

export function lookup(cache: string, key: string, project: string[]): CachedBuild | undefined {
  try {
    const deps = dependencyList(join(cache, "run", key + ".deps"));
    if (!deps.length) return undefined;
    const executable = join(cache, "bin", fingerprint(key, deps, project));
    if (!isFile(executable)) return undefined;
    const now = new Date();
    utimesSync(executable, now, now);
    return { executable, deps };
  } catch {
    return undefined;
  }
}

export function store(cache: string, key: string, deps: string[], project: string[],
    executable: string, started: number, before: string): string {
  if (!deps.length || snapshot(project) !== before) return executable;
  const bin = join(cache, "bin");
  let destination = executable;
  try {
    const changed = (file: string) => !file.startsWith(absent) && !file.startsWith(directory) && statSync(file).mtimeMs > started;
    if (deps.some(changed)) return executable;
    const cached = join(bin, fingerprint(key, deps, project));
    if (deps.some(changed)) return executable;
    mkdirSync(bin, { recursive: true });
    const run = join(cache, "run");
    mkdirSync(run, { recursive: true });
    const manifest = join(run, key + ".deps");
    const temporary = manifest + "." + process.pid;
    writeFileSync(temporary, deps.join("\n") + "\n");
    try {
      renameSync(executable, cached);
      destination = cached;
      renameSync(temporary, manifest);
    } finally {
      rmSync(temporary, { force: true });
    }

    const entries = readdirSync(bin).map((name) => {
      const file = join(bin, name);
      return { file, modified: statSync(file, { throwIfNoEntry: false })?.mtimeMs ?? 0 };
    });
    entries.sort((a, b) => b.modified - a.modified);
    for (const entry of entries.slice(64)) {
      if (entry.file !== destination) rmSync(entry.file, { force: true });
    }
  } catch {
    // Cache writes are best effort after a successful link.
  }
  return destination;
}
