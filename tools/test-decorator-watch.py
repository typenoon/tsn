#!/usr/bin/env python3
"""Check cached run --watch across config changes and JS sibling conflicts."""
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import tempfile
import time


def check(target):
    with tempfile.TemporaryDirectory(prefix="decorator-watch-") as tmp:
        root = Path(tmp)
        project = root / "project"
        (project / "src").mkdir(parents=True)
        (project / "src/main.ts").write_text("""let calls = 0;
function mark(...args: unknown[]): void { calls += args.length; }
@mark
class Service {}
console.log("WATCH_DECORATOR", calls);
""")

        def configure(legacy):
            config = {"compilerOptions": {"module": "commonjs", "target": "es2021",
                      "strict": True, "noEmit": True, "experimentalDecorators": legacy},
                      "files": ["src/main.ts"]}
            if legacy is None:
                config["compilerOptions"].update(target="invalid", experimentalDecorators=False)
            pending = root / "pending.json"
            pending.write_text(json.dumps(config) + "\n")
            pending.replace(project / "tsconfig.json")

        configure(True)
        env = dict(os.environ, TSN_CACHE_DIR=str(root / "cache"), TSN_NO_TELEMETRY="1")
        for key in ("TSN_MODULE_GRAPH_CHECK", "TSN_MODULE_GRAPH_DIR", "TSN_NO_TYPECHECK"):
            env.pop(key, None)
        cmd = [str(Path(env["STAGE0"]).resolve()), "run", "--watch", "-v",
               "--cc-flag", "-ffp-contract=off", target]
        proc = subprocess.Popen(cmd, cwd=project, env=env, start_new_session=True,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        log = []
        buf = b""

        def line_until(deadline):
            nonlocal buf
            while b"\n" not in buf:
                left = deadline - time.monotonic()
                if left <= 0 or not select.select([proc.stdout], [], [], left)[0]:
                    return None
                block = os.read(proc.stdout.fileno(), 65536)
                if not block:
                    raise AssertionError(f"watch exited early, trailing bytes {buf!r}")
                buf += block
            raw, buf = buf.split(b"\n", 1)
            line = raw.decode(errors="replace").rstrip("\r")
            log.append(line)
            return line

        def observe(stage, calls=None, error=None):
            changed = stage == "initial"
            ran = diagnosed = False
            deadline = time.monotonic() + 60
            while True:
                line = line_until(deadline)
                if line is None:
                    raise AssertionError(f"timeout during {stage}")
                if line == "[tsn] change detected; rebuilding":
                    changed = True
                if line.startswith("WATCH_DECORATOR"):
                    if not changed or error or ran or line != f"WATCH_DECORATOR {calls}":
                        raise AssertionError("unexpected binary execution or decorator count")
                    ran = True
                if "TS6046" in line or "TSN2002" in line:
                    if not changed or not error or error not in line:
                        raise AssertionError("unexpected rejection")
                    diagnosed = True
                if line.startswith("[tsn] exited with ") or line.startswith("[tsn] build failed"):
                    expected = "build failed" if error else "exited with code 0"
                    if (line != f"[tsn] {expected}; waiting for changes"
                            or ran != (calls is not None) or diagnosed != (error is not None)):
                        raise AssertionError(f"wrong outcome during {stage}")
                    break
            # The failure notice precedes the driver's watch snapshot.
            if error and line_until(time.monotonic() + 0.6) is not None:
                raise AssertionError("unexpected activity after rejection")

        try:
            observe("initial", calls=1)
            configure(False)
            observe("standard", calls=2)

            # Only the sibling changes. The failed build must keep watching it.
            sibling = project / "src/main.js"
            sentinel = 'throw new Error("conflicting sibling");\n'
            sibling.write_text(sentinel)
            observe("conflicting sibling", error="TSN2002")
            if sibling.read_text() != sentinel:
                raise AssertionError("overwrote the JS sibling")
            sibling.unlink()
            observe("removed sibling", calls=2)

            configure(None)
            observe("invalid config", error="TS6046")
            configure(True)
            observe("restored legacy", calls=1)
        except Exception:
            print(f"watch {target}\n" + "\n".join(log), flush=True)
            raise
        finally:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            proc.wait(timeout=5)
            proc.stdout.close()
        print(f"PASS watch {target} with cache enabled, legacy -> standard -> TSN2002 -> standard -> invalid config -> legacy", flush=True)


if __name__ == "__main__":
    for entry in (".", "src/main.ts"):
        check(entry)
