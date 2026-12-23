#!/usr/bin/env bash
# Run in the source tree with Node 24 and TSN pointing to the compiled core.
set -euo pipefail
export TSN_CORE_BIN=$(command -v "${TSN:-tsn}")
[[ $TSN_CORE_BIN == /* ]] || TSN_CORE_BIN=$PWD/$TSN_CORE_BIN
cli=$(cd "$(dirname "$0")"/.. && pwd)/compiler/ts/cli.ts
tmp=$(mktemp -d "$PWD/.cts-identity.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
unset TSN_NO_TYPECHECK
mkdir one two
echo '{"x":42}' >one/data.json
cp -p one/data.json two/data.json
echo 'console.log(require("./one/data.json") === require("./alias.json"), require("./one/data.json") === require("./dir/data.json"))' >identity.cts
match() {
    local status=$1 expect=$2
    node identity.cts >gold
    grep -Fxq "$expect" gold
    if ! "${driver[@]}" run -v identity.cts >got 2>log; then cat log; exit 1; fi
    grep -Fq "tsn: $status" log || { cat log; exit 1; }
    echo "$mode $status Node=$expect native=$(cat got)"
    diff -u gold got
}
for mode in rust typescript; do
    if [[ $mode == rust ]]; then driver=("$TSN_CORE_BIN"); else driver=(node --no-warnings "$cli"); fi
    export TSN_CACHE_DIR=$tmp/cache-$mode
    ln -sfn one/data.json alias.json
    ln -sfn one dir
    match compiling 'true true'
    match 'up to date' 'true true'
    ln -sfn two/data.json alias.json
    match compiling 'false true'
    match 'up to date' 'false true'
    ln -sfn two dir
    match compiling 'false false'
    match 'up to date' 'false false'
    ln -sfn one/data.json alias.json
    ln -sfn one dir
    match 'up to date' 'true true'
    # Wait until the driver has taken its watch snapshot, then replace a
    # parent link atomically. Both targets have the same size and mtime.
    node --input-type=module - "${driver[@]}" <<'JS'
import { spawn } from "node:child_process";
import { renameSync, symlinkSync } from "node:fs";
import { createInterface } from "node:readline";
import { once } from "node:events";
import { strictEqual } from "node:assert";
const [bin, ...args] = process.argv.slice(2);
const p = spawn(bin, [...args, "run", "--watch", "identity.cts"]);
const closed = once(p, "close");
const timeout = setTimeout(() => p.kill(), 60000);
let output = "", finished = 0;
p.stdout.on("data", chunk => output += chunk);
try {
  for await (const line of createInterface({ input: p.stderr })) {
    if (!line.includes("exited with code 0; waiting for changes")) continue;
    if (++finished === 2) break;
    symlinkSync("two", "next");
    renameSync("next", "dir");
  }
} finally {
  p.kill();
  await closed;
  clearTimeout(timeout);
}
strictEqual(finished, 2);
strictEqual(output, "true true\ntrue false\n");
console.log("WATCH_IDENTITY_OK");
JS
    ln -sfn one dir
    # Missing literal. LOAD_AS_FILE follows a suffixed symlink to JSON.
    rm alias.json
    for alias in alias.json.js alias.json.node; do
        export TSN_CACHE_DIR=$tmp/cache-$mode-$alias
        ln -sfn one/data.json "$alias"
        match compiling 'true true'
        match 'up to date' 'true true'
        ln -sfn two/data.json "$alias"
        match compiling 'false true'
        match 'up to date' 'false true'
        rm "$alias"
    done
done
echo CTS_IDENTITY_OK
