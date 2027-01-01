#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export TSN_NO_TELEMETRY=1 TSN_LIB="${TSN_LIB:-$PWD/lib}"
stage0=${STAGE0:-target/release/tsn}
node=${NODE:-node}
[[ $("$node" -v) == v24.* ]] || { echo "Node 24 required" >&2; exit 2; }

mkdir -p target
work=$(mktemp -d "$PWD/target/module-graph.XXXXXX")
trap 'rm -rf "$work"' EXIT
export TSN_CACHE_DIR=${TSN_CACHE_DIR:-$work/cache}
unset TSN_MODULE_GRAPH_DIR TSN_MODULE_GRAPH_CHECK
types=${TSN_TYPE_ROOTS:-${TSN_HOME:-$HOME/.tsn}/types/node_modules/@types}
cli=compiler/ts/graph.ts
"${TSC:-tsc}" -p compiler/ts --typeRoots "$types"
"$stage0" build --no-cache "$cli" -o "$work/graph"

# Compare the live frontend's requests with an independent parse of the
# same files. Keep each request private and pass it to the real checker.
cat > "$work/record" <<'SH'
#!/bin/bash
set -euo pipefail
umask 077
dir=${0%/*}
test ! -e "$dir/request.json"
tee "$dir/request.json" | "$dir/graph" "$@"
SH
chmod +x "$work/record"

compare_graph() {
    local target=$1 dir count
    dir=$(mktemp -d "$work/project.XXXXXX")
    TSN_MODULE_GRAPH_DIR="$dir" "$stage0" check "$target"
    "$node" "$cli" "$dir/snapshot.bin" "$TSN_LIB/node" > "$dir/node.ndjson"
    env PATH= "$work/graph" "$dir/snapshot.bin" "$TSN_LIB/node" > "$dir/native.ndjson"
    diff -u "$dir/node.ndjson" "$dir/native.ndjson"
    # Exercise the actual pre-lowering gate, independently of the snapshot export.
    TSN_MODULE_GRAPH_CHECK="$work/record" TSN_OUT="$dir/out.c" "$stage0" build "$target" 2>"$dir/build.log" || {
        cat "$dir/build.log" >&2
        return 1
    }
    test -s "$dir/out.c"
    mv "$work/request.json" "$dir/"
    grep -E '^tsn: verified module components \(modules=[1-9][0-9]*\)$' "$dir/build.log"
    grep -E '^tsn: verified module evaluation order \(plans=[1-9][0-9]*\)$' "$dir/build.log"
    grep -E '^tsn: verified module evaluation events \(plans=[1-9][0-9]*\)$' "$dir/build.log"
    grep -E '^tsn: verified early module reads \(exposed=[0-9]+\)$' "$dir/build.log"
    count=$(wc -l < "$dir/rust.ndjson")
    grep -F ", edges=$((count)))" "$dir/build.log"
    python3 - "$dir" "$target" <<'PY'
import difflib
import json
from pathlib import Path
import sys

directory, target = map(Path, sys.argv[1:])
def load(name):
    return [json.loads(line) for line in (directory / name).read_text().split("\n") if line]

rust, node = load("rust.ndjson"), load("node.ndjson")
if rust != node:
    print("".join(difflib.unified_diff(
        [json.dumps(edge) + "\n" for edge in rust],
        [json.dumps(edge) + "\n" for edge in node],
        fromfile="Rust", tofile="TypeScript",
    )), file=sys.stderr)
    sys.exit(1)

root = target.resolve().parent
project = [
    (str(Path(source).relative_to(root)), kind, spec, how, dest)
    for source, _, _, kind, spec, how, dest in node
    if Path(source).is_relative_to(root)
]

def has(source, kind, spec, how, dest):
    candidates = [(h, d) for f, k, s, h, d in project if (f, k, s) == (source, kind, spec)]
    assert any(
        h == how and (d == dest if dest is None else d is not None and d.endswith("/" + dest))
        for h, d in candidates
    ), (source, kind, spec, how, dest, candidates)

case = root.name
if case == "mod_06_reexport_barrel":
    # The fixture has type-only declarations using the same specifiers as value declarations.
    assert [(f, k, s, h) for f, k, s, h, _ in project] == [
        ("barrel.ts", "import", "./weight.ts", "checker"),
        ("barrel.ts", "import", "./zone.ts", "checker"),
        ("barrel.ts", "export", "./weight.ts", "checker"),
        ("barrel.ts", "export", "./zone.ts", "checker"),
        ("main.ts", "import", "./barrel.ts", "checker"),
    ]
elif case == "v2_npm_25_node_meta_main":
    has("main.ts", "import", "./probe.js", "esm", "probe.js")
    has("main.ts", "import", "./plain.js", "cjs", "plain.js")
elif case == "v2_npm_14_ts_reexport_pkg":
    has("main.ts", "dynamic", "./lazy.ts", "checker", "lazy.ts")
    has("lib.ts", "export", "pk", "esm", "node_modules/pk/index.js")
    has("lazy.ts", "export", "./lib.ts", "checker", "lib.ts")
elif case == "cjs_m01_nested_dep":
    has("main.ts", "import", "./pkg/index.js", "esm", "pkg/index.js")
    has("pkg/index.js", "import", "condpkg", "esm", "node_modules/condpkg/esm.js")
    has("pkg/index.js", "import", "dep", "esm", "pkg/node_modules/dep/index.js")
elif case == "v2_npm_03_node_require":
    has("main.ts", "import", "cjs-c", "cjs", "node_modules/cjs-c/lib/main.js")
    has("node_modules/cjs-c/lib/main.js", "require", "node:process", "builtin", "node/process.ts")
elif case == "v2_npm_07_node_dynimport":
    has("main.ts", "dynamic", "dynpkg", "esm", "node_modules/dynpkg/index.js")
    has("main.ts", "dynamic", "dyncjs", "cjs", "node_modules/dyncjs/index.js")
    has("main.ts", "dynamic", "node:does-not-exist", "unknown-builtin", None)
elif case == "v2_npm_15_require_esm":
    requests = [edge for edge in node if edge[0].endswith("/cj/index.js") and edge[3:6] == ["require", "es", "esm"]]
    assert len(requests) == 2 and requests[0][1] != requests[1][1]
elif case == "v2_npm_hash_and_node_addon":
    has("main.ts", "import", "#migration", "esm", "migration.noop.ts")
    has("main.ts", "import", "#finder", "esm", "finder.node.ts")
    has("node_modules/native-wrapper/index.js", "require", "./stub.node", "native-addon", "native-wrapper/stub.node")
elif case == "v2_npm_05_json":
    has("main.ts", "import", "./data/models.json", "json", "data/models.json")
elif case == "v2_npm_text_assets":
    has("main.ts", "import", "./custom.tpl", "text", "custom.tpl")
    has("reexport.ts", "export", "./prompt.txt", "text", "prompt.txt")
elif case == "v2_npm_mixed_attributes":
    assert [(f, k, h) for f, k, s, h, _ in project if s == "./data.json"] == [
        ("main.ts", "import", "json"),
        ("main.ts", "import", "text"),
        ("main.ts", "import", "json"),
        ("reverse.ts", "export", "text"),
        ("reverse.ts", "export", "json"),
    ], project
    has("main.ts", "import", "./note.txt", "text", "note.txt")
elif case == "cts-service":
    assert len(project) == 3, project
    has("main.cts", "require", "node:http", "builtin", "node/http.ts")
    has("main.cts", "require", "node:util", "builtin", "node/util.ts")
    has("main.cts", "require", "./config.json", "json", "config.json")
elif case == "cts-shadow":
    assert len(project) == 2, project
    has("main.cts", "require", "node:util", "builtin", "node/util.ts")
    has("main.cts", "require", "./data.json", "json", "data.json")
elif case == "v2_npm_11_dynimport_missing":
    has("main.ts", "dynamic", "./missing.js", "unresolved", None)
print(f"PASS {target} ({len(project)} project edges, {len(node)} total, Rust = Node = native)")
PY
}

for project in tests/cases-multi/{mod_06_reexport_barrel,cjs_m01_nested_dep} \
    tests/v2/{v2_npm_14_ts_reexport_pkg,v2_npm_03_node_require,v2_npm_07_node_dynimport,v2_npm_15_require_esm,v2_npm_hash_and_node_addon,v2_npm_05_json,v2_npm_11_dynimport_missing,v2_npm_20_import_aliases,v2_npm_25_node_meta_main}; do
    compare_graph "$project/main.ts"
done
compare_graph tests/v2/v2_npm_text_assets/tsconfig.json
compare_graph tests/v2/v2_npm_mixed_attributes/tsconfig.v2.json
# With checking disabled, parser recovery can leave a non-string value in an
# attribute. Both graph consumers must reject the request without an ICE.
bad="$work/bad-attribute"
mkdir "$bad"
echo '{}' >"$bad/data.json"
echo 'import data from "./data.json" with { type: true }; console.log(data);' >"$bad/main.ts"
rc=0
TSN_NO_TYPECHECK=1 TSN_MODULE_GRAPH_DIR="$bad" "$stage0" check --format json "$bad/main.ts" >"$bad/report.json" || rc=$?
test "$rc" = 1
grep -q 'ERR_IMPORT_ATTRIBUTE_MISSING' "$bad/report.json"
grep -q '"./data.json","unresolved",null' "$bad/rust.ndjson"
"$node" "$cli" "$bad/snapshot.bin" "$TSN_LIB/node" >"$bad/node.ndjson"
cmp "$bad/rust.ndjson" "$bad/node.ndjson"
echo 'PASS invalid import attribute without type checking'
for api in sys reporters inspector_promises trace_events; do
    compare_graph "tests/v2/v2_node_$api.ts"
done
compare_graph tools/node-compat/cts-service/main.cts
mkdir "$work/cts-shadow"
echo '{"ok":true}' > "$work/cts-shadow/data.json"
cat > "$work/cts-shadow/main.cts" <<'TS'
function local(require: (s: string) => string) {
  return require("node:fs") + require("./shadow.json");
}
const util = require("node:util");
const data = require("./data.json");
console.log(util.format("%s", data.ok), local(s => s));
TS
compare_graph "$work/cts-shadow/main.cts"
for target in "$@"; do compare_graph "$target"; done

# Identical requests are distinct sites. Check UTF-8 offsets after a BOM,
# CRLF and an astral character, including trivia before a string literal.
mkdir "$work/sites"
echo 'export type T = number; export const x = 1;' > "$work/sites/dep.mts"
printf '\357\273\277// 🌍\r\n' > "$work/sites/main.mts"
cat >> "$work/sites/main.mts" <<'TS'
import type { T } from "./dep.mts";
export type { T } from "./dep.mts";
import /* comment */ "./dep.mts";
type Dep = typeof import("./dep.mts");
async function load(path: string) {
    await import(/* 🐚 */ "./dep.mts");
    await import(((`./dep.mts` as const) satisfies string)!);
    await import(path);
    return import("./\u0064ep.mts");
}
import "./dep.mts";
export { x } from "./\u0064ep.mts";
import { type T as Local, x } from "./dep.mts";
export { type T as Other } from "./dep.mts";
const value: Local = x;
export { value };
TS
TSN_MODULE_GRAPH_CHECK="$work/record" TSN_OUT="$work/sites/out.c" "$stage0" build "$work/sites/main.mts"
mv "$work/request.json" "$work/sites/"
oracle=tools/fv/check_module_sites.mjs
"$node" "$oracle" "$work"/project.*/request.json "$work/sites/request.json"
python3 - "$work/sites" <<'PY'
import json, sys
from pathlib import Path

root = Path(sys.argv[1])
request = json.loads((root / "request.json").read_bytes())
[main] = [f for f in request["files"] if Path(f["path"]).resolve() == (root / "main.mts").resolve()]
calls = [s for s in main["sites"] if s["kind"] == "dynamic"]
x, y, z = calls
declarations = [s for s in main["sites"] if s["kind"] != "dynamic"]
a, b, c, d, e = declarations
assert all(s["text"] == "./dep.mts" for s in main["sites"])
assert [s["kind"] for s in declarations] == ["import", "import", "export", "import", "export"]
for name, sites in [
    ("omit", [a, c, d, e]), ("swap", [b, a, c, d, e]), ("extra", [a, b, c, d, e, e]),
    ("offset", [a, b, dict(c, start=c["start"] + 1), d, e]),
    ("kind", [a, b, dict(c, kind="import"), d, e]),
    ("text", [a, b, c, dict(d, text="./bad.mts"), e]),
    ("loader", [a, b, c, d, dict(e, loader="require")]),
]:
    main["sites"] = calls + sites
    (root / f"{name}.json").write_text(json.dumps(request))
for name, sites in [
    ("missing-call", [x, z]), ("swap-calls", [y, x, z]),
    ("extra-call", [x, y, z, z]), ("wrong-span", [x, dict(y, end=y["end"] + 1), z]),
]:
    main["sites"] = sites + declarations
    (root / f"{name}.json").write_text(json.dumps(request))
PY
for fault in omit swap extra offset kind text loader missing-call swap-calls extra-call wrong-span; do
    case "$fault" in
        *call*|wrong-span) group=dynamic ;;
        *) group=static ;;
    esac
    if "$node" "$oracle" "$work/sites/$fault.json" >"$work/log" 2>&1; then
        echo "accepted corrupt $group sites ($fault)" >&2
        exit 1
    fi
    grep -Eq "^Error: $group sites: file [0-9]+, (unexpected )?request [0-9]+" "$work/log"
done
echo "PASS static and dynamic requests match TypeScript and reject eleven corruptions"

# Warm the executable cache without the gate. A requested check must still run.
entry=$work/main.ts
echo 'export const value = "source-only-canary";' > "$work/dep.ts"
echo 'import { value } from "./dep.ts"; console.log(value.length);' > "$entry"
"$stage0" build "$entry" -o "$work/plain"
"$stage0" build -v "$entry" -o "$work/warm" 2>"$work/cache.log"
grep 'up to date' "$work/cache.log"
TSN_MODULE_GRAPH_CHECK="$work/graph" "$stage0" build "$entry" -o "$work/checked"
"$work/plain" > "$work/plain.out"
"$work/checked" > "$work/checked.out"
diff -u "$work/plain.out" "$work/checked.out"
test "$(cat "$work/checked.out")" = 18

# A trusted wrapper can observe the protocol and inject faults into real native
# answers without introducing any test-only paths in the compiler.
cat > "$work/fault" <<'PY'
#!/usr/bin/env python3
import json, os, subprocess, sys
from pathlib import Path

root = Path(__file__).parent
request = sys.stdin.buffer.read()
assert b"source-only-canary" not in request
assert "TSN_MODULE_GRAPH_CHECK" not in os.environ
assert "TSN_OUT" not in os.environ
result = subprocess.check_output([root / "graph", *sys.argv[1:]], input=request)
rows = result.split(b"\n")
assert rows.pop() == b""
mode = (root / "mode").read_text().strip()
data = json.loads(request)
plans = data["plans"]
assert plans and not plans[0]["skipStartup"]
assert all(set(p) == {"roots", "skipStartup"} for p in plans)
rank = next(i for i, row in enumerate(rows) if row.startswith(b"TSN-SCC/1"))
answers = rows[rank + 1:-1:2]
events = rows[rank + 2:-1:2]
assert len(answers) == len(events) == len(plans)
assert all(row.split()[0] == b"TSN-ORDER/1" for row in answers)
orders = [list(map(int, row.split()[1:])) for row in answers]
for order, row in zip(orders, events):
    head, *tokens = row.split(b" ")
    assert head == b"TSN-EVENTS/1" and len(tokens) == 2 * len(order)
prefix = b"TSN-EXPOSED/1 "
assert rows[-1].startswith(prefix)
bits = rows[-1][len(prefix):]
assert len(bits) == len(data["deps"]) and not set(bits) - set(b"01")
if mode == "destination":
    for i, row in enumerate(rows[:rank - 1]):
        edge = json.loads(row)
        if edge[4] == "./dep.ts":
            edge[6] = "helper-output-canary"
            rows[i] = json.dumps(edge, separators=(",", ":"), ensure_ascii=False).encode()
            break
    else:
        raise AssertionError("missing test edge")
elif mode == "truncated":
    del rows[rank - 1:]
elif mode == "missing-ranks":
    del rows[rank:]
elif mode in ("merge", "reverse"):
    deps = data["deps"]
    assert any(deps)
    ranks = list(map(int, rows[rank].split()[1:]))
    assert len(set(ranks)) > 1
    bad = [0 if mode == "merge" else max(ranks) - r for r in ranks]
    rows[rank] = ("TSN-SCC/1 " + " ".join(map(str, bad))).encode()
elif mode == "missing-order":
    del rows[rank + 1:]
elif mode == "missing-events":
    del rows[rank + 2]
elif mode in ("swap-enters", "early-commit", "swap-commits"):
    # early/lazy.ts with the leaf variant. Postorder is b,c,a. The cycle
    # b <-> a stays pending across c even though b's own body has returned.
    assert len(plans) == 2 and plans[1]["skipStartup"]
    b, c, a = orders[1]
    assert plans[1]["roots"] == [a] and b in data["deps"][a] and a in data["deps"][b]
    assert events[1] == b"TSN-EVENTS/1 +0:2 +0:0 +1:1 -2:1 -3:0 -3:2"
    if mode == "swap-enters":
        bad = events[1].replace(b"+0:2 +0:0", b"+0:0 +0:2")
    elif mode == "early-commit":
        bad = b"TSN-EVENTS/1 +0:2 +0:0 -1:0 +1:1 -2:1 -3:2"
    else:
        bad = events[1].replace(b"-3:0 -3:2", b"-3:2 -3:0")
    rows[rank + 4] = bad
elif mode == "missing-exposure":
    rows.pop()
elif mode == "extra-bit":
    rows[-1] += b"0"
elif mode in ("add-bit", "clear-bit"):
    old, new = (b"0", b"1") if mode == "add-bit" else (b"1", b"0")
    assert old in bits
    rows[-1] = prefix + bits.replace(old, new, 1)
elif mode in ("startup", "lazy"):
    # Keep every edge, rank and vertex set intact. Swap just the two
    # sibling dependencies of the chosen root in the returned postorder.
    i = 0 if mode == "startup" else 1
    assert len(plans) == 2 and plans[1]["skipStartup"]
    assert not set(orders[0]).intersection(orders[1])
    left, right = data["deps"][plans[i]["roots"][-1]][-2:]
    order = orders[i]
    a, b = order.index(left), order.index(right)
    assert a < b
    order[a], order[b] = order[b], order[a]
    rows[rank + 1 + 2 * i] = ("TSN-ORDER/1 " + " ".join(map(str, order))).encode()
elif mode == "require":
    assert any(not p["skipStartup"] and p["roots"][0] in orders[0] and p["roots"][0] in order
               for p, order in zip(plans[1:], orders[1:]))
elif mode == "computed":
    lazy = [order for p, order in zip(plans[1:], orders[1:]) if p["skipStartup"]]
    assert [] in lazy and any(lazy)
    assert all(set(orders[0]).isdisjoint(order) for order in lazy)
elif mode == "extra":
    rows.append(b"helper-output-canary")
elif mode == "empty":
    rows.clear()
else:
    assert mode == "nonzero"
print("helper-stderr-canary", file=sys.stderr)
for row in rows:
    sys.stdout.buffer.write(row + b"\n")
sys.exit(9 if mode == "nonzero" else 0)
PY
chmod +x "$work/fault"
for mode in destination truncated missing-ranks missing-order missing-events missing-exposure extra-bit add-bit merge reverse extra empty nonzero missing; do
    echo "$mode" > "$work/mode"
    helper="$work/fault"
    if [[ "$mode" == missing ]]; then helper="$work/missing"; fi
    if TSN_MODULE_GRAPH_CHECK="$helper" "$stage0" build "$entry" -o "$work/rejected" >"$work/log" 2>&1; then
        echo "accepted $mode" >&2
        exit 1
    fi
    test ! -e "$work/rejected"
    grep -q 'module graph cross-check:' "$work/log"
    if grep -q 'canary' "$work/log"; then exit 1; fi
    case "$mode" in
        destination) grep -E 'edge [0-9]+ .*main.ts":[0-9]+\.\.[0-9]+ \(import, Rust checker\), field destination' "$work/log" ;;
        missing-ranks|merge|reverse) grep 'invalid module component certificate' "$work/log" ;;
        missing-order) grep 'missing evaluation plan 1' "$work/log" ;;
        missing-events) grep 'evaluation events for plan 1' "$work/log" ;;
        missing-exposure|extra-bit) grep 'invalid module exposure certificate' "$work/log" ;;
        add-bit) grep 'module exposure mismatch at vertex' "$work/log" ;;
        truncated) grep 'trailer' "$work/log" ;;
        extra) grep 'unexpected output' "$work/log" ;;
        empty) grep 'missing edge 1 ' "$work/log" ;;
        nonzero) grep 'helper failed' "$work/log" ;;
        missing) grep 'cannot locate helper' "$work/log" ;;
    esac
    echo "PASS build rejected $mode with no executable"
done

# Use side effects in reverse filename order. The lazy root shares a leaf
# with startup. It must not re-run the leaf.
for leaf in a z l r; do echo "console.log('$leaf');" > "$work/$leaf.mts"; done
echo 'import "./a.mts"; import "./r.mts"; import "./l.mts"; console.log("lazy");' > "$work/lazy.mts"
echo 'import "./z.mts"; import "./a.mts"; console.log("entry"); import("./lazy.mts");' > "$work/start.mts"
"$node" "$work/start.mts" > "$work/node.out"
printf 'z\na\nentry\nr\nl\nlazy\n' | diff -u - "$work/node.out"
TSN_MODULE_GRAPH_CHECK="$work/graph" "$stage0" build --no-cache "$work/start.mts" -o "$work/start"
"$work/start" > "$work/actual"
diff -u "$work/node.out" "$work/actual"
for mode in startup lazy; do
    echo "$mode" > "$work/mode"
    if TSN_MODULE_GRAPH_CHECK="$work/fault" TSN_OUT="$work/rejected.c" "$stage0" build "$work/start.mts" >"$work/log" 2>&1; then
        echo "accepted swapped $mode siblings" >&2
        exit 1
    fi
    test ! -e "$work/rejected.c"
    grep 'mismatch at evaluation plan' "$work/log"
    echo "PASS rejected swapped $mode siblings"
done
for mode in require computed; do
    echo "$mode" > "$work/mode"
    if [[ $mode == require ]]; then case_dir=15_require_esm; else case_dir=17_computed_import; fi
    TSN_MODULE_GRAPH_CHECK="$work/fault" TSN_OUT="$work/$mode.c" "$stage0" build "tests/v2/v2_npm_$case_dir/main.ts"
    test -s "$work/$mode.c"
    echo "PASS $mode overlap with startup"
done

# Empty stdout cannot masquerade as a valid empty graph.
echo 'console.log(42);' > "$work/zero.ts"
TSN_MODULE_GRAPH_CHECK="$work/graph" TSN_OUT="$work/zero.c" "$stage0" build "$work/zero.ts" 2>"$work/log"
grep 'edges=0)' "$work/log"
test -s "$work/zero.c"
echo empty > "$work/mode"
if TSN_MODULE_GRAPH_CHECK="$work/fault" TSN_OUT="$work/rejected.c" "$stage0" build "$work/zero.ts" >"$work/log" 2>&1; then
    echo "accepted empty output for zero edges" >&2
    exit 1
fi
test ! -e "$work/rejected.c"
grep 'missing trailer' "$work/log"
echo "PASS empty graph requires trailer before C emission"

# Compare the iterative partitioner against transitive closure, even for
# graphs which do not occur among the bootstrap modules.
ranks=compiler/ts/tests/component-ranks.ts
"$node" "$ranks" > "$work/node.out"
TSN_MODULE_GRAPH_CHECK="$work/graph" "$stage0" build --no-cache "$ranks" -o "$work/ranks"
"$work/ranks" > "$work/ranks.out"
diff -u "$work/node.out" "$work/ranks.out"
grep 'PASS component ranks 66067 graphs' "$work/ranks.out"

orders=compiler/ts/tests/evaluation-order.ts
"$node" "$orders" > "$work/node.out"
TSN_MODULE_GRAPH_CHECK="$work/graph" "$stage0" build --no-cache "$orders" -o "$work/orders"
"$work/orders" > "$work/orders.out"
diff -u "$work/node.out" "$work/orders.out"
grep 'PASS evaluation order 66067 graphs' "$work/orders.out"
grep -Fx 'PASS evaluation events 66067 graphs' "$work/orders.out"

# Compare actual side effects with both Node and a model independent of
# the compiler's root and edge selection. The repeated load runs only once.
mkdir "$work/trace"
python3 -B tools/fv/module_order_cases.py "$work/trace"
"$node" "$work/trace/main.mts" > "$work/node.out"
diff -u "$work/trace/expected" "$work/node.out"
TSN_MODULE_GRAPH_CHECK="$work/record" "$stage0" build --no-cache "$work/trace/main.mts" -o "$work/trace-app" 2>"$work/trace.log" || {
    cat "$work/trace.log" >&2
    exit 1
}
grep -Fx 'tsn: verified module evaluation order (plans=3)' "$work/trace.log"
grep -Fx 'tsn: verified module evaluation events (plans=3)' "$work/trace.log"
"$node" "$oracle" "$work/request.json"
"$work/trace-app" > "$work/actual"
diff -u "$work/trace/expected" "$work/actual"
echo "PASS side effects in 125 ordered graphs across startup and two lazy loads"

# DFS finishes b before visiting c. The hoisted read can still reach c.
# Exercise both a completed sibling edge (c -> b) and an acyclic leaf.
mkdir "$work/early"
cat > "$work/early/a.ts" <<'TS'
import "./b.ts";
import { x } from "./c.ts";
export function read() { return x; }
console.log("late", read());
TS
cat > "$work/early/b.ts" <<'TS'
import { read } from "./a.ts";
try { console.log("early", read()); }
catch (e) { console.log("error", (e as Error).name); }
TS
echo 'import("./a.ts");' > "$work/early/lazy.ts"
for kind in var effect leaf; do
    case "$kind" in
        var) echo 'import "./b.ts"; export var x = 42;' ;;
        effect) echo 'import "./b.ts"; console.log("initialize"); export const x = 42;' ;;
        leaf) echo 'export const x = 42;' ;;
    esac > "$work/early/c.ts"
    for entry in a lazy; do
        source=$work/early/$entry.ts
        "$node" "$source" > "$work/node.out"
        grep -Fxq 'late 42' "$work/node.out"
        for policy in default strict; do
            TSN_V2_MODULE_INIT=$policy TSN_MODULE_GRAPH_CHECK="$work/graph" \
                "$stage0" build --no-cache "$source" -o "$work/checked"
            "$work/checked" > "$work/actual"
            diff -u "$work/node.out" "$work/actual"
        done
        echo "PASS early read $entry $kind"
    done
done

# Preserve the ranks, postorder and exposure bits. Corrupt only the second
# plan's event sequence, keeping one entry and one commit for each member.
for mode in swap-enters early-commit swap-commits; do
    echo "$mode" > "$work/mode"
    if TSN_MODULE_GRAPH_CHECK="$work/fault" TSN_OUT="$work/rejected.c" "$stage0" build "$work/early/lazy.ts" >"$work/log" 2>&1; then
        echo "accepted $mode in the lazy cycle" >&2
        exit 1
    fi
    test ! -e "$work/rejected.c"
    grep 'evaluation events for plan 2' "$work/log"
    echo "PASS rejected $mode in the lazy cycle"
done

# A valid order and valid ranks must not excuse a missing early-read guard.
echo clear-bit > "$work/mode"
if TSN_MODULE_GRAPH_CHECK="$work/fault" TSN_OUT="$work/rejected.c" "$stage0" build "$work/early/lazy.ts" >"$work/log" 2>&1; then
    echo "accepted a removed early-read guard" >&2
    exit 1
fi
test ! -e "$work/rejected.c"
grep 'module exposure mismatch at vertex' "$work/log"
echo "PASS rejected a removed early-read guard"

# Read through a hoisted function, a default export and destructuring.
source=tests/v2/v2_mod_08_early_reads/main.ts
"$node" "$source" > "$work/node.out"
TSN_MODULE_GRAPH_CHECK="$work/graph" "$stage0" build --no-cache "$source" -o "$work/checked"
"$work/checked" > "$work/actual"
diff -u "$work/node.out" "$work/actual"
echo "PASS early reads and per-binding initialization"

# Cross the former 64-link alias limit. Falling back to the final symbol
# would skip the snapshot in r0 and make both exports read the updated x.
deep=$work/deep
mkdir "$deep"
cat > "$deep/source.mts" <<'TS'
export let x = 0;
export function change() { x = 9; }
TS
cat > "$deep/r0.mts" <<'TS'
import { x } from "./source.mts";
export default x;
export { x as live };
TS
for ((i = 1; i <= 72; i++)); do
    printf 'export { default, live } from "./r%d.mts";\n' "$((i - 1))" > "$deep/r$i.mts"
done
cat > "$deep/main.mts" <<'TS'
import { change } from "./source.mts";
import direct from "./r0.mts";
import snapshot, { live } from "./r72.mts";
change();
console.log(direct, snapshot, live);
TS
"$node" "$deep/main.mts" > "$work/node.out"
grep -Fxq '0 0 9' "$work/node.out"
TSN_MODULE_GRAPH_CHECK="$work/graph" "$stage0" build --no-cache "$deep/main.mts" -o "$work/checked"
"$work/checked" > "$work/actual"
diff -u "$work/node.out" "$work/actual"
echo "PASS default snapshot and live binding through 72 re-exports"

# A class has a value, but an explicitly type-only import of it has none.
# Node's type stripper cannot infer erasure of the identifier expression.
erased=$work/erased
mkdir "$erased"
echo 'export class Item {}' > "$erased/source.mts"
cat > "$erased/item.mts" <<'TS'
import type { Item } from "./source.mts";
export const keep = 1;
export default Item;
TS
cat > "$erased/main.mts" <<'TS'
import * as ns from "./item.mts";
console.log(ns.keep, "default" in ns);
TS
"${TSC:-tsc}" --strict --skipLibCheck --module nodenext --rewriteRelativeImportExtensions \
    --outDir "$erased/out" "$erased/main.mts"
"$node" "$erased/out/main.mjs" > "$work/node.out"
grep -Fxq '1 false' "$work/node.out"
TSN_MODULE_GRAPH_CHECK="$work/graph" "$stage0" build --no-cache "$erased/main.mts" -o "$work/erased-check"
"$work/erased-check" > "$work/actual"
diff -u "$work/node.out" "$work/actual"
echo "PASS type-only import omitted from the runtime namespace"
