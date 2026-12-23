#!/usr/bin/env bash
# CLI regressions for tsn check. Run with an installation that bundles @types/node.
set -euo pipefail
tsn=$(realpath "$(command -v "${1:-tsn}")")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export TSN_NO_TELEMETRY=1 TSN_CACHE_DIR="$work/cache"
cd "$work"
printf '%s\n' '{"type":"module"}' > package.json

cat > workers.ts <<'TS'
import { Worker } from "node:worker_threads";
import { Worker as Thread } from "worker_threads";
import * as threads from "node:worker_threads";
import defaultThreads from "node:worker_threads";

/* direct */ new Worker("./worker.js");
new Thread("./worker.js");
new threads.Worker("./worker.js");
new (threads["Worker"])("./worker.js");
new defaultThreads.Worker("./worker.js");

{
  class Thread {}
  const threads = { Worker: Thread };
  new Thread();
  new threads.Worker();
}
TS

cat > decorators.ts <<'TS'
function decorate(...args: unknown[]): void {}
@decorate
class Service {
  @decorate
  value = 42;
  @decorate
  method() {}
}
TS

mkdir legacy
cat > legacy/tsconfig.json <<'JSON'
{
  "compilerOptions": { "experimentalDecorators": true, "target": "esnext" },
  "files": ["parameter.ts"]
}
JSON
cat > legacy/parameter.ts <<'TS'
function inject(...args: unknown[]): void {}
class Service {
  constructor(@inject value: number) {}
}
TS

cat > local.ts <<'TS'
export class Worker { value = 42; }
TS
cat > controls.ts <<'TS'
import { Worker } from "./local.ts";
import { Worker as NodeWorker, isMainThread } from "node:worker_threads";
import * as threads from "node:worker_threads";
import type { Worker as WorkerType } from "node:worker_threads";
import { type WorkerOptions } from "worker_threads";
type Ref = typeof NodeWorker;
const port: WorkerType | null = null;
const options: WorkerOptions = {};
// @decorate and new Worker() may also occur in comments or strings.
console.log(new Worker().value, typeof NodeWorker, isMainThread, threads.threadId, port, options);
TS

reject() {
    local target=$1 format=$2 log=$3 status=0
    "$tsn" check --color never --format "$format" "$target" > "$log" 2> "$log.err" || status=$?
    if [[ $status != 1 || -s "$log.err" ]]; then
        cat "$log" "$log.err" >&2
        echo "Expected tsn check to report errors on stdout and exit 1 for $target ($format), got $status" >&2
        exit 1
    fi
}

for format in human json; do
    reject workers.ts "$format" "workers.$format"
    "$tsn" check --color never --format "$format" legacy/tsconfig.json > "parameter.$format"
done
for target in controls.ts local.ts decorators.ts; do
    for format in human json; do
        log="${target%.ts}.$format"
        if ! "$tsn" check --color never --format "$format" "$target" > "$log"; then
            cat "$log" >&2
            exit 1
        fi
    done
done

python3 - <<'PY'
import json
from pathlib import Path

cases = [
    ("workers", "workers.ts", "TSN2042", "Constructing a Worker from node:worker_threads",
     [(6, 14), (7, 1), (8, 1), (9, 1), (10, 1)], ";"),
]
for name, path, code, message, positions, delimiter in cases:
    human = Path(f"{name}.human").read_text()
    report = json.loads(Path(f"{name}.json").read_text())
    source = Path(path).read_text().splitlines()
    diagnostics = report["diagnostics"]
    assert report["version"] == 1 and report["errors"] == len(positions), report
    assert report["warnings"] == report["omitted"] == 0, report
    assert len(diagnostics) == len(positions), report
    assert human.count(f"error[{code}]: {message}") == len(positions), human
    assert f"tsn check: {len(positions)} error" in human, human
    for diagnostic, (line, col) in zip(diagnostics, positions):
        assert diagnostic["code"] == code and diagnostic["severity"] == "error", diagnostic
        assert diagnostic["file"] == path and (diagnostic["line"], diagnostic["col"]) == (line, col), diagnostic
        assert diagnostic["message"].startswith(message), diagnostic
        assert diagnostic["docs"] == f"docs/unsupported.md#{code.lower()}" and diagnostic["help"], diagnostic
        remaining = source[line - 1][col - 1:]
        span = remaining if delimiter is None else remaining.split(delimiter, 1)[0]
        assert diagnostic["end"] == {"line": line, "col": col + len(span)}, diagnostic
        assert f"{path}:{line}:{col}" in human, human
    print(f"PASS {path}: {len(positions)} {code} diagnostics in human and JSON")

for name in ("controls", "local", "parameter", "decorators"):
    human = Path(f"{name}.human").read_text()
    report = json.loads(Path(f"{name}.json").read_text())
    assert not human, human
    assert report == {"version": 1, "diagnostics": [], "errors": 0, "warnings": 0, "omitted": 0}, report
    print(f"PASS {name}.ts: clean check in human and JSON")
PY
