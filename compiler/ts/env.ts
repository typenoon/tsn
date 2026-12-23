import { spawnSync } from "node:child_process";
import { accessSync, constants, realpathSync, statSync } from "node:fs";
import { constants as osConstants } from "node:os";
import { dirname, join, resolve } from "node:path";
import process from "node:process";
import { getSystemErrorMessage } from "node:util";

export const version = "0.5.3";

export function isFile(path: string): boolean {
  return statSync(path, { throwIfNoEntry: false })?.isFile() ?? false;
}

export function findProgram(program: string): string | undefined {
  const candidates = program.includes("/")
    ? [program]
    : (process.env.PATH ?? "").split(":").map((directory) => resolve(directory, program));
  for (const path of candidates) {
    try {
      if (!isFile(path)) continue;
      accessSync(path, constants.X_OK);
      return path;
    } catch {
      continue;
    }
  }
  return undefined;
}

export function coreBinary(): string {
  const configured = process.env.TSN_CORE_BIN;
  if (configured) {
    const core = findProgram(configured);
    if (core) return core;
    throw new Error(`cannot run the Rust compiler core ${configured} (TSN_CORE_BIN): no executable found`);
  }
  const adjacent = join(dirname(process.execPath), "tsn-core");
  if (findProgram(adjacent)) return adjacent;

  let directory = process.cwd();
  for (;;) {
    const fallback = join(directory, "out/oss-typenoon-tsn/target/release/tsn");
    if (findProgram(fallback)) return fallback;
    const parent = dirname(directory);
    if (parent === directory) break;
    directory = parent;
  }
  throw new Error(`cannot find the Rust compiler core; set TSN_CORE_BIN or install tsn-core next to ${process.execPath}`);
}

export function tsnHome(core: string): string {
  if (process.env.TSN_HOME !== undefined) return resolve(process.env.TSN_HOME);
  for (const executable of [process.execPath, core]) {
    let directory = dirname(realpathSync(executable));
    for (;;) {
      if (isFile(join(directory, "rt/tsn2.h"))) return directory;
      const parent = dirname(directory);
      if (parent === directory) break;
      directory = parent;
    }
  }
  throw new Error("cannot find the tsn installation (rt/tsn2.h above the tsn executable); set TSN_HOME");
}

export function cacheDirectory(): string {
  const override = process.env.TSN_CACHE_DIR;
  if (override !== undefined) return resolve(override);
  const xdg = process.env.XDG_CACHE_HOME;
  if (xdg) return join(xdg, "tsn");
  return join(process.env.HOME ?? "/tmp", ".cache/tsn");
}

export function cCompiler(forge: boolean): string {
  if (forge) {
    const cc = process.env.TSN_FORGE_CC;
    if (cc && cc.trim()) return cc;
    return process.platform === "darwin" ? "cc" : "gcc";
  }
  const cc = process.env.CC;
  return process.platform === "darwin" ? (cc && cc.trim() ? cc : "clang") : "gcc";
}

export function missingCompiler(forge: boolean): string | undefined {
  const compilers = [cCompiler(forge)];
  if (forge && compilers[0] !== cCompiler(false)) compilers.push(cCompiler(false));
  for (const cc of compilers) {
    if (findProgram(cc)) continue;
    const from = cc === process.env.TSN_FORGE_CC ? " (from TSN_FORGE_CC)"
      : process.platform === "darwin" && cc === process.env.CC ? " (from CC)" : "";
    const hint = process.platform === "darwin"
      ? "install Apple's command line tools with `xcode-select --install`"
      : "install one with e.g. `sudo apt install build-essential` (Debian/Ubuntu) or the equivalent for your distribution";
    return `no C compiler: \`${cc}\`${from} is not on PATH. tsn compiles and links the program's C with the system C compiler,\n     and a prebuilt tsn installation does not ship one: ${hint}, then run the command again.`;
  }
  return undefined;
}

export function missingRuntimeLibrary(home: string, c: string): string | undefined {
  const triple = process.env.TSN_FORGE_TRIPLE;
  const release = triple ? join(triple, "release") : "release";
  const sets = [
    { dir: "icu", names: ["icu", "icuseg"], description: "Intl's locale-sensitive methods, Intl.Segmenter included" },
    { dir: "net", names: ["net", "sqlite"], description: "node:tls, node:sqlite and fetch's transport" },
  ];
  for (const set of sets) {
    if (!set.names.some((name) => c.includes(`// tsn2-link: ${name}\n`))) continue;
    const path = join(home, set.dir, "target", release, `libtsn_${set.dir}.a`);
    if (isFile(path)) continue;
    return `${path}: missing, and this program needs it (${set.description}).\n     The tsn installation is incomplete: reinstall it with \`curl -fsSL https://tsn.build/install.sh | sh\` to restore the\n     shipped libraries, or build them in a source checkout with \`tools/remote-build.sh --all\` (\`cd ${set.dir} && cargo build --release\`).`;
  }
  return undefined;
}

export function stripExecutable(path: string): void {
  const strip = findProgram("strip");
  if (!strip) {
    console.error(`tsn: --strip: no \`strip\` on PATH (binutils / Apple's command line tools); ${path} is not stripped`);
    return;
  }
  const args = process.platform === "darwin" ? ["-x", path] : [path];
  const result = spawnSync(strip, args, { stdio: "inherit" });
  if (result.error) {
    console.error(`tsn: --strip: cannot run "${strip}": ${result.error.message}; ${path} is not stripped`);
  } else if (result.status !== 0) {
    const state = result.status === null ? "killed by a signal" : `exit code ${result.status}`;
    console.error(`tsn: --strip: \`strip\` failed on ${path} (${state}); the executable is not stripped`);
  }
}

export function exitStatus(status: number | null, signal: NodeJS.Signals | null): number {
  return status ?? (signal ? 128 + (osConstants.signals[signal] ?? 0) : 2);
}

export function systemError(error: unknown): string {
  const err = error as NodeJS.ErrnoException;
  const number = err.errno;
  if (typeof number !== "number" || number >= 0) return err.message;
  const message = getSystemErrorMessage(number);
  return `${message.slice(0, 1).toUpperCase()}${message.slice(1)} (os error ${-number})`;
}
