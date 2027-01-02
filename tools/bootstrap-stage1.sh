#!/usr/bin/env bash
# Bootstrap the TypeScript driver over the Rust compiler core and compare the results.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
python3 tools/sync-diagnostics.py --check
# --graph also bootstraps the edge checker. All drivers keep the same Rust/tsrs core.
graph_mode=0
if [[ ${1:-} == --graph ]]; then graph_mode=1; shift; fi
stage0=${1:-${STAGE0:-target/release/tsn}}
stage0=$(command -v "$stage0") || { echo "bootstrap: cannot find STAGE0" >&2; exit 2; }
stage0=$(cd "$(dirname "$stage0")" && pwd)/$(basename "$stage0")
export TSN_CORE_BIN="$stage0"
export TSN_NO_TELEMETRY=1
entry=compiler/ts/cli.ts
out=${TSN_BOOTSTRAP_DIR:-/tmp/tsn-bootstrap}
mkdir -p "$out"
out=$(cd "$out" && pwd)
mkdir -p "$out/release"
scratch=$(mktemp -d "$out/smoke.XXXXXX")
trap 'rm -rf "$scratch"' EXIT

# Keep entry configs and runtime objects shared across the stages, while
# bypassing the executable cache for every measured compilation.
export TSN_CACHE_DIR=${TSN_CACHE_DIR:-"$out/cache"}
if [[ -z "${TSN_HOME:-}" ]]; then
    install=${HOME}/.tsn
    export TSN_HOME="$scratch/home"
    mkdir -p "$TSN_HOME"
    for part in rt tools lib; do ln -s "$root/$part" "$TSN_HOME/$part"; done
    for part in types net icu forge-rt; do
        if [[ -d "$install/$part" ]]; then ln -s "$install/$part" "$TSN_HOME/$part"; fi
    done
fi

if command -v sha256sum >/dev/null; then
    sha() { sha256sum "$@"; }
else
    sha() { shasum -a 256 "$@"; }
fi

strip_copy() {
    cp "$1" "$2"
    if [[ $(uname -s) = Darwin ]]; then
        strip -x "$2"
    else
        strip "$2"
    fi
}

graph_entry=compiler/ts/graph.ts
if (( graph_mode )); then
    unset TSN_MODULE_GRAPH_CHECK TSN_MODULE_GRAPH_DIR
    python3 -B tools/fv/verify_edge_policy.py
    python3 -B tools/fv/check_emit_policy.py
    "$stage0" build --no-cache --backend forge "$graph_entry" -o "$scratch/seed"
fi

# The Rust core reports success after checking edges, ranks, orders, events, early reads and exit status.
# Reject a skipped check, an empty graph, or a fallback to a different backend.
stage_build() {
    if (( !graph_mode )); then "$@"; return; fi
    local log="$scratch/check.log" result=0
    echo "checking $backend with ${graph##*/}: ${1##*/} -> ${!#}" >&2
    TSN_MODULE_GRAPH_CHECK="$graph" "$@" 2>"$log" || result=$?
    cat "$log" >&2
    if (( result )); then return "$result"; fi
    if [[ $(grep -Ec '^tsn: module graph cross-check passed \(files=[1-9][0-9]*, edges=[1-9][0-9]*\)$' "$log") != 1 ]]; then
        echo "bootstrap: expected exactly one nonempty module graph check" >&2
        return 1
    fi
    if [[ $(grep -Ec '^tsn: verified module components \(modules=[1-9][0-9]*\)$' "$log") != 1 ]]; then
        echo "bootstrap: expected exactly one nonempty module partition" >&2
        return 1
    fi
    if [[ $(grep -Ec '^tsn: verified module evaluation order \(plans=[1-9][0-9]*\)$' "$log") != 1 ]]; then
        echo "bootstrap: expected exactly one evaluation order check" >&2
        return 1
    fi
    if [[ $(grep -Ec '^tsn: verified module evaluation events \(plans=[1-9][0-9]*\)$' "$log") != 1 ]]; then
        echo "bootstrap: expected exactly one evaluation event check" >&2
        return 1
    fi
    if [[ $(grep -Ec '^tsn: verified early module reads \(exposed=[0-9]+\)$' "$log") != 1 ]]; then
        echo "bootstrap: expected exactly one early read check" >&2
        return 1
    fi
    if [[ $3 != --emit-c ]]; then grep -Fxq "tsn: linking ($linker backend)" "$log"; fi
}

# Keep the requested helper path and the driver inputs unchanged. Reusing an
# executable after a successful check would silently accept the extra row.
check_cache() {
    local driver=$1 graph="$scratch/wrapper" log="$scratch/reject.log"
    cp "$2" "$scratch/native"
    cat > "$graph" <<'SH'
#!/bin/sh
set -e
here=${0%/*}
"$here/native" "$@"
if [ -e "$here/fault" ]; then echo extra; fi
SH
    chmod +x "$graph"
    rm -f "$scratch/fault"
    stage_build "$driver" build -v "${flags[@]}" "$entry" -o "$scratch/repeat"
    touch "$scratch/fault"
    if TSN_MODULE_GRAPH_CHECK="$graph" "$driver" build -v "${flags[@]}" "$entry" -o "$scratch/rejected" 2>"$log"; then
        echo "bootstrap: accepted a bad graph on a repeated build" >&2
        return 1
    fi
    test ! -e "$scratch/rejected"
    grep -E 'module graph cross-check: unexpected output after [1-9][0-9]* edges' "$log"
    echo "PASS $backend rejected a bad graph on a repeated build"
}

TIMEFORMAT='%3R'
printf 'backend\tstage\tseconds\tbytes\tstripped_bytes\n' > "$out/timings.tsv"
build_stage() {
    local backend=$1 stage=$2 compiler=$3 target=$4
    shift 4
    local timer="$out/$backend-$stage.time" stripped="$target"
    { time stage_build "$compiler" build --no-cache -v "$@" "$entry" -o "$target" 2>&3; } 3>&2 2>"$timer"
    if [[ $backend == forge ]]; then
        stripped="$target.stripped"
        strip_copy "$target" "$stripped"
    fi
    printf '%s\t%s\t%s\t%s\t%s\n' "$backend" "$stage" "$(cat "$timer")" \
        "$(wc -c < "$target" | tr -d ' ')" "$(wc -c < "$stripped" | tr -d ' ')" | tee -a "$out/timings.tsv"
}

failures=0
compare() {
    local label=$1 left=$2 right=$3
    if cmp -s "$left" "$right"; then
        printf 'PASS %s\n' "$label"
    else
        printf 'FAIL %s (%s vs %s)\n' "$label" "$left" "$right" >&2
        failures=$((failures + 1))
    fi
}

for backend in forge release; do
    stages="$out"
    flags=()
    if [[ $backend == release ]]; then
        stages="$out/release"
        flags=(--release --strip)
    fi
    if (( graph_mode )); then
        graph="$scratch/seed"
        linker=C
        if [[ $backend == forge ]]; then flags=(--backend forge); linker=forge; fi
    fi
    previous="$stage0"
    for n in 1 2 3; do
        target="$stages/tsn-stage$n"
        build_stage "$backend" "$n" "$previous" "$target" "${flags[@]}"
        if (( graph_mode )); then
            stage_build "$target" build --no-cache -v "${flags[@]}" "$graph_entry" -o "$stages/graph$n"
            graph="$stages/graph$n"
        fi
        previous="$target"
    done
    for n in 2 3; do
        if (( graph_mode )); then
            graph="$stages/graph$n"
            stage_build "$stages/tsn-stage$n" build --emit-c "$graph_entry" -o "$stages/graph$n.c"
        fi
        stage_build "$stages/tsn-stage$n" build --emit-c "$entry" -o "$stages/stage$n.c"
    done
    if (( graph_mode )); then
        sha "$stages/graph2" "$stages/graph3" "$stages/graph2.c" "$stages/graph3.c"
        compare "$backend graph binary" "$stages/graph2" "$stages/graph3"
        compare "$backend graph emitted C" "$stages/graph2.c" "$stages/graph3.c"
        check_cache "$stages/tsn-stage3" "$stages/graph3"
    fi
    sha "$stages/tsn-stage2" "$stages/tsn-stage3" "$stages/stage2.c" "$stages/stage3.c"
    compare "$backend native binary" "$stages/tsn-stage2" "$stages/tsn-stage3"
    compare "$backend emitted C" "$stages/stage2.c" "$stages/stage3.c"
    if [[ $backend == forge ]]; then
        sha "$stages/tsn-stage2.stripped" "$stages/tsn-stage3.stripped"
        compare "forge stripped binary" "$stages/tsn-stage2.stripped" "$stages/tsn-stage3.stripped"
    fi
done

cat > "$scratch/hello.ts" <<'TS'
import process from "node:process";
console.log("hello, " + process.argv.slice(2).join(" "));
TS
cat > "$scratch/bad.ts" <<'TS'
const value: number = "wrong";
console.log(value);
TS

parity() {
    local expected=$1 label=$2
    shift 2
    local original=0 native=0 release=0
    "$stage0" "$@" > "$scratch/original.out" 2> "$scratch/original.err" || original=$?
    "$out/tsn-stage2" "$@" > "$scratch/native.out" 2> "$scratch/native.err" || native=$?
    "$out/release/tsn-stage2" "$@" > "$scratch/release.out" 2> "$scratch/release.err" || release=$?
    local before=$failures
    for result in original native release; do
        if [[ $expected != "${!result}" ]]; then
            printf 'FAIL %s %s exit status (expected %s, got %s)\n' "$label" "$result" "$expected" "${!result}" >&2
            failures=$((failures + 1))
        fi
        if [[ $result == original ]]; then continue; fi
        for stream in out err; do
            if ! cmp -s "$scratch/original.$stream" "$scratch/$result.$stream"; then
                printf 'FAIL %s %s %s\n' "$label" "$result" "$stream" >&2
                diff -u "$scratch/original.$stream" "$scratch/$result.$stream" || true
                failures=$((failures + 1))
            fi
        done
    done
    if [[ $before == "$failures" ]]; then printf 'PASS %s (exit %s)\n' "$label" "$original"; fi
}

parity 0 version --version
parity 0 help --help
parity 0 run-help run --help
parity 0 archive-help build --help --staticlib
parity 2 bindings-without-archive build --rust-bindings "$scratch/hello.ts" -o "$scratch/wrong.a"
cat > "$scratch/host.ts" <<'TS'
export function length(text: string): number { return text.length; }
TS
for stage in original native release; do
    case "$stage" in
        original) compiler="$stage0";;
        native) compiler="$out/tsn-stage2";;
        release) compiler="$out/release/tsn-stage2";;
    esac
    mkdir "$scratch/abi-$stage"
    "$compiler" build --staticlib --rust-bindings --cc-flag -O0 --cc-flag -ffp-contract=off \
        "$scratch/host.ts" -o "$scratch/abi-$stage/libhost.a"
    for suffix in a h rs; do test -s "$scratch/abi-$stage/libhost.$suffix"; done
    if [[ $stage != original ]]; then
        for suffix in h rs; do
            compare "$stage embedding $suffix" "$scratch/abi-original/libhost.$suffix" "$scratch/abi-$stage/libhost.$suffix"
        done
    fi
done
# Compare full entries as well as titles, including performance diagnostics.
"$stage0" explain --list > "$scratch/codes"
test -s "$scratch/codes"
while read -r code _; do
    [[ $code =~ ^TSNP?[0-9]+$ ]] || exit 1
    parity 0 "explain $code" explain "$code" </dev/null
done < "$scratch/codes"
parity 0 "explain --list" explain --list
parity 2 "explain without code" explain
parity 0 "report dry run" report --dry-run --title test --category bug
parity 0 "check (clean)" check "$scratch/hello.ts"
parity 1 "check (diagnostic)" check --format json "$scratch/bad.ts"
parity 0 "audit JSON" audit --format json "$scratch/hello.ts"
parity 0 "run zero-config ESM with arguments" run "$scratch/hello.ts" -- bootstrap check
parity 0 "build release and strip" build --release --strip "$scratch/hello.ts" -o "$scratch/hello"

printf 'hello, bootstrap check\n' > "$scratch/expected.out"
for compiler in "$stage0" "$out/tsn-stage2" "$out/release/tsn-stage2"; do
    "$compiler" build --release --strip "$scratch/hello.ts" -o "$scratch/hello"
    "$scratch/hello" bootstrap check > "$scratch/program.out"
    compare "linked executable output from $compiler" "$scratch/expected.out" "$scratch/program.out"
done
for test in tests/v2/v2_0{1_basic,2_loops,3_objects,4_closures,5_arrays}.ts; do
    parity 0 "$test" run "$test"
done

node_bin=${NODE:-node}
[[ $("$node_bin" --version) == v24.* ]] || { echo "bootstrap: Node 24 required for parity checks" >&2; exit 2; }
for command in --help TSN1010; do
    args=("$command")
    if [[ $command == TSN1010 ]]; then args=(explain "$command"); fi
    "$stage0" "${args[@]}" > "$scratch/original.out"
    "$node_bin" "$entry" "${args[@]}" > "$scratch/node.out"
    compare "Node 24 $command" "$scratch/original.out" "$scratch/node.out"
done

printf 'Bootstrap results: %s (%s mismatches)\n' "$out" "$failures"
(( failures == 0 ))
