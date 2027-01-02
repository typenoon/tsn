#!/usr/bin/env python3
"""Compare cached, clean and watched builds after module lookup changes.

    python3 tools/fv/check_resolution_cache.py target/release/tsn
    python3 tools/fv/check_resolution_cache.py target/release/tsn --backend c
    python3 tools/fv/check_resolution_cache.py target/release/tsn --ts-driver

For a bootstrapped driver, invoke it directly and set TSN_CORE_BIN to its core.
"""
import argparse
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import tempfile
import time


def fixture(app):
    (app / "a").mkdir(parents=True)
    (app / "a/index.ts").write_text('export const v = 1;\n')
    (app / "main.ts").write_text('import {v} from "./a"; import {x} from "pkg"; console.log("result", v, x);\n')
    (app / "tsconfig.json").write_text(json.dumps({
        "compilerOptions": {"module": "esnext", "moduleResolution": "bundler", "strict": True,
                            "target": "esnext", "types": [], "noEmit": True},
        "files": ["main.ts"],
    }))
    package = app / "node_modules/pkg"
    package.mkdir(parents=True)
    (package / "index.d.ts").write_text("export declare const x: string;\n")
    for x in ("A", "B"):
        (package / f"{x}.js").write_text(f'export const x = "{x}";\n')

    def switch(x):
        # The declaration the checker sees never changes. Node selects the
        # implementation by the import condition in this package manifest.
        pending = package / "pending"
        pending.write_text(json.dumps({"name": "pkg", "type": "module",
            "exports": {"types": "./index.d.ts", "import": f"./{x}.js"}}))
        pending.replace(package / "package.json")

    switch("A")
    shadow = app / "a.ts"
    yield "initial", "result 1 A"
    shadow.write_text("export const v = 2;\n")
    yield "shadow", "result 2 A"
    switch("B")
    yield "package", "result 2 B"
    shadow.unlink()
    yield "fallback", "result 1 B"
    (app / "a/index.ts").unlink()
    yield "missing", None
    shadow.write_text("export const v = 3;\n")
    yield "recover", "result 3 B"


def check_cache(cmd, app, env):
    def run(*options):
        p = subprocess.run([*cmd, *options, "main.ts"], cwd=app, env=env,
                           capture_output=True, timeout=180, text=True)
        hit = "tsn: up to date (" in p.stderr
        fresh = "tsn: compiling " in p.stderr
        if hit == fresh:
            raise AssertionError(f"ambiguous cache state: {p}")
        result = (p.returncode, p.stdout, "TS2307" in p.stderr)
        return result, hit, p.stderr

    for stage, output in fixture(app):
        expected = (0, output + "\n", False) if output else (1, "", True)
        cached, hit, log = run()
        clean, reused, ref_log = run("--no-cache")
        if cached != expected or clean != expected or hit or reused:
            raise AssertionError(f"{stage} expected {expected}, cached={cached}, clean={clean}\n{log}{ref_log}")
        if output:
            # Touching an unrelated file inside a probed directory is not a
            # resolution change. Do not invalidate by directory mtime.
            (app / "a/unused.txt").write_text(stage)
            repeated, hit, log = run()
            if repeated != expected or not hit:
                raise AssertionError(f"{stage} expected cache hit, got {repeated}\n{log}")
        print("PASS cache", stage, output or "TS2307", flush=True)


def check_watch(cmd, app, env):
    phases = fixture(app)
    initial = next(phases)
    process = subprocess.Popen([*cmd, "--watch", "main.ts"], cwd=app, env=env, start_new_session=True,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    buf = b""

    def read(deadline):
        nonlocal buf
        while b"\n" not in buf:
            wait = deadline - time.monotonic()
            if wait <= 0 or not select.select([process.stdout], [], [], wait)[0]:
                return None
            chunk = os.read(process.stdout.fileno(), 65536)
            if not chunk:
                raise AssertionError(f"watch exited early, trailing bytes {buf!r}")
            buf += chunk
        line, buf = buf.split(b"\n", 1)
        return line.decode(errors="replace").rstrip("\r")

    def observe(stage, output):
        deadline = time.monotonic() + 180
        log = []
        if stage != "initial" and read(time.monotonic() + 8) != "[tsn] change detected; rebuilding":
            raise AssertionError(f"{stage} did not trigger a rebuild")
        while True:
            line = read(deadline)
            if line is None:
                raise AssertionError(f"timeout during {stage}, log={log}")
            log.append(line)
            if line.startswith("[tsn]"):
                break
        got = [s for s in log if s.startswith("result ")]
        status = "exited with code 0" if output else "build failed"
        if (line != f"[tsn] {status}; waiting for changes" or got != ([output] if output else [])
                or ("TS2307" in "\n".join(log)) != (output is None)):
            raise AssertionError(f"{stage} expected {output}, log={log}")
        # A failure notification can precede the next watch snapshot.
        if not output and read(time.monotonic() + 0.6) is not None:
            raise AssertionError(f"unexpected extra rebuild after {stage}")
        print("PASS watch", stage, output or "TS2307", flush=True)

    try:
        observe(*initial)
        (app / "a/unrelated.txt").write_text("ignore")
        if read(time.monotonic() + 0.7) is not None:
            raise AssertionError("unrelated directory edit restarted the program")
        for phase in phases:
            observe(*phase)
    finally:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait(timeout=5)
        process.stdout.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("driver", type=Path)
    parser.add_argument("--backend", choices=["forge", "c"], default="forge")
    parser.add_argument("--ts-driver", action="store_true", help="run the TypeScript driver under Node 24")
    args = parser.parse_args()
    env = dict(os.environ, TSN_NO_TELEMETRY="1")
    for key in ("TSN_MODULE_GRAPH_DIR", "TSN_MODULE_GRAPH_CHECK", "TSN_NO_TYPECHECK", "TSN_OUT"):
        env.pop(key, None)
    cmd = [args.driver.resolve(strict=True)]
    if args.ts_driver:
        env["TSN_CORE_BIN"] = str(cmd[0])
        cmd = ["node", Path(__file__).resolve().parents[2] / "compiler/ts/cli.ts"]
    cmd += ["run", "-v", "--backend", args.backend, "--cc-flag", "-ffp-contract=off"]
    for test in (check_cache, check_watch):
        with tempfile.TemporaryDirectory(prefix="resolution-cache-") as tmp:
            root = Path(tmp).resolve()
            test(cmd, root / "app", env | {"TSN_CACHE_DIR": str(root / "cache")})
    print("RESOLUTION_CACHE_OK", args.backend)


if __name__ == "__main__":
    main()
