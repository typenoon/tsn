#!/usr/bin/env python3
"""Use STAGE0 run --watch to exercise errors and recovery in a parent config."""
import json
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import sys
import tempfile
import time


def check(entry):
    with tempfile.TemporaryDirectory(prefix="config-watch-") as work:
        root = Path(work).resolve()
        project = root / "project"
        (project / "src").mkdir(parents=True)
        (project / "src/main.ts").write_text('console.log("WATCH_OK");\n')
        (project / "defaults.json").write_text("{}\n")
        (project / "tsconfig.json").write_text(json.dumps({
            "extends": ["./defaults.json", "../settings/legacy.json"],
            "compilerOptions": {"module": "commonjs", "target": "es2021", "noEmit": True},
            "files": ["src/main.ts"],
        }))
        mtime = project.stat().st_mtime_ns
        parent = root / "settings/legacy.json"
        parent.parent.mkdir()
        valid = '{"compilerOptions":{"strict":true}}\n'
        parent.write_text(valid)
        env = dict(os.environ, TSN_CACHE_DIR=str(root / "cache"), TSN_NO_TELEMETRY="1")
        for key in ("TSN_MODULE_GRAPH_CHECK", "TSN_MODULE_GRAPH_DIR", "TSN_NO_TYPECHECK"):
            env.pop(key, None)
        cmd = [str(Path(env["STAGE0"]).resolve(strict=True)), "run", "--watch", "-v", entry]
        print("WATCH", json.dumps(cmd), project, mtime, flush=True)
        proc = subprocess.Popen(cmd, cwd=project, env=env, start_new_session=True,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        buf = b""

        def read(deadline):
            nonlocal buf
            while b"\n" not in buf:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not select.select([proc.stdout], [], [], remaining)[0]:
                    return None
                block = os.read(proc.stdout.fileno(), 65536)
                if not block:
                    raise AssertionError(f"watch exited early, trailing bytes {buf!r}")
                buf += block
            raw, buf = buf.split(b"\n", 1)
            sys.stdout.buffer.write(raw + b"\n")
            sys.stdout.buffer.flush()
            return raw.decode().rstrip("\r")

        try:
            for stage, text, error in (
                ("initial", valid, None),
                ("malformed", '{"compilerOptions":{}\n', "TS1005"),
                ("repaired", valid, None),
                ("deleted", None, "TS5083"),
                ("restored", valid, None),
            ):
                print("PHASE", stage, parent, json.dumps(text), flush=True)
                if stage != "initial":
                    if text is None:
                        parent.unlink()
                    else:
                        pending = parent.with_suffix(".pending")
                        pending.write_text(text)
                        pending.replace(parent)
                    if read(time.monotonic() + 5) != "[tsn] change detected; rebuilding":
                        raise AssertionError(f"{stage} did not trigger a rebuild")
                lines = []
                deadline = time.monotonic() + 90
                while True:
                    line = read(deadline)
                    if line is None:
                        raise AssertionError(f"timeout during {stage}, trailing bytes {buf!r}")
                    if line.startswith("[tsn]"):
                        break
                    lines.append(line)
                output = [row for row in lines if row.startswith("WATCH_OK")]
                log = "\n".join(lines)
                errors = re.findall(r"error\[([A-Z]+[0-9]+)\]", log)
                if error:
                    if (line != "[tsn] build failed; waiting for changes" or output or
                            errors != [error] or "legacy.json" not in log or
                            "tsn: compiling " not in log or "tsn: up to date" in log or "tsn: linking" in log):
                        raise AssertionError(f"{stage} expected only {error} and no execution")
                elif line != "[tsn] exited with code 0; waiting for changes" or output != ["WATCH_OK"] or errors:
                    raise AssertionError(f"{stage} expected one successful execution")
                # The failure notice can precede the watcher's next snapshot.
                if read(time.monotonic() + 0.6) is not None or buf or proc.poll() is not None:
                    raise AssertionError(f"unexpected watch activity after {stage}")
                if project.stat().st_mtime_ns != mtime:
                    raise AssertionError("project directory timestamp changed")
        finally:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            proc.wait(timeout=5)
            proc.stdout.close()
        print("PASS config-watch", entry, "OK TS1005 OK TS5083 OK", flush=True)


if __name__ == "__main__":
    for target in (".", "src/main.ts"):
        check(target)
