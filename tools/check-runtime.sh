#!/usr/bin/env bash
# Linux x86_64, Node 24.22.2 and a package built from this checkout.
# Keep the package separate so the test cannot use an unshipped runtime file.
set -euo pipefail
cd "$(dirname "$0")/.."
compiler=$(realpath "${1:?usage: tools/check-runtime.sh /absolute/path/to/package/bin/tsn}")
export TSN_HOME=$(dirname "$(dirname "$compiler")")
test -x "$compiler" && test -f "$TSN_HOME/rt/tsn2.h" || { echo "expected an installed tsn" >&2; exit 1; }
export TSN_LIB="$TSN_HOME/lib" TSN_NO_TELEMETRY=1
unset TSN_NO_TYPECHECK TSN_OUT TSN_BACKEND TSN_CORE_BIN TSN_TYPES_NODE TSN_TYPE_ROOTS TSN_DEPFILE NODE_OPTIONS
[[ $(node -v) == v24.22.2 ]] || { echo "expected Node v24.22.2" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export TSN_CACHE_DIR="$work/cache" TSN_EXE_CACHE="$work/exe" TSN_FORGE_RTCACHE="$work/forge"
bash tools/test-check-diagnostics.sh "$compiler"
for backend in forge c; do
  python3 tools/fv/check_builtin_api.py "$compiler" --backend "$backend"
done
python3 tools/fv/check_iterator_close.py "$compiler" --seed 41 --cases 48
python3 tools/fv/check_fs_progress.py "$compiler"
python3 tools/fv/check_resolution_cache.py "$compiler"
python3 tools/fv/check_resolution_cache.py "$compiler" --ts-driver

# Presence and the generated examples alone do not prove behavior. Recheck
# the minimized examples, including exact exceptions and observable effects.
for name in syn_iterclose syn_iterclose_suspend regexp_escape node_fs_whole_async; do
  cp "tests/v2/v2_$name.ts" "$work/main.ts"
  (
    cd "$work"
    timeout 30 node main.ts > reference
    test -s reference
    for backend in forge c; do
      timeout 300 "$compiler" build -v --no-cache --backend "$backend" --cc-flag -ffp-contract=off main.ts -o program
      for stress in 0 1; do
        TSN2_GC_STRESS=$stress timeout 30 ./program > actual
        diff -u reference actual
        echo "PASS $name $backend stress=$stress"
      done
    done
  )
done
