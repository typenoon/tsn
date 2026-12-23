#!/usr/bin/env bash
# Requires the Node version used to generate the registry, and a Forge-enabled stage0.
set -euo pipefail
cd "$(dirname "$0")/../.."
node=${NODE:-node}
stage0=${STAGE0:-target/release/tsn}
export TSN_LIB="${TSN_LIB:-$PWD/lib}" TSN_NO_TELEMETRY=1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export TSN_CACHE_DIR=${TSN_CACHE_DIR:-$work/cache}

python3 -B tools/fv/verify_edge_policy.py
python3 -B tools/fv/test_verify_edge_policy.py
python3 -B tools/fv/verify_edge_policy.py --oracle > "$work/expected"
"$node" --input-type=module - "$work/specs" >> "$work/expected" <<'JS'
import { builtinModules, isBuiltin } from "node:module";
import { writeFileSync } from "node:fs";
import { syncRegistry } from "./tools/node-compat/registry.mjs";
syncRegistry(false);
const specs = new Set(["", "node:", "node:unknown", "not-a-package", "node:fs/promises/"]);
for (const id of builtinModules) {
  const name = id.replace(/^node:/, "");
  specs.add(name);
  specs.add("node:" + name);
  specs.add("node:node:" + name);
}
writeFileSync(process.argv[2], JSON.stringify([...specs]));
for (const spec of specs) {
  const name = spec.replace(/^node:/, "");
  const publicBuiltin = !name.startsWith("_") && isBuiltin(spec);
  console.log(JSON.stringify([spec, publicBuiltin ? name : null]));
}
JS

entry=tools/fv/edge_policy.ts
"$node" "$entry" "$work/specs" > "$work/node"
diff -u "$work/expected" "$work/node"
for backend in forge c; do
    flags=(--backend "$backend")
    linker=forge
    if [[ $backend == c ]]; then flags+=(--release); linker=C; fi
    "$stage0" build --no-cache -v "${flags[@]}" "$entry" -o "$work/$backend" 2>"$work/build.log" || {
        cat "$work/build.log" >&2
        exit 1
    }
    grep -Fx "tsn: linking ($linker backend)" "$work/build.log"
    for stress in 0 1; do
        TSN2_GC_STRESS=$stress "$work/$backend" "$work/specs" > "$work/out"
        diff -u "$work/expected" "$work/out"
        echo "PASS edge policy and builtin names ($backend, stress=$stress)"
    done
done
