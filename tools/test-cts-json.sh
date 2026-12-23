#!/usr/bin/env bash
# Run from the repository root with Node 24, @types/node and TSN pointing to a tsn executable.
set -euo pipefail
tsn=$(command -v "${TSN:-tsn}")
[[ $tsn == /* ]] || tsn=$PWD/$tsn
tmp=$(mktemp -d "$PWD/.cts-json.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
export TSN_CACHE_DIR=$tmp/cache
unset TSN_NO_TYPECHECK
echo '{"count":17,"enabled":false}' >data.json
echo '{invalid' >broken.json
cat > load.cts <<'SRC'
const a: { count: number, enabled: boolean } = require("./data.json")
function again() { return require(`././data.json`) }
function local(require: (s: string) => string) {
    return require("./broken.json") + " " + require("./data.json")
}
console.log(a.count, a.enabled, a === again())
a.count++
console.log(again().count, local(s => "local:" + s))
SRC
cat > missing.cts <<'SRC'
try {
    console.log(require("./optional.json").value)
} catch (err: any) {
    console.log(err.code)
}
SRC
match() {
    local file=$1 status=$2
    node "$file" >gold
    if ! "$tsn" run -v "$file" >got 2>log; then cat log; exit 1; fi
    diff -u gold got
    grep -Fq "tsn: $status" log || { cat log; exit 1; }
    echo "$file $status"; cat got
}
"$tsn" check load.cts
match load.cts compiling
match load.cts 'up to date'
# This name is passed only to a parameter, so changing the file must be a cache hit.
echo '{still invalid' >broken.json
match load.cts 'up to date'
echo '{"count":18,"enabled":false}' >data.json
match load.cts compiling
match load.cts 'up to date'
"$tsn" run --backend c load.cts >got
diff -u gold got
echo C_OK
TSN2_GC_STRESS=1 "$tsn" run --backend forge load.cts >got
diff -u gold got
echo FORGE_GC_OK
mkdir sub
ln -s ../data.json sub/link.json
echo 'console.log(require("./sub/link.json") === require("./data.json"))' >alias.cts
match alias.cts compiling
echo '{"count":23}' >other.json
ln -sfn ../other.json sub/link.json
match alias.cts compiling
echo 'console.log(require("./broken.json"))' >invalid.cts
if "$tsn" run invalid.cts >got 2>log; then exit 1; fi
grep -F 'does not parse' log
match missing.cts compiling
match missing.cts 'up to date'
echo '{"value":"found"}' >optional.json
match missing.cts compiling
rm optional.json
match missing.cts compiling
# LOAD_AS_FILE also tries appended extensions. A higher-priority
# JavaScript file cannot keep returning yesterday's embedded JSON.
echo '{"value":"fallback"}' >optional.json.json
match missing.cts compiling
match missing.cts 'up to date'
echo 'module.exports = {value: "script"}' >optional.json.js
if "$tsn" run missing.cts >got 2>log; then exit 1; fi
grep -F 'resolved to a non-JSON file' log
rm optional.json.js
match missing.cts 'up to date'
cat > builtins.cts <<'SRC'
const path: typeof import("node:path") = require("node:path")
const name = require("node:punycode").toASCII("mañana.example")
const data = require("./data.json")
function own(require: (s: string) => string) {
    return require("node:path") + "|" + require("node:sys")
}
console.log(path === require("path"), path.join("data", name), data.count, own(s => s))
console.log(require("node:module").isBuiltin("node:test/reporters"))
SRC
match builtins.cts compiling
match builtins.cts 'up to date'
"$tsn" run --backend c builtins.cts >got
diff -u gold got
echo CTS_BUILTINS_OK
echo 'const count: number = "bad"; console.log(count, require("./data.json"))' >type.cts
if "$tsn" check type.cts >diag 2>&1; then exit 1; fi
grep -F '2322' diag
echo 'console.log(require("./data.json").count)' >control.cjs
match control.cjs compiling
for ext in mts ts; do
    cp control.cjs control.$ext
    if "$tsn" run control.$ext >got 2>log; then exit 1; fi
    grep -F 'require is not defined' log
done
for ext in mts mjs; do
    echo 'import data from "./data.json" with { type: "json" }; console.log(data.count)' >ok.$ext
    match ok.$ext compiling
    echo 'import data from "./data.json"; console.log(data.count)' >bare.$ext
    if "$tsn" run bare.$ext >got 2>log; then exit 1; fi
    grep -E 'ERR_IMPORT_ATTRIBUTE_MISSING|TSN2099' log
done
# A type-only dependency must not own the emitted JSON object. The first
# file alphabetically can also be a project root unreachable from the entry.
mkdir owners
cd owners
echo '{"count":17}' >data.json
echo 'export type Config = {count:number}; console.log("loaded", require("./data.json").count)' >a.cts
echo 'const config = require("./data.json"); console.log(++config.count, config === require("./data.json"))' >z.cjs
cat >z.mts <<'SRC'
import type { Config } from "./a.cts"
import data from "./data.json" with { type: "json" }
const cfg: Config = data
console.log(cfg.count)
SRC
for entry in z.cjs z.mts; do
    cat >tsconfig.json <<JSON
{"compilerOptions":{"module":"nodenext","target":"es2022","types":["node"],"allowJs":true,"skipLibCheck":true,"noEmit":true,"allowImportingTsExtensions":true,"resolveJsonModule":true},"files":["$entry","a.cts"]}
JSON
    node "$entry" >gold
    "$tsn" run tsconfig.json >got
    diff -u gold got
done
echo CTS_OWNERS_OK
echo CTS_JSON_OK
