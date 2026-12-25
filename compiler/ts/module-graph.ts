import { edgeSource } from "./edge-policy.ts";
import { builtinName, isJsName, isTextName, isTsName } from "./npm.ts";
import { Cached, format, joinPath, type Fs } from "./resolve.ts";
import { resolveSite } from "./resolve-snapshot.ts";
import { NONE, type Snapshot, type Specifier } from "./snapshot.ts";

type TargetKind = "builtin" | "checker" | "esm" | "cjs" | "json" | "text" | "native-addon" | "unresolved" | "unknown-builtin";
type Target = [kind: TargetKind, path: string | null];
export type ModuleEdge = [
  from: string, start: number, end: number, site: Specifier["kind"], specifier: string,
  kind: TargetKind, target: string | null,
];

const unresolved: Target = ["unresolved", null];

// The registry that the generated module of node:vm's literal scripts imports
// (VM_SCRIPTS_SPEC and VM_SCRIPTS_REGISTRY in src/nodelib.rs).
const VM_SCRIPTS_SPEC = "tsn:vm-scripts";
const VM_SCRIPTS_REGISTRY = "internal/vm_scripts";

// tsrs_ast::Kind values pinned by the TSNS encoder.
const IDENTIFIER = 79;
const EXPORT_KEYWORD = 94;
const META_PROPERTY = 238;
const IMPORT_DECLARATION = 274;
const EXPORT_ASSIGNMENT = 279;
const EXPORT_DECLARATION = 280;

function hasEsmSyntax(snapshot: Snapshot, file: number): boolean {
  const source = snapshot.file(file);
  const root = snapshot.node(source.root);
  for (let i = 0; i < root.childCount; i++) {
    const statement = snapshot.node(root.firstChild + i);
    if (statement.kind === IMPORT_DECLARATION || statement.kind === EXPORT_DECLARATION ||
      statement.kind === EXPORT_ASSIGNMENT) return true;
    for (let j = 0; j < statement.childCount; j++) {
      if (snapshot.node(statement.firstChild + j).kind === EXPORT_KEYWORD) return true;
    }
  }
  // The TSNS node range includes nested expressions. A MetaProperty's
  // name distinguishes import.meta from new.target.
  for (let i = source.root; i < source.root + source.nodeCount; i++) {
    const node = snapshot.node(i);
    if (node.kind !== META_PROPERTY || node.childCount !== 1) continue;
    const name = snapshot.node(node.firstChild);
    if (name.kind === IDENTIFIER && name.text !== NONE && snapshot.string(name.text) === "meta") return true;
  }
  return false;
}

/** Select explicit literal edges in the program the compiler loaded. */
export function moduleEdges(snapshot: Snapshot, fs: Fs, nodeLib: string): ModuleEdge[] {
  const files: GraphFile[] = [];
  for (let file = 0; file < snapshot.fileCount; file++) {
    const path = snapshot.string(snapshot.file(file).path);
    const sites: GraphSite[] = [];
    for (const site of snapshot.specifiers(file)) {
      const node = snapshot.node(site.node);
      sites.push({ ...site, start: node.start, end: node.end });
    }
    files.push({ path, sites, esmSyntax: path.endsWith(".js") && hasEsmSyntax(snapshot, file) });
  }
  return resolveEdges(files, fs, nodeLib);
}

// The build-time protocol uses only this projection of the frontend program.
// target is the checker file index (or NONE), never the runtime resolution.
type GraphSite = Omit<Specifier, "node"> & { start: number; end: number };
export interface GraphFile {
  path: string;
  sites: GraphSite[];
  esmSyntax: boolean;
  // Live decorator emit only. Imports name the original checker's TS files,
  // not the JS files that the runtime resolver must select.
  emit?: { source: string; format: "esm" | "cjs" | null; imports: [string, string][] };
}

export function resolveEdges(files: GraphFile[], fs: Fs, nodeLib: string): ModuleEdge[] {
  const paths: string[] = [];
  const byPath = new Map<string, number>();
  const byRealPath = new Map<string, number>();
  const outputs = new Map<string, string>();
  const edges: ModuleEdge[] = [];
  for (let file = 0; file < files.length; file++) {
    const path = files[file].path;
    const emit = files[file].emit;
    if (emit !== undefined) outputs.set(emit.source, path);
    paths.push(path);
    byPath.set(path, file);
    const real = fs.real(path);
    if (!byRealPath.has(real)) byRealPath.set(real, file);
  }

  // The runtime filesystem sees virtual files at their exact emitted paths.
  // Package metadata, directories and symlink handling stay on the base FS.
  const resolver = new Cached(outputs.size === 0 ? fs : {
    isFile(path: string) {
      const index = byPath.get(path);
      return (index !== undefined && files[index].emit !== undefined) || fs.isFile(path);
    },
    isDir: path => fs.isDir(path),
    read: path => fs.read(path),
    real: path => fs.real(path),
  });

  for (let file = 0; file < paths.length; file++) {
    const from = paths[file];
    const sites = files[file].sites;
    const emit = files[file].emit;
    const local = new Map<string, string>();
    if (emit !== undefined) {
      for (const pair of emit.imports) {
        const spec = pair[0];
        const path = outputs.get(pair[1]);
        if (path !== undefined && !spec.startsWith("#") && builtinName(spec) === undefined) local.set(spec, path);
      }
    }
    // The frontend includes only supported, unshadowed .cts require calls.
    const allowRequire = from.endsWith(".cts") ||
      (isJsName(from) && fileFormat(from, file) === "cjs");
    const imports = new Map<string, Target>();
    const requires = new Map<string, Target>();
    const subpaths = new Map<string, Target>();

    // Rust keys its runtime module table by importer, specifier and resolution mode.
    // Sites can share an entry even when one has different import attributes.
    for (const site of sites) {
      const targets = site.loader === "require" ? requires : site.probeSubpath ? subpaths : imports;
      if (targets.has(site.text)) continue;
      const output = local.get(site.text);
      if (output !== undefined) {
        targets.set(site.text, npmTarget(from, site, output));
        continue;
      }
      const resolution = resolveSite(resolver, from, site, paths[site.target]);
      if (resolution === undefined) continue;
      targets.set(site.text, resolution.ok ? npmTarget(from, site, resolution.path) : unresolved);
    }

    for (const site of sites) {
      const targets = site.loader === "require" ? requires : site.probeSubpath ? subpaths : imports;
      const runtime = targets.get(site.text);
      const builtin = site.text === VM_SCRIPTS_SPEC ? VM_SCRIPTS_REGISTRY : builtinName(site.text);
      const source = edgeSource(
        site.loader === "require", allowRequire, runtime !== undefined, builtin !== undefined,
        site.kind === "dynamic" && site.text.startsWith("node:"), site.target !== NONE,
      );
      if (source === "skip") continue;
      let target: Target = unresolved;
      if (source === "runtime") {
        target = runtime!;
      } else if (source === "builtin") {
        const path = joinPath(nodeLib, builtin + ".ts");
        if (byPath.has(path)) target = ["builtin", path];
      } else if (source === "unknown-builtin") {
        target = ["unknown-builtin", null];
      } else if (source === "checker") {
        target = ["checker", paths[site.target]];
      }
      edges.push([from, site.start, site.end, site.kind, site.text, target[0], target[1]]);
    }
  }
  return edges;

  function fileFormat(path: string, file: number) {
    const mode = files[file].emit?.format;
    if (mode != null && path === paths[file] && path.endsWith(".js")) return mode;
    return format(fs, path, () => files[file].esmSyntax);
  }

  function npmTarget(from: string, site: GraphSite, path: string): Target {
    const imports = site.loader === "import";
    // A JSON-looking request can resolve to code via an extension or directory.
    if (!imports && from.endsWith(".cts") && (!path.endsWith(".json") || path.endsWith("/.json"))) return unresolved;
    if (imports && site.textAttribute) return ["text", path];
    if (path.endsWith(".json")) return imports && !site.json ? unresolved : ["json", path];
    if (imports && isTextName(path)) return ["text", path];
    if (!imports && path.endsWith(".node")) return ["native-addon", path];
    const file = byPath.get(path) ?? byRealPath.get(path);
    if (file === undefined) return unresolved;
    if (isTsName(path)) return ["esm", paths[file]];
    const kind = fileFormat(path, file);
    return kind === "esm" || kind === "cjs" ? [kind, paths[file]] : unresolved;
  }
}
