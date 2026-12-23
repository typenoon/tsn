// Feed the runtime part of npm::Modules::new from TSNS. Callers keep the
// original site for attributes and diagnostics, even for cached lookups.
import { handles, isJsName, isTextName, isTsName } from "./npm.ts";
import { parentPath, type Cached, type Resolution } from "./resolve.ts";
import { NONE, type Snapshot, type Specifier } from "./snapshot.ts";

// undefined leaves the site to the checker or builtin loader. A failed
// runtime lookup remains distinct from a checker-owned site.
export function runtimeTarget(snapshot: Snapshot, resolver: Cached, site: Specifier): Resolution | undefined {
  const from = snapshot.string(snapshot.file(snapshot.node(site.node).file).path);
  const target = site.target === NONE ? undefined : snapshot.string(snapshot.file(site.target).path);
  return resolveSite(resolver, from, site, target);
}

export function resolveSite(resolver: Cached, from: string, site: Omit<Specifier, "node">,
                            target: string | undefined): Resolution | undefined {
  if (!isJsName(from) && !isTsName(from)) return undefined;
  const spec = site.text;
  const text = site.loader === "import" && site.textAttribute;
  if (!text && !handles(resolver.fs, from, spec)) return undefined;
  let checkerHasTs = false;
  if (site.loader === "import" && !isJsName(from) && !text && !isTextName(spec) && target !== undefined) {
    checkerHasTs = !isJsName(target) && !target.endsWith(".json");
  }
  // Workspace paths use the checker. A package imports map gets first
  // choice for #aliases, since its runtime conditions can differ from types.
  if (checkerHasTs && !spec.startsWith("#")) return undefined;
  const result = resolver.resolve(parentPath(from) ?? "/", spec, site.loader, site.probeSubpath);
  if (!result.ok && checkerHasTs) return undefined;
  return result;
}
