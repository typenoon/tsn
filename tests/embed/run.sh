#!/usr/bin/env bash
# Run with a matching compiler and runtime. e.g. TSN=$PWD/target/release/tsn tests/embed/run.sh
set -euo pipefail
src=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/tsn-embed.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
tsn=${TSN:-tsn}
cc=${CC:-cc}
libs=(-lm)
if [[ $(uname -s) = Darwin ]]; then
    native=$(bash "$src/../../tools/v2-libs.sh" /dev/null)
    for arg in $native; do
        if [[ $arg == -Wl,* ]]; then libs+=("$arg"); fi
    done
else
    libs+=(-ldl -pthread)
fi
for name in edge queue init params; do
    "$tsn" build --staticlib "$src/$name.ts" -o "$tmp/lib$name.a" "$@"
    "$cc" -std=c11 -O2 -ffp-contract=off -Wall -Werror -I"$tmp" "$src/$name.c" "$tmp/lib$name.a" "${libs[@]}" -o "$tmp/$name"
    for stress in 0 1; do
        if [[ $name == init ]]; then
            for mode in 0 1 2 3; do
                TSN2_GC_STRESS=$stress "$tmp/init" "$mode"
            done
        else
            TSN2_GC_STRESS=$stress "$tmp/$name"
        fi
    done
done
# Only the host reaches fromScript, which also calls sum with a plain array.
"$tsn" audit --staticlib --format json "$src/params.ts" > "$tmp/audit.json"
grep -Fq '"function": "sum"' "$tmp/audit.json"
grep -Fq '"ir_op": "GetElemV"' "$tmp/audit.json"
# Inspect the budget through a test-only runtime copy. Do not expose a
# diagnostic entry point in archives linked by real hosts.
(
    unset TSN2_GC_NURSERY TSN2_GC_STRESS
    export TSN_HOME="$tmp/probe" TSN_CACHE_DIR="$tmp/cache"
    mkdir "$TSN_HOME"
    cp -R "$src/../../rt" "$TSN_HOME/"
    ln -s "$src/../../lib" "$src/../../tools" "$TSN_HOME/"
    echo 'size_t probe_budget(void) { return tsn2_gc.young_budget; }' >> "$TSN_HOME/rt/tsn2_embed_abi.h"
    "$tsn" build --staticlib "$src/budget.ts" -o "$tmp/libbudget.a" "$@"
    "$cc" -std=c11 -O2 -ffp-contract=off -Wall -Werror -I"$tmp" "$src/budget.c" "$tmp/libbudget.a" "${libs[@]}" -o "$tmp/budget"
    for polls in 0 1 8; do "$tmp/budget" "$polls" 0; done
    TSN2_GC_NURSERY=256K "$tmp/budget" 1 256
    TSN2_GC_NURSERY=4M "$tmp/budget" 1 4096
)
# Reject a bad interface without damaging either existing output.
cp "$src/tsconfig.json" "$tmp/"
cp "$tmp/libinit.a" "$tmp/before.a"
cp "$tmp/libinit.h" "$tmp/before.h"
reject() {
    if "$tsn" build --staticlib "$tmp/bad.ts" -o "$tmp/libinit.a" >"$tmp/log" 2>&1; then
        echo "accepted invalid input" >&2
        exit 1
    fi
    grep -Fq -- "$1" "$tmp/log" || { cat "$tmp/log" >&2; exit 1; }
    cmp "$tmp/before.a" "$tmp/libinit.a"
    cmp "$tmp/before.h" "$tmp/libinit.h"
}
echo 'export function bad(): string { return ""; }' >"$tmp/bad.ts"
reject "unsupported type"
echo 'await Promise.resolve(0); export function ok(): void {}' >"$tmp/bad.ts"
reject "top-level await"
echo 'export function ok(): void {}' >"$tmp/bad.ts"
echo '/* handwritten */' >"$tmp/libinit.h"
cp "$tmp/libinit.h" "$tmp/before.h"
reject "refuses to overwrite"
bash "$src/strings/run.sh" "$@"
bash "$src/rust/run.sh" "$@"
echo "embedding tests passed"
