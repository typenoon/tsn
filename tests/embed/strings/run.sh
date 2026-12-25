#!/usr/bin/env bash
# Run independently or as part of tests/embed/run.sh.
set -euo pipefail
src=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/tsn-strings.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
libs=(-lm)
if [[ $(uname -s) = Darwin ]]; then
    native=$(bash "$src/../../../tools/v2-libs.sh" /dev/null)
    for arg in $native; do
        if [[ $arg == -Wl,* ]]; then libs+=("$arg"); fi
    done
else
    libs+=(-ldl -pthread)
fi
"${TSN:-tsn}" build --staticlib "$src/strings.ts" -o "$tmp/libstrings.a" "$@"
"${CC:-cc}" -std=c11 -O2 -ffp-contract=off -Wall -Werror -I"$tmp" "$src/host.c" \
    "$tmp/libstrings.a" "${libs[@]}" -o "$tmp/host"
for stress in 0 1; do TSN2_GC_STRESS=$stress "$tmp/host"; done

# Only mixedLength must still check the receiver dynamically.
"${TSN:-tsn}" audit --staticlib --all --format json "$src/strings.ts" > "$tmp/audit.json"
python3 - "$tmp/audit.json" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    report = json.load(f)
dynamic = {r["function"] for r in report["findings"] if "(.length)" in r["ir_op"]}
if "mixedLength" not in dynamic or "echo" in dynamic:
    raise SystemExit(f"unexpected dynamic length reads: {sorted(dynamic)}")
PY
