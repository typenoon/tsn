// Runtime module resolution mirrors src/resolve.rs. The filesystem is injectable
// so callers can resolve against either a project snapshot or the operating system.
import { readFileSync, realpathSync, statSync } from "node:fs";
import { asObject, parseJson } from "./resolve-json.ts";
import type { Json } from "./resolve-json.ts";

export type Kind = "import" | "require";
export type Format = "esm" | "cjs" | "json" | "other";

export interface Fs {
  isFile(path: string): boolean;
  isDir(path: string): boolean;
  read(path: string): string | undefined;
  real(path: string): string;
}

export class OsFs implements Fs {
  isFile(path: string): boolean {
    if (path.includes("\0")) return false;
    try {
      return statSync(path, { throwIfNoEntry: false })?.isFile() ?? false;
    } catch {
      return false;
    }
  }

  isDir(path: string): boolean {
    if (path.includes("\0")) return false;
    try {
      return statSync(path, { throwIfNoEntry: false })?.isDirectory() ?? false;
    } catch {
      return false;
    }
  }

  read(path: string): string | undefined {
    if (path.includes("\0")) return undefined;
    try {
      return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(readFileSync(path));
    } catch {
      return undefined;
    }
  }

  real(path: string): string {
    if (path.includes("\0")) return path;
    try {
      return realpathSync.native(path);
    } catch {
      return path;
    }
  }
}

export type Resolution = { readonly ok: true; readonly path: string } | { readonly ok: false; readonly error: string };

export function isPathSpec(spec: string): boolean {
  return spec.startsWith("./") || spec.startsWith("../") || spec.startsWith("/") || spec === "." || spec === "..";
}

// POSIX Path::join replaces the base for an absolute child and leaves lexical
// components intact until the caller requests normalization.
export function joinPath(base: string, child: string): string {
  return child.startsWith("/") || base === "" ? child : base.endsWith("/") ? base + child : base + "/" + child;
}

function endOfPath(path: string): number {
  let end = path.length;
  for (;;) {
    while (end > 1 && path[end - 1] === "/") end--;
    if (end < 2 || path[end - 1] !== "." || path[end - 2] !== "/") return end;
    end--;
  }
}

export function parentPath(path: string): string | undefined {
  const end = endOfPath(path);
  if (end === 0 || (end === 1 && path[0] === "/")) return undefined;
  const slash = path.slice(0, end).lastIndexOf("/");
  if (slash < 0) return "";
  return path.slice(0, endOfPath(path.slice(0, slash + 1)));
}

function fileName(path: string): string {
  const end = endOfPath(path);
  const name = path.slice(0, end).split("/").pop() ?? "";
  return name === "." || name === ".." ? "" : name;
}

export function normalize(path: string): string {
  const parts: string[] = [];
  for (const part of path.split("/")) {
    if (part === "..") parts.pop();
    else if (part !== "" && part !== ".") parts.push(part);
  }
  return (path.startsWith("/") ? "/" : "") + parts.join("/");
}

function components(path: string): string[] {
  const parts: string[] = [];
  if (path.startsWith("/")) parts.push("/");
  else if (path === "." || path.startsWith("./")) parts.push(".");
  for (const part of path.split("/")) {
    if (part !== "" && part !== ".") parts.push(part);
  }
  return parts;
}

function withinRoot(path: string, root: string): boolean {
  const parts = components(path);
  const prefix = components(root);
  return prefix.every((part, i) => parts[i] === part);
}

function success(path: string): Resolution {
  return { ok: true, path };
}

function failure(error: string): Resolution {
  return { ok: false, error };
}

function directoryImport(path: string, dir: string): Resolution {
  return failure(`Directory import '${path}' is not supported resolving ES modules imported from ${dir}`);
}

/** Built-in modules are handled by the caller. */
export function resolve(fs: Fs, dir: string, spec: string, kind: Kind, probeSubpath = false): Resolution {
  let found: Resolution | undefined;
  if (isPathSpec(spec)) {
    const path = normalize(joinPath(dir, spec));
    if (kind === "import") {
      if (spec.endsWith("/") || fs.isDir(path)) return directoryImport(path, dir);
      if (fs.isFile(path)) found = success(path);
    } else {
      const pathFound = cjsFileOrDir(fs, path);
      if (pathFound !== undefined) found = success(pathFound);
    }
  } else if (kind === "require" && spec.startsWith(".")) {
    const pathFound = cjsDotFile(fs, dir, spec);
    if (pathFound !== undefined) found = success(pathFound);
  } else {
    found = spec.startsWith("#") ? packageImports(fs, dir, spec, kind) : packageResolve(fs, dir, spec, kind, probeSubpath);
  }
  if (found === undefined) return failure(`Cannot find module '${spec}' imported from ${dir}`);
  return found.ok ? success(fs.real(found.path)) : found;
}

// CommonJS probes bare dot names as files or directories, without consulting exports.
function cjsDotFile(fs: Fs, dir: string, spec: string): string | undefined {
  if (spec.startsWith("..")) return cjsFileOrDir(fs, normalize(joinPath(dir, spec)));
  for (let current: string | undefined = dir; current !== undefined; current = parentPath(current)) {
    if (fileName(current) === "node_modules") continue;
    const path = cjsFileOrDir(fs, normalize(joinPath(joinPath(current, "node_modules"), spec)));
    if (path !== undefined) return path;
  }
  return undefined;
}

interface PackageSpec {
  name: string;
  subpath: string;
}

function splitPackage(spec: string): PackageSpec | undefined {
  let end = spec.indexOf("/");
  if (spec.startsWith("@")) {
    if (end < 0) return undefined;
    end = spec.indexOf("/", end + 1);
  }
  if (end < 0) end = spec.length;
  const name = spec.slice(0, end);
  if (name === "" || name.startsWith(".") || name.includes("\\") || name.includes("%")) return undefined;
  return { name, subpath: "." + spec.slice(end) };
}

function property(value: Json | undefined, key: string): Json | undefined {
  return asObject(value)?.get(key);
}

function metadata(fs: Fs, root: string): Json | undefined {
  const text = fs.read(joinPath(root, "package.json"));
  return text === undefined ? undefined : parseJson(text);
}

interface PackageScope {
  root: string;
  value: Json | undefined;
}

function nearestPackage(fs: Fs, dir: string): PackageScope | undefined {
  for (let current: string | undefined = dir; current !== undefined; current = parentPath(current)) {
    const text = fs.read(joinPath(current, "package.json"));
    if (text !== undefined) {
      const value = parseJson(text);
      return value === undefined ? undefined : { root: current, value };
    }
  }
  return undefined;
}

function selfExports(scope: PackageScope | undefined, name: string): Json | undefined {
  return scope !== undefined && property(scope.value, "name") === name ? (property(scope.value, "exports") ?? undefined) : undefined;
}

function installedPackage(fs: Fs, dir: string, name: string): PackageScope | undefined {
  for (let current: string | undefined = dir; current !== undefined; current = parentPath(current)) {
    if (fileName(current) === "node_modules") continue;
    const root = joinPath(joinPath(current, "node_modules"), name);
    if (fs.isDir(root)) return { root, value: metadata(fs, root) };
  }
  return undefined;
}

/** Missing package name for a bare ESM specifier, including its scope. */
export function esmMissingPackage(fs: Fs, dir: string, spec: string): string | undefined {
  if (isPathSpec(spec) || spec.startsWith("#")) return undefined;
  const pkg = splitPackage(spec);
  if (pkg === undefined) return undefined;
  if (property(nearestPackage(fs, dir)?.value, "name") === pkg.name) return undefined;
  // This check tests every ancestor, including directories named node_modules.
  for (let current: string | undefined = dir; current !== undefined; current = parentPath(current)) {
    if (fs.isDir(joinPath(joinPath(current, "node_modules"), pkg.name))) return undefined;
  }
  return pkg.name;
}

function missingFile(fs: Fs, path: string): string | undefined {
  return !fs.isFile(path) && !fs.isDir(path) ? path : undefined;
}

/** Missing exact ESM path, or a missing subpath of a package without exports. */
export function esmMissingFile(fs: Fs, dir: string, spec: string): string | undefined {
  if (isPathSpec(spec)) {
    return spec.endsWith("/") ? undefined : missingFile(fs, normalize(joinPath(dir, spec)));
  }
  if (spec.startsWith("#")) return undefined;
  const pkg = splitPackage(spec);
  if (pkg === undefined || selfExports(nearestPackage(fs, dir), pkg.name) !== undefined) return undefined;
  const installed = installedPackage(fs, dir, pkg.name);
  if (installed === undefined || property(installed.value, "exports") != null || pkg.subpath === ".") {
    return undefined;
  }
  return missingFile(fs, normalize(joinPath(installed.root, pkg.subpath)));
}

/** Whether require fails because a path or package is missing. */
export function cjsMissing(fs: Fs, dir: string, spec: string): boolean {
  if (isPathSpec(spec)) return cjsFileOrDir(fs, normalize(joinPath(dir, spec))) === undefined;
  if (spec.startsWith(".")) return cjsDotFile(fs, dir, spec) === undefined;
  if (spec.startsWith("#")) return false;
  const pkg = splitPackage(spec);
  if (pkg === undefined || selfExports(nearestPackage(fs, dir), pkg.name) !== undefined) return false;
  const installed = installedPackage(fs, dir, pkg.name);
  if (installed === undefined) return true;
  if (property(installed.value, "exports") != null || pkg.subpath === ".") return false;
  return cjsFileOrDir(fs, normalize(joinPath(installed.root, pkg.subpath))) === undefined;
}

/** The parser can provide a lazy syntax check for .js files without a known package type. */
export function format(fs: Fs, path: string, hasEsmSyntax: () => boolean): Format {
  const name = fileName(path);
  const dot = name.lastIndexOf(".");
  const ext = dot > 0 ? name.slice(dot) : "";
  switch (ext) {
    case ".mjs": return "esm";
    case ".cjs": return "cjs";
    case ".json": return "json";
    case ".js": {
      const type = property(nearestPackage(fs, parentPath(path) ?? "/")?.value, "type");
      if (type === "module") return "esm";
      if (type === "commonjs") return "cjs";
      return hasEsmSyntax() ? "esm" : "cjs";
    }
    default: return "other";
  }
}

function packageResolve(fs: Fs, dir: string, spec: string, kind: Kind, probeSubpath = false): Resolution | undefined {
  const pkg = splitPackage(spec);
  if (pkg === undefined) return failure(`Invalid module specifier '${spec}' imported from ${dir}`);
  const scope = nearestPackage(fs, dir);
  if (scope !== undefined) {
    const exports = selfExports(scope, pkg.name);
    if (exports != null) return packageExports(fs, scope.root, pkg.subpath, exports, kind);
  }
  const installed = installedPackage(fs, dir, pkg.name);
  if (installed === undefined) return undefined;
  const { root, value } = installed;
  const exports = property(value, "exports");
  if (exports != null) return packageExports(fs, root, pkg.subpath, exports, kind);

  const main = property(value, "main");
  let found: string | undefined;
  if (pkg.subpath === ".") {
    if (kind === "import") {
      found = legacyMain(fs, root, typeof main === "string" ? main : undefined);
    } else {
      if (typeof main === "string") found = cjsFileOrDir(fs, normalize(joinPath(root, main)));
      found ??= cjsIndex(fs, root);
    }
  } else {
    const path = normalize(joinPath(root, pkg.subpath));
    if (kind === "import") {
      // Only a static TypeScript site can opt in, after exports and the
      // package root have both been handled with normal import conditions.
      if (probeSubpath) {
        found = pkg.subpath.endsWith("/") ? cjsDir(fs, path) : cjsFileOrDir(fs, path);
      }
      if (found === undefined && fs.isDir(path)) return directoryImport(path, dir);
      if (!probeSubpath && fs.isFile(path)) found = path;
    } else {
      found = cjsFileOrDir(fs, path);
    }
  }
  return found === undefined ? undefined : success(found);
}

const indexNames = ["index.js", "index.json", "index.node"];
const probeExtensions = [".js", ".json", ".node"];

function legacyMain(fs: Fs, root: string, main: string | undefined): string | undefined {
  if (main !== undefined) {
    for (const suffix of ["", ".js", ".json", ".node", "/index.js", "/index.json", "/index.node"]) {
      const path = normalize(joinPath(root, main + suffix));
      if (fs.isFile(path)) return path;
    }
  }
  return cjsIndex(fs, root);
}

function cjsFile(fs: Fs, path: string): string | undefined {
  if (fs.isFile(path)) return path;
  for (const ext of probeExtensions) {
    const candidate = path + ext;
    if (fs.isFile(candidate)) return candidate;
  }
  return undefined;
}

function cjsFileOrDir(fs: Fs, path: string): string | undefined {
  return cjsFile(fs, path) ?? cjsDir(fs, path);
}

function cjsDir(fs: Fs, path: string): string | undefined {
  if (!fs.isDir(path)) return undefined;
  const main = property(metadata(fs, path), "main");
  if (typeof main === "string") {
    const candidate = normalize(joinPath(path, main));
    const found = cjsFile(fs, candidate) ?? cjsIndex(fs, candidate);
    if (found !== undefined) return found;
  }
  return cjsIndex(fs, path);
}

function cjsIndex(fs: Fs, dir: string): string | undefined {
  for (const name of indexNames) {
    const path = joinPath(dir, name);
    if (fs.isFile(path)) return path;
  }
  return undefined;
}

interface MatchedTarget {
  value: Json;
  star?: string;
}

function packageExports(fs: Fs, root: string, subpath: string, exports: Json, kind: Kind): Resolution {
  const entries = asObject(exports)?.entries;
  const first = entries?.[0];
  if (entries && first) {
    for (const entry of entries) {
      if (entry.key.startsWith(".") !== first.key.startsWith(".")) {
        return failure(`Invalid package config ${root}/package.json. "exports" cannot contain some keys starting with '.' and some not. The exports object must either be an object of package subpath keys or an object of main entry condition name keys only.`);
      }
    }
  }
  const target = first?.key.startsWith(".")
    ? matchMap(exports, subpath)
    : subpath === "." ? { value: exports } : undefined;
  const found = target === undefined ? undefined : resolveTarget(fs, root, target.value, target.star, kind, false);
  return found ?? failure(`Package subpath '${subpath}' is not defined by "exports" in ${root}/package.json`);
}

function packageImports(fs: Fs, dir: string, spec: string, kind: Kind): Resolution {
  const scope = nearestPackage(fs, dir);
  if (scope === undefined) return failure(`Package import specifier "${spec}" is not defined imported from ${dir}`);
  const target = matchMap(property(scope.value, "imports"), spec);
  const found = target === undefined ? undefined : resolveTarget(fs, scope.root, target.value, target.star, kind, true);
  return found ?? failure(`Package import specifier "${spec}" is not defined in package ${scope.root}/package.json`);
}

function matchMap(map: Json | undefined, key: string): MatchedTarget | undefined {
  const object = asObject(map);
  if (object === undefined) return undefined;
  for (const entry of object.entries) {
    if (entry.key === key && !entry.key.includes("*")) return { value: entry.value };
  }
  let best: MatchedTarget | undefined;
  let bestPrefix = -1;
  let bestLength = 0;
  for (const entry of object.entries) {
    const pattern = entry.key;
    const star = pattern.indexOf("*");
    if (star < 0 || pattern.indexOf("*", star + 1) >= 0 || key.length < pattern.length) continue;
    const prefix = pattern.slice(0, star);
    const suffix = pattern.slice(star + 1);
    if (!key.startsWith(prefix) || !key.endsWith(suffix)) continue;
    if (star < bestPrefix || (star === bestPrefix && pattern.length <= bestLength)) continue;
    bestPrefix = star;
    bestLength = pattern.length;
    best = { value: entry.value, star: key.slice(star, key.length - suffix.length) };
  }
  return best;
}

function isCondition(condition: string, kind: Kind): boolean {
  return condition === kind || condition === "node" || condition === "module-sync"
    || condition === "node-addons" || condition === "default";
}

function resolveTarget(
  fs: Fs, root: string, target: Json, star: string | undefined, kind: Kind, imports: boolean,
): Resolution | undefined {
  const selected = selectTarget(fs, root, target, star, kind, imports);
  if (selected == null || (selected.ok && !fs.isFile(selected.path))) return undefined;
  return selected;
}

// undefined means no condition matched. null blocks later conditions, but an
// array may continue to another candidate. Only test existence after selection.
function selectTarget(
  fs: Fs, root: string, target: Json, star: string | undefined, kind: Kind, imports: boolean,
): Resolution | null | undefined {
  if (target === null) return null;
  if (typeof target === "string") {
    const spec = star === undefined ? target : target.split("*").join(star);
    if (imports && !spec.startsWith("./") && !spec.startsWith("../") && !spec.startsWith("/")) {
      return packageResolve(fs, root, spec, kind) ?? null;
    }
    if (spec.startsWith("./")) {
      const path = normalize(joinPath(root, spec));
      if (withinRoot(path, root)) return success(path);
    }
    return failure(`Invalid "exports" target "${spec}" in ${root}/package.json`);
  }
  if (Array.isArray(target)) {
    let last: Resolution | null | undefined = target.length === 0 ? null : undefined;
    for (const item of target) {
      const result = selectTarget(fs, root, item, star, kind, imports);
      if (result?.ok) return result;
      if (result !== undefined) last = result;
    }
    return last;
  }
  const object = asObject(target);
  if (object === undefined) return failure(`Invalid package target in ${root}/package.json`);
  for (const entry of object.entries) {
    if (/^(0|[1-9][0-9]*)$/.test(entry.key) && Number(entry.key) < 4294967295) {
      return failure(`Invalid package config ${root}/package.json. "exports" cannot contain numeric property keys.`);
    }
  }
  for (const entry of object.entries) {
    if (!isCondition(entry.key, kind)) continue;
    const result = selectTarget(fs, root, entry.value, star, kind, imports);
    if (result !== undefined) return result;
  }
  return undefined;
}

/** Both successful lookups and errors are memoized for the lifetime of a resolution pass. */
export class Cached {
  private readonly memo = new Map<string, Resolution>();

  readonly fs: Fs;

  constructor(fs: Fs) {
    this.fs = fs;
  }

  resolve(dir: string, spec: string, kind: Kind, probeSubpath = false): Resolution {
    const key = JSON.stringify([dir, spec, kind, probeSubpath]);
    const previous = this.memo.get(key);
    if (previous !== undefined) return previous;
    const result = resolve(this.fs, dir, spec, kind, probeSubpath);
    this.memo.set(key, result);
    return result;
  }
}
