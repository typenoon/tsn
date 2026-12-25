#!/usr/bin/env python3
"""Check an unchanged borrow annotation against body edits and a warm unit cache."""
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

SOURCE = """export {};
let saved: number[] = [];
const seed = [10, 11, 12];
function caller(n: number): number {
    if (n < 0) return caller(-n);
    return score([n, n + 1, n + 2], n);
}
/** @tsnBorrow row */
function score(row: number[], n: number): number {
    saved = seed;
    if (n < -1) return score(seed, 1);
    n = n > 10 ? n * 7 - 1 : n + 3;
    n = n > 20 ? n * 5 - 2 : n + 4;
    n = n > 30 ? n * 3 - 3 : n + 5;
    n = n > 40 ? n * 2 - 4 : n + 6;
    return n + row.length + row[0] + row[2];
}
let sum = 0;
for (let i = 0; i < 80; ++i) sum += caller(i);
console.log(sum, saved[0]);
"""


def check(root, binary):
    config = root / "tsconfig.json"
    config.write_text('{"compilerOptions":{"strict":true,"target":"ESNext","module":"ESNext",'
                      '"moduleResolution":"bundler","types":[]},"files":["entry.ts"]}')
    env = dict(os.environ, TSN_NO_TELEMETRY="1", TSN_TELEMETRY_CHILD="1",
               TSN_V2_CACHE=str(root / "units"), TSN_CACHE_DIR=str(root / "cache"),
               TSN_V2_STATS="1", TSN_OUT=str(root / "out.c"))
    original = None
    leaking = SOURCE.replace("saved = seed", "saved = row")
    for label, src, diagnostic, stack in [
        ("read", SOURCE, "length >= 3", True),
        ("leak", leaking, "cannot prove", False),
        ("warm leak", leaking, "cannot prove", False),
        ("longer", SOURCE.replace("row[2]", "row[3]"), "length >= 4", False),
        ("restored", SOURCE, "length >= 3", True),
        ("disabled", SOURCE, "length >= 3", False),
    ]:
        (root / "entry.ts").write_text(src)
        env["TSN_V2_BORROW"] = "0" if label == "disabled" else "1"
        p = subprocess.run([binary, "build", str(config)], cwd=root, env=env, check=True,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        tags = [s for s in p.stderr.splitlines() if "@tsnBorrow" in s]
        if len(tags) != 1 or diagnostic not in tags[0]:
            raise ValueError((label, tags))
        c = (root / "out.c").read_text()
        body, = re.findall(r"^TSN2_UFN [^\n]+?\{ // caller\n.*?^\}", c, re.M | re.S)
        if ("tsn2_new_arr_stk(" in body) != stack or ("tsn2_new_arr(" in body) == stack:
            raise ValueError((label, body))
        if label == "read":
            original = c
        if label == "restored" and c != original:
            raise ValueError("restoring the body changed the generated program")
        all_units, hits = re.search(r"^v2: (\d+) functions, (\d+) from cache$", p.stderr, re.M).groups()
        if label in ("warm leak", "restored") and hits != all_units:
            raise ValueError((label, hits, all_units))
        print(label, diagnostic, "stack" if stack else "heap", hits + "/" + all_units)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp), str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else "tsn")
