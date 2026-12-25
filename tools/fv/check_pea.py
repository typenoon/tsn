#!/usr/bin/env python3
"""Exercise partial escape decisions and the unit cache with the real compiler."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

SOURCE = """export {};
let saved: unknown;
function test(n: number, x: boolean, y: boolean): number {
    if (n < 0) return test(-n, x, y);
    const p = {peaMark: n};
    const a = [n, n + 2];
    if (x) { saved = p; saved = a; }
    if (y) { Object.assign(Array.prototype, p); a[1]++; }
    return p.peaMark + a.length + a[1];
}
for (let i = 0; i < 16; ++i) console.log(test(-i, !!(i & 1), !!(i & 2)), saved);
"""


def check(root, binary):
    options = dict(strict=True, target="ESNext", module="ESNext", moduleResolution="bundler", types=[])
    (root / "tsconfig.json").write_text(json.dumps(dict(compilerOptions=options, files=["entry.ts"])))
    env = dict(os.environ, TSN_NO_TELEMETRY="1", TSN_TELEMETRY_CHILD="1",
               TSN_CACHE_DIR=str(root / "cache"), TSN_V2_CACHE=str(root / "units"),
               TSN_OUT=str(root / "out.c"), TSN_V2_STATS="1", TSN_V2_SEAL_OUT="1")
    env.pop("TSN_V2_NO_TEMP", None)
    reference = {}
    escaped = SOURCE.replace("if (x)", "saved = p; saved = a; if (x)")
    for name, src, guard in [
        ("cold", SOURCE, True), ("disabled", SOURCE, False), ("warm", SOURCE, True),
        ("leak", escaped, False), ("warm leak", escaped, False),
        ("restored", SOURCE, True), ("warm disabled", SOURCE, False)
    ]:
        env["TSN_V2_PEA"] = "0" if "disabled" in name else "1"
        (root / "entry.ts").write_text(src)

        def run(*cmd):
            return subprocess.run([binary, *cmd, "entry.ts"], cwd=root, env=env,
                                  check=True, capture_output=True, text=True)

        build = run("build")
        if "seal: patch Array.prototype.peaMark in test" not in build.stderr:
            raise ValueError((name, "missing Object.assign patch", build.stderr[-1000:]))
        c = (root / "out.c").read_bytes()
        if c != reference.setdefault((src, guard), c):
            raise ValueError((name, "stale output"))
        audit = json.loads(run("audit", "--temps", "--all", "--format", "json").stdout)
        actual = sorted((f["ir_op"], f["category"], f["line"]) for f in audit["findings"]
                        if f.get("ir_op", "").startswith("Partial") and f["function"] == "test")
        want = [("PartialArray", "temp-guarded", 6), ("PartialRecord", "temp-guarded", 5)]
        if actual != (want if guard else []):
            raise ValueError((name, actual))
        total, hits = re.search(r"^v2: (\d+) functions, (\d+) from cache$", build.stderr, re.M).groups()
        if (name.startswith("warm") or name == "restored") and hits != total:
            raise ValueError((name, total, hits))
        print(name, "partial" if guard else "ordinary", hits + "/" + total)
    if reference[SOURCE, True] == reference[SOURCE, False]:
        raise ValueError("the pass had no effect on generated C")

    # The unreachable return block must keep its old definition order, even
    # in configurations where the optimizer keeps all the dead code.
    (root / "entry.ts").write_text("""let saved: unknown;
function dead() {
    return 0;
    const p = {x: 1};
    const y = p.x + 1;
    if (y) saved = p;
    return y;
}
console.log(dead(), saved);
""")
    env.update(TSN_V2_OPT="-proofs", TSN_V2_PEA_DUMP="1")
    for pea in ("0", "1"):
        env["TSN_V2_PEA"] = pea
        build = run("build")
        if "v2 pea: dead " in build.stderr:
            raise ValueError("unreachable definition was rewritten")
    print("unreachable return OK")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp), str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else "tsn")
