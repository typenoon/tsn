#!/usr/bin/env python3
"""Check both selection and C emission for short, read-only array scans.

Run python3 tools/fv/check_stack_scans.py /path/to/tsn from the repository root.
These programs are compiled only. Some negative cases would not terminate.
For observable behavior see tests/v2/v2_opt_157_bounded_array_scan.ts.
"""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


SCAN = """function scan(x: number) {
    const a = [x, x + 1, x + 2];
    let total = 0;
    for (let i = 0; i < a.length; i++) {
        total += a[i];
    }
    return total;
}
(globalThis as any).result = scan(9);
"""


def cases():
    read = "total += a[i];"
    yield "increment", SCAN, 1
    yield "addition", SCAN.replace("i++", "i = i + 1"), 1
    yield "early exit", SCAN.replace(read, read + " if (total > x) break;"), 1
    yield "eight", SCAN.replace("x + 2", "x + 2, 1, 2, 3, 4, 5"), 1
    for name, old, new in [
        ("nine", "x + 2", "x + 2, 1, 2, 3, 4, 5, 6"),
        ("negative", "i = 0", "i = -1"),
        ("fraction", "i = 0", "i = 0.25"),
        ("decrement", "i++", "i--"),
        ("inclusive", "i <", "i <="),
        ("offset", "a[i]", "a[i + 1]"),
        ("write", read, "a[i] = 9; " + read),
        ("alias", read, "(globalThis as any).saved = a; " + read),
        ("capture", read, "(globalThis as any).get = () => a; " + read),
        ("return", "return total", "return [total, a]"),
        ("second back edge", read, "if (i === 0) { i = -3; continue; } " + read),
        ("throw", read, "try { if (i === 2) throw a; } catch (e) { return e; } " + read),
    ]:
        yield name, SCAN.replace(old, new), 0
    yield "hole", SCAN.replace("x + 1,", ",").replace("a[i]", "a[i]!"), 0
    yield "async", SCAN.replace("function", "async function").replace(read, "await 0; " + read), 0
    yield "generator", SCAN.replace("function", "function*").replace(read, "yield 0; " + read), 0


def main():
    compiler = Path(sys.argv[1]).resolve()
    root = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory() as name:
        work = Path(name)
        config = dict(strict=True, target="ESNext", module="ESNext", moduleResolution="bundler", types=[])
        (work / "tsconfig.json").write_text(json.dumps({"compilerOptions": config, "files": ["main.ts"]}))
        env = {k: v for k, v in os.environ.items() if not k.startswith("TSN_")}
        env.update(TSN_HOME=str(root), TSN_LIB=str(root / "lib"), TSN_NO_TELEMETRY="1",
                   TSN_OUT="out.c", TSN_V2_STATS="1", TSN_V2_CACHE=str(work / "cache"))
        for case, source, expected in cases():
            (work / "main.ts").write_text(source)
            out = work / "out.c"
            out.unlink(missing_ok=True)
            result = subprocess.run([compiler, "build", "main.ts"], cwd=work, env=env,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            if result.returncode:
                raise RuntimeError(f"{case}\n{result.stdout}")
            selected = re.findall(r"^v2 stack: (\d+) bounded array scans$", result.stdout, re.M)
            emitted = out.read_bytes().count(b"tsn2_new_arr_stk(")
            if selected != [str(expected)] or emitted != expected:
                raise ValueError(f"{case} expected {expected}, selected {selected}, emitted {emitted}")
            print("ok", case, expected)


if __name__ == "__main__":
    main()
