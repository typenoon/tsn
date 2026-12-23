// node:module for v2: builtinModules, globalPaths, isBuiltin, createRequire, registerHooks (not supported: it hooks module loading). The
// require it returns resolves (require.resolve follows Node's CommonJS rules: built-ins, relative / absolute files with
// .js / .json / .node, directories with package.json "main" or index, packages up the node_modules chain with package.json
// "exports" under the default Node 24 CommonJS conditions) and loads built-in modules and JSON files; loading JavaScript at
// run time is what a compiled program cannot do, so it says
// `v2: … not supported yet`. Ported from v1 (lib/classes/module.ts, lib/node/module.ts).
import { statSync, readFileSync, realpathSync } from "./fs.ts";
import { fileURLToPath, pathToFileURL, URL } from "./url.ts";
import { cwd, env, execPath, getBuiltinModule } from "./process.ts";
import { invalidArgType, invalidArgValue, codedError, codedTypeError } from "./internal/errors.ts";

declare function __tsn2_unsupported(what: string): never;
declare function __tsn2_null_object(): any;

// Generated from node:module by tools/node-compat/registry.mjs.
export const builtinModules: string[] = [
  "_http_agent", "_http_client", "_http_common", "_http_incoming", "_http_outgoing", "_http_server", "_stream_duplex",
  "_stream_passthrough", "_stream_readable", "_stream_transform", "_stream_wrap", "_stream_writable", "_tls_common",
  "_tls_wrap", "assert", "assert/strict", "async_hooks", "buffer", "child_process", "cluster", "console", "constants",
  "crypto", "dgram", "diagnostics_channel", "dns", "dns/promises", "domain", "events", "fs", "fs/promises", "http",
  "http2", "https", "inspector", "inspector/promises", "module", "net", "os", "path", "path/posix", "path/win32",
  "perf_hooks", "process", "punycode", "querystring", "readline", "readline/promises", "repl", "stream",
  "stream/consumers", "stream/promises", "stream/web", "string_decoder", "sys", "timers", "timers/promises", "tls",
  "trace_events", "tty", "url", "util", "util/types", "v8", "vm", "wasi", "worker_threads", "zlib", "node:sea",
  "node:sqlite", "node:test", "node:test/reporters",
];

Object.freeze(builtinModules);

export function isBuiltin(moduleName: string): boolean {
  if (typeof moduleName !== "string") return false;
  if (moduleName.startsWith("node:")) {
    const rest = moduleName.slice(5);
    return (builtinModules.indexOf(rest) !== -1 && !rest.startsWith("node:")) || builtinModules.indexOf(moduleName) !== -1;
  }
  return builtinModules.indexOf(moduleName) !== -1 && !moduleName.startsWith("node:");
}

function dirOf(p: string): string {
  const i = p.lastIndexOf("/");
  if (i < 0) return ".";
  if (i === 0) return "/";
  return p.slice(0, i);
}

function joinPath(a: string, b: string): string {
  const parts = (a + "/" + b).split("/");
  const out: string[] = [];
  for (const s of parts) {
    if (s === "" || s === ".") continue;
    if (s === "..") {
      if (out.length > 0) out.pop();
      continue;
    }
    out.push(s);
  }
  return "/" + out.join("/");
}

// Node 24 Module._initPaths on POSIX. Expose a startup snapshot. NODE_PATH
// entries are used verbatim, including duplicates and relative paths. Mutating
// this public array cannot change the statically resolved module graph.
declare module "module" {
  export const globalPaths: string[];
}

function initGlobalPaths(): string[] {
  const paths: string[] = [];
  if (env.NODE_PATH) {
    for (const dir of env.NODE_PATH.split(":")) {
      if (dir !== "") paths.push(dir);
    }
  }
  const home = env.HOME;
  if (home) {
    const base = home.startsWith("/") ? home : joinPath(cwd(), home);
    paths.push(joinPath(base, ".node_modules"), joinPath(base, ".node_libraries"));
  }
  paths.push(joinPath(dirOf(dirOf(execPath)), "lib/node"));
  return paths;
}
export const globalPaths: string[] = initGlobalPaths();

// 1 regular file, 2 directory, 0 neither
function kind(p: string): number {
  const st = statSync(p, { throwIfNoEntry: false });
  if (st === undefined) return 0;
  return st.isFile() ? 1 : st.isDirectory() ? 2 : 0;
}

function readText(p: string): string {
  return readFileSync(p, "utf8") as string;
}

function real(p: string): string {
  return realpathSync(p) as string;
}

class ModuleNotFoundError extends Error {
  code: string;
  requireStack: string[];
  constructor(request: string, from: string) {
    super("Cannot find module '" + request + "'\nRequire stack:\n- " + from);
    this.code = "MODULE_NOT_FOUND";
    this.requireStack = [from];
  }
}

function tryFile(p: string): string | undefined {
  if (kind(p) === 1) return p;
  const exts = [".js", ".json", ".node"];
  for (let i = 0; i < exts.length; i++) if (kind(p + exts[i]) === 1) return p + exts[i];
  return undefined;
}

// a directory: package.json "main", else index.js / index.json / index.node
function tryDir(p: string): string | undefined {
  if (kind(p) !== 2) return undefined;
  const pj = p + "/package.json";
  if (kind(pj) === 1) {
    const main = jsonField(readText(pj), "main");
    if (main !== undefined) {
      const m = joinPath(p, main);
      const f = tryFile(m);
      if (f !== undefined) return f;
      const ix = tryFile(m + "/index");
      if (ix !== undefined) return ix;
    }
  }
  return tryFile(p + "/index");
}

function jsonField(text: string, name: string): string | undefined {
  const v: unknown = JSON.parse(text);
  if (typeof v !== "object" || v === null) return undefined;
  const f = (v as Record<string, unknown>)[name];
  return typeof f === "string" ? f : undefined;
}

// The target of subpath sub ("." or "./x") in package.json "exports"; null without an exports field, undefined when it does
// not match (Node: ERR_PACKAGE_PATH_NOT_EXPORTED).
function exportsTarget(text: string, sub: string, isImport: boolean): string | null | undefined {
  const v: unknown = JSON.parse(text);
  if (typeof v !== "object" || v === null) return null;
  const ex = (v as Record<string, unknown>)["exports"];
  if (ex === undefined || ex === null) return null;
  if (typeof ex === "string") return sub === "." ? ex : undefined;
  if (typeof ex !== "object") return undefined;
  const map = ex as Record<string, unknown>;
  const keys = Object.keys(map);
  if (keys.length > 0 && !keys[0].startsWith(".")) return sub === "." ? pickCondition(ex, isImport) ?? undefined : undefined;
  const direct = map[sub];
  if (direct !== undefined && !sub.includes("*") && !sub.endsWith("/")) return pickCondition(direct, isImport) ?? undefined;

  // Node's patternKeyCompare: prefer the longest prefix, then the longest
  // suffix. Choose one key before resolving its target, even when it is null.
  let best = "";
  let bestStar = -1;
  for (const k of keys) {
    const star = k.indexOf("*");
    if (star < 0 || star !== k.lastIndexOf("*") || sub.length < k.length) continue;
    if (star < bestStar || (star === bestStar && k.length <= best.length)) continue;
    if (sub.startsWith(k.slice(0, star)) && sub.endsWith(k.slice(star + 1))) {
      best = k;
      bestStar = star;
    }
  }
  if (bestStar < 0) return undefined;
  const target = pickCondition(map[best], isImport);
  if (target === null || target === undefined) return undefined;
  const mid = sub.slice(bestStar, sub.length - (best.length - bestStar - 1));
  return target.split("*").join(mid);
}

// A null target blocks other conditions. An unmatched condition (undefined)
// allows the next key. Only an explicit array tries alternatives after null.
function pickCondition(v: unknown, isImport: boolean): string | null | undefined {
  if (typeof v === "string") return v;
  if (v === null) return null;
  if (typeof v !== "object") return undefined;
  if (Array.isArray(v)) {
    let blocked = v.length === 0;
    for (const x of v as unknown[]) {
      const t = pickCondition(x, isImport);
      if (t === null) blocked = true;
      else if (t !== undefined) return t;
    }
    return blocked ? null : undefined;
  }
  const r = v as Record<string, unknown>;
  const mode = isImport ? "import" : "require";
  for (const k of Object.keys(r)) {
    if (k === "node" || k === mode || k === "module-sync" || k === "node-addons" || k === "default") {
      const t = pickCondition(r[k], isImport);
      if (t !== undefined) return t;
    }
  }
  return undefined;
}

function resolveFrom(from: string, request: string): string {
  if (isBuiltin(request)) return request;
  const base = dirOf(from);
  // Node's CommonJS lookup treats even "..name" as relative, but searches
  // node_modules for ".name" (Module._resolveLookupPaths).
  if (request.startsWith("./") || request.startsWith("..") || request.startsWith("/") || request === ".") {
    const p = request.startsWith("/") ? joinPath("/", request) : joinPath(base, request);
    const f = tryFile(p) ?? tryDir(p);
    if (f === undefined) throw new ModuleNotFoundError(request, from);
    return real(f);
  }
  const segs = request.split("/");
  const nameLen = request.startsWith("@") ? 2 : 1;
  const pkg = segs.slice(0, nameLen).join("/");
  const rest = segs.slice(nameLen).join("/");
  // Dot-prefixed names bypass package exports and use ordinary file/directory lookup.
  const dotName = request.startsWith(".");
  let dir = base;
  for (;;) {
    if (!dir.endsWith("/node_modules")) {
      const root = joinPath(dir, "node_modules/" + pkg);
      if (dotName || kind(root) === 2) {
        const pj = root + "/package.json";
        if (!dotName && kind(pj) === 1) {
          const sub = rest === "" ? "." : "./" + rest;
          const t = exportsTarget(readText(pj), sub, false);
          if (t !== null) {
            if (t === undefined) {
              throw codedError("ERR_PACKAGE_PATH_NOT_EXPORTED", sub === "." ? `No "exports" main defined in ${pj}` : `Package subpath '${sub}' is not defined by "exports" in ${pj}`);
            }
            const f = joinPath(root, t);
            if (kind(f) !== 1) throw new ModuleNotFoundError(request, from);
            return real(f);
          }
        }
        const p = rest === "" ? root : joinPath(root, rest);
        const f = tryFile(p) ?? tryDir(p);
        if (f !== undefined) return real(f);
      }
    }
    if (dir === "/" || dir === ".") break;
    dir = dirOf(dir);
  }
  throw new ModuleNotFoundError(request, from);
}

function hasUrlScheme(s: string): boolean {
  const colon = s.indexOf(":");
  if (colon <= 0) return false;
  const c0 = s.charCodeAt(0);
  if (!((c0 >= 65 && c0 <= 90) || (c0 >= 97 && c0 <= 122))) return false;
  for (let i = 1; i < colon; i++) {
    const c = s.charCodeAt(i);
    if (!((c >= 65 && c <= 90) || (c >= 97 && c <= 122) || (c >= 48 && c <= 57) || c === 43 || c === 45 || c === 46)) return false;
  }
  return true;
}

// Runtime import.meta.resolve(specifier) from ESM module `fromPath` (src/hir_meta.rs):
// Node's ESM resolution (built-ins, relative/absolute/URL specifiers, node_modules with "import" condition, ERR_MODULE_NOT_FOUND).
export function __importMetaResolve(specifier: unknown, fromPath: string): string {
  const spec = String(specifier);
  if (isBuiltin(spec)) return spec.startsWith("node:") ? spec : "node:" + spec;
  if (spec.startsWith("./") || spec.startsWith("../") || spec.startsWith("/") || spec === "." || spec === "..") {
    return new URL(spec, pathToFileURL(fromPath).href).href;
  }
  if (hasUrlScheme(spec)) return new URL(spec).href;
  if (spec.startsWith(".")) throw codedTypeError("ERR_INVALID_MODULE_SPECIFIER", `Invalid module "${spec}" is not a valid package name imported from ${fromPath}`);
  if (spec === "") throw codedError("ERR_MODULE_NOT_FOUND", `Cannot find package '' imported from ${fromPath}`);
  const segs = spec.split("/");
  const nameLen = spec.startsWith("@") ? 2 : 1;
  if (segs.length < nameLen || segs[0] === "" || (nameLen === 2 && segs[1] === "")) {
    throw codedError("ERR_MODULE_NOT_FOUND", `Cannot find package '${spec}' imported from ${fromPath}`);
  }
  const pkg = segs.slice(0, nameLen).join("/");
  const rest = segs.slice(nameLen).join("/");
  let dir = dirOf(fromPath);
  for (;;) {
    if (!dir.endsWith("/node_modules")) {
      const root = joinPath(dir, "node_modules/" + pkg);
      if (kind(root) === 2) {
        const pj = root + "/package.json";
        if (kind(pj) === 1) {
          const sub = rest === "" ? "." : "./" + rest;
          const t = exportsTarget(readText(pj), sub, true);
          if (t !== null) {
            if (t === undefined) {
              throw codedError("ERR_PACKAGE_PATH_NOT_EXPORTED", sub === "." ? `No "exports" main defined in ${pj}` : `Package subpath '${sub}' is not defined by "exports" in ${pj}`);
            }
            const f = joinPath(root, t);
            if (kind(f) !== 1) throw codedError("ERR_MODULE_NOT_FOUND", `Cannot find module '${f}' imported from ${fromPath}`);
            return pathToFileURL(real(f)).href;
          }
        }
        const p = rest === "" ? root : joinPath(root, rest);
        const f = tryFile(p) ?? tryDir(p);
        if (f !== undefined) return pathToFileURL(real(f)).href;
        throw codedError("ERR_MODULE_NOT_FOUND", `Cannot find module '${p}' imported from ${fromPath}`);
      }
    }
    if (dir === "/" || dir === ".") break;
    dir = dirOf(dir);
  }
  throw codedError("ERR_MODULE_NOT_FOUND", `Cannot find package '${pkg}' imported from ${fromPath}`);
}

// the JSON files the program has required at run time (Node's require.cache: one value per file)
const jsonModules = new Map<string, unknown>();
function requireJson(file: string): unknown {
  if (jsonModules.has(file)) return jsonModules.get(file);
  let text = readText(file);
  if (text.charCodeAt(0) === 0xfeff) text = text.slice(1);
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch (err: any) {
    err.message = file + ": " + err.message;
    throw err;
  }
  jsonModules.set(file, value);
  return value;
}

// createRequire(filename): filename is a file: URL (string or URL object) or an absolute path.
export function createRequire(filename: string | URL): NodeJS.Require {
  let from: string;
  if (filename instanceof URL) from = fileURLToPath(filename);
  else if (typeof filename === "string" && filename.startsWith("file:")) from = fileURLToPath(filename);
  else if (typeof filename === "string" && filename.startsWith("/")) from = filename;
  else throw invalidArgValue("filename", filename, "must be a file URL object, file URL string, or absolute path string");
  const require = (id: string): any => {
    if (typeof id !== "string") throw invalidArgType("id", "string", id);
    if (id === "") throw invalidArgValue("id", id, "must be a non-empty string");
    if (isBuiltin(id)) return getBuiltinModule(id);
    const file = resolveFrom(from, id);
    if (file.endsWith(".node")) throw Object.assign(new Error("Cannot load native addon '" + id + "' (" + file + "): native .node addons are not supported"), { code: "ERR_DLOPEN_FAILED" });
    if (!file.endsWith(".json")) return __tsn2_unsupported("require(" + JSON.stringify(id) + ") from createRequire (loading JavaScript at run time)");
    return requireJson(file);
  };
  const resolve = (request: string, options?: unknown): string => {
    if (typeof request !== "string") throw invalidArgType("request", "string", request);
    if (options !== undefined) __tsn2_unsupported("require.resolve with options");
    return resolveFrom(from, request);
  };
  // Node's created require shares the loader cache. An independent object would
  // silently accept writes and deletions that the compiled loader cannot see.
  const loader = Object.assign(require, { resolve, cache: undefined, main: undefined, extensions: __tsn2_null_object() });
  Object.defineProperty(loader, "cache", {
    enumerable: true, configurable: true,
    get() { return __tsn2_unsupported("require.cache of a createRequire function"); },
  });
  return loader as unknown as NodeJS.Require;
}

// registerHooks({ resolve?, load? }): Node 24's synchronous in-thread module hooks, returning { deregister() }. What the
// hooks do is load modules at run time, which a compiled program cannot do (createRequire's require says so too).
export function registerHooks(...args: unknown[]): never {
  __tsn2_unsupported("module.registerHooks");
}

export default { builtinModules: builtinModules, globalPaths: globalPaths, isBuiltin: isBuiltin, createRequire: createRequire, registerHooks: registerHooks };
