#!/usr/bin/env bash
# TypeScript 7.1.2 checker regressions. These tests run without native code generation.
set -euo pipefail
tsn=$(realpath "$(command -v "${1:-tsn}")")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
export TSN_NO_TELEMETRY=1 TSN_CACHE_DIR="$work/cache"
unset TSN_NO_TYPECHECK

cat >tsconfig.json <<'JSON'
{
  "compilerOptions": {
    "strict": true, "noEmit": true, "types": [],
    "module": "esnext", "moduleResolution": "bundler", "moduleDetection": "legacy",
    "target": "es2026", "lib": ["es2026", "esnext.promise", "esnext.sharedmemory"],
    "resolveJsonModule": true,
    "rewriteRelativeImportExtensions": true,
    "disableDynamicImportExtensionRewriting": true
  },
  "files": ["main.ts", "assets.d.ts"]
}
JSON
cat >assets.d.ts <<'TS'
declare module "*.asset" { export type Tag = "plain"; }
declare module "*.asset" with { type: "raw" } { export type Tag = "text"; }
TS

# The previous nightly selected the fallback declaration.
mkdir -p node_modules/shapes/current
cat >node_modules/shapes/package.json <<'JSON'
{"name":"shapes","types":"index.d.ts","typesVersions":{">=7.1.2":{"*":["current/*"]}}}
JSON
echo 'export type Branch = "early";' >node_modules/shapes/index.d.ts
echo 'export type Branch = "stable";' >node_modules/shapes/current/index.d.ts

cat >main.ts <<'TS'
import type { Branch } from "shapes";
import type { Tag as Plain } from "./data.asset";
import type { Tag as Raw } from "./data.asset" with { type: "raw" };
const branch: Branch = "stable";
const plain: Plain = "plain";
const raw: Raw = "text";
const n: ReturnType<typeof Math.sumPrecise> = 3;
type Input = { name: Promise<string> };
type Values = Awaited<ReturnType<typeof Promise.allKeyed<Input>>>;
const person: Values["name"] = "ok";
type Narrow<A, B extends A> = B;
type Guarded<A extends number, B extends A> = [A] extends [B] ? never : Narrow<A, B>;
TS
"$tsn" check tsconfig.json

reject() {
    local project=$1 expected=$2 status=0
    shift 2
    "$tsn" check --format json "$project" >report.json || status=$?
    if [[ $status != "$expected" ]]; then
        cat report.json >&2
        echo "Expected exit $expected for $project, got $status" >&2
        exit 1
    fi
    python3 -I - "$@" <<'PY'
import json, sys

with open("report.json") as f:
    report = json.load(f)
seen = [f"{d['file']}:{d['line']}:{d['code']}" for d in report["diagnostics"]]
if seen != sys.argv[1:] or report["errors"] != len(seen) or report["omitted"]:
    raise SystemExit(f"Expected {sys.argv[1:]}, got {report}")
PY
}

cat >bad.json <<'JSON'
{"extends":"./tsconfig.json","compilerOptions":{"disableDynamicImportExtensionRewriting":"on"}}
JSON
reject bad.json 2 bad.json:1:TS5024

# Check each inferred type and keep a distributed conditional alongside the
# non-distributed control. The stable Atomics.pause signature takes no argument.
cat >>main.ts <<'TS'
const early: Branch = "early";
const wrongRaw: Raw = "plain";
const wrongPlain: Plain = "text";
const wrongName: Values["name"] = 42;
type Distributed<A extends number, B extends A> = A extends B ? never : Narrow<A, B>;
Atomics.pause(1);
TS
reject tsconfig.json 1 main.ts:13:TS2322 main.ts:14:TS2322 main.ts:15:TS2322 \
    main.ts:16:TS2322 main.ts:17:TS2344 main.ts:18:TS2554
# The previous fork suppressed both errors. An unqualified wildcard can
# describe an attributed import even when the JSON file exists on disk.
echo '{"count":2}' >data.json
cat >assets.d.ts <<'TS'
declare module "*.json" { const value: unknown; export default value; }
TS
cat >main.ts <<'TS'
import data from "./data.json" with { type: "json" };
const count: number = data.count;
interface Link<S extends Link<S>> { next: S; }
type Part<T extends Link<T>> = T extends Link<T> ? T : never;
TS
reject tsconfig.json 1 main.ts:2:TS18046 main.ts:4:TS2344
echo 'PASS TypeScript 7.1.2 configuration, declarations and diagnostics'
