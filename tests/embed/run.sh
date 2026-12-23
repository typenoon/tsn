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
for name in edge queue init; do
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
echo 'export function bad(x: string): void {}' >"$tmp/bad.ts"
reject "unsupported type"
echo 'await Promise.resolve(0); export function ok(): void {}' >"$tmp/bad.ts"
reject "top-level await"
echo 'export function ok(): void {}' >"$tmp/bad.ts"
echo '/* handwritten */' >"$tmp/libinit.h"
cp "$tmp/libinit.h" "$tmp/before.h"
reject "refuses to overwrite"
echo "embedding tests passed"
