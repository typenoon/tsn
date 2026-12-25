#!/usr/bin/env python3
"""Check actual local Set decisions, including warm cache invalidation."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

SOURCE = """export {};
let saved: Set<number> | undefined;
function test(n: number): boolean {
    if (n < 0) return test(-n);
    const s = new Set<number>();
    s.add(n);
    return s.has(5);
}
for (let i = 0; i < 10; i++) console.log(test(-i), saved);
"""


def check(root, binary):
    options = dict(strict=True, target="ESNext", module="ESNext", moduleResolution="bundler", types=[])
    (root / "tsconfig.json").write_text(json.dumps(dict(compilerOptions=options, files=["entry.ts"])))
    env = dict(os.environ, TSN_NO_TELEMETRY="1", TSN_TELEMETRY_CHILD="1",
               TSN_CACHE_DIR=str(root / "cache"), TSN_V2_CACHE=str(root / "units"),
               TSN_OUT=str(root / "out.c"), TSN_V2_STATS="1")
    original = None
    leaking = SOURCE.replace("s.add(n);", "saved = s.add(n);")
    for label, src, local in [
        ("cold", SOURCE, True), ("disabled", SOURCE, False),
        ("warm", SOURCE, True), ("leak", leaking, False),
        ("warm leak", leaking, False), ("restored", SOURCE, True),
    ]:
        env["TSN_V2_LOCAL_SET"] = "0" if label == "disabled" else "1"
        (root / "entry.ts").write_text(src)

        def run(*cmd):
            return subprocess.run([binary, *cmd, "entry.ts"], cwd=root, env=env,
                                  check=True, capture_output=True, text=True)

        build = run("build")
        c = (root / "out.c").read_text()
        for helper in ("new", "has", "add"):
            if ("tsn2_local_set_" + helper + "(" in c) != local:
                raise ValueError((label, helper))
        if label == "cold":
            original = c
        if local and c != original:
            raise ValueError("restoring eligibility changed the emitted program")
        audit = json.loads(run("audit", "--temps", "--all", "--format", "json").stdout)
        findings = [(f["category"], f["line"]) for f in audit["findings"]
                    if f.get("ir_op") == "LocalSet"]
        if findings != ([("temp-guarded", 5)] if local else []):
            raise ValueError((label, findings))
        total, hits = re.search(r"^v2: (\d+) functions, (\d+) from cache$", build.stderr, re.M).groups()
        if label in ("warm", "warm leak", "restored") and hits != total:
            raise ValueError((label, total, hits))
        print(label, "local" if local else "heap", hits + "/" + total)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp), str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else "tsn")
