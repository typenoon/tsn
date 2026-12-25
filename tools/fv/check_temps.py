#!/usr/bin/env python3
"""Exercise the actual post-inline checker and its source locations without a linker."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

SOURCE = """let saved: Float32Array;
export function leak(x: number): number {
    const a = new Float32Array(2);
    a[0] = x;
    saved = a;
    return a[0];
}
export function keep(): number { return saved[0]; }

function make(x: number) {
    const a = new Float32Array(2);
    a[0] = x;
    return a;
}
function advance(a: Float32Array) { a[0] += 1; return a; }
function read(a: Float32Array) { return a[0] + a[1]; }
export function query(x: number): number { return read(advance(make(x))); }

export function dynamic(x: number): number {
    const a = new Float64Array(2);
    a[0] = 9;
    return a[x];
}
export function large(x: number): number {
    const a = new Float32Array(9);
    a[0] = x;
    return a[0];
}
export function loop(x: number): number {
    let n = 0;
    for (let i=0; i<x; i++) {
        const a = new Float64Array(1);
        a[0] = i;
        n += a[0];
    }
    return n;
}
export function guarded(n: number): number {
    const row = n ? { name: "ok", id: n } : null;
    if (!row) return -1;
    return row.name.length + row.id;
}
export function dense(n: number): number {
    const a = [n, n + 4];
    return a.length + a["1"];
}
export function iterate(n: number): number {
    let v = 0;
    for (let i=0; i<n; i++) {
        for (const x of [i, n]) v += x;
    }
    return v;
}
"""


def run(root, *opts, disabled=False):
    env = dict(os.environ, TSN_NO_TELEMETRY="1", TSN_V2_NO_TEMP=str(int(disabled)),
               TSN_CACHE_DIR=str(root / "cache"))
    cmd = [binary, "audit", "--staticlib", "--all", "--format", "json", *opts, "entry.ts"]
    res = subprocess.run(cmd, check=True, cwd=root, env=env, stdout=subprocess.PIPE)
    return [f for f in json.loads(res.stdout)["findings"] if f["code"] == "TSNP005"]


def verify(root):
    (root / "entry.ts").write_text(SOURCE)
    opts = dict(strict=True, target="ESNext", module="ESNext", moduleResolution="bundler", types=[])
    (root / "tsconfig.json").write_text(json.dumps(dict(compilerOptions=opts, files=["entry.ts"])))
    if run(root) or run(root, "--temps", disabled=True):
        raise ValueError("unexpected temporary decisions when disabled")
    findings = run(root, "--temps")
    observed = {(f["function"], f["category"], f["line"], f["in_loop"]) for f in findings}
    expected = {("leak", "temp-retained", 5, False), ("dynamic", "temp-retained", 22, False),
                ("query", "temp-elided", 11, False), ("loop", "temp-elided", 32, True),
                ("guarded", "temp-elided", 39, False), ("dense", "temp-elided", 44, False),
                ("iterate", "temp-elided", 50, True)}
    if observed != expected or len(findings) != len(expected):
        raise ValueError(findings)
    kinds = {f["function"]: f["ir_op"] for f in findings}
    if (kinds["guarded"], kinds["dense"], kinds["iterate"]) != ("OptionalRecord", "Array", "IterArray"):
        raise ValueError(kinds)
    for f in findings:
        if f["function"] == "leak" and ("entry.ts:3:" not in f["message"] or "module variable" not in f["why"]):
            raise ValueError(f)
    print("temporary diagnostics and off switch OK")


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else "tsn"
    with tempfile.TemporaryDirectory() as d:
        verify(Path(d))
