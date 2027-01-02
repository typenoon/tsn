#!/usr/bin/env python3
"""Compare array pattern evaluation with Node 24, including observable cleanup.

python3 tools/fv/check_iterator_close.py target/release/tsn --seed 41 --cases 96
Use --backend forge or --backend c for a single backend. Failures save the
original and reduced programs, inputs, and both transcripts under --out.
"""
import argparse
from dataclasses import asdict, dataclass, replace
import json
import os
from pathlib import Path
import random
import shutil
import subprocess
import tempfile


# Each form consumes the same instrumented iterator. A comma in the pattern
# advances it but must not read the value getter. Some targets execute before
# the first next; others throw only after the iterator is exhausted.
FORMS = {
    "binding": "const [@x = fail()] = src; log.push(String(x));",
    "assignment": "let x: any; [@x = fail()] = src; log.push(String(x));",
    "parameter": "function f([@x = fail()]: any) { log.push(String(x)); } f(src);",
    "early": "const [@x = 0] = src; log.push(String(x));",
    "skip": "const [@,] = src;",
    "skip_assign": "[@,] = src;",
    "key": "const o: any = {}; [@o[fail()]] = src;",
    "setter": "const o = { set x(v: any) { fail(); } }; [@o.x] = src;",
    "rest_key": "const o: any = {}; [@...o[fail()]] = src;",
    "rest_store": "const o = { set x(v: any) { fail(); } }; [@...o.x] = src;",
    "object": "const [@{ x }] = src; log.push(String(x));",
    "nested": "const [[@x = fail()]] = outer; log.push(String(x));",
    "nested_assign": "let x: any; [[@x = fail()]] = outer; log.push(String(x));",
    "for_of": "for (const [@x = fail()] of outer) { log.push(String(x)); break; }",
}
NESTED = {"nested", "nested_assign", "for_of"}
STEP = ("ok", "open", "next", "done", "value", "primitive")
CLOSE = ("ok", "getter", "missing", "throw", "invalid", "primitive")


@dataclass(frozen=True)
class Case:
    form: str
    skip: int = 0
    length: int = 1
    step: str = "ok"
    at: int = 0
    close: str = "ok"
    outer: str = "ok"
    defined: bool = False
    array: bool = False


def generate(seed, count):
    rng = random.Random(seed)
    # Anchor both original regressions, then vary syntactic form, completion
    # kind, failing step, and whether acquisition can take an array fast path.
    cases = [Case("binding"), Case("skip", step="value")]
    forms = list(FORMS)
    while len(cases) < count:
        rng.shuffle(forms)
        for form in forms:
            skip = rng.randrange(3)
            cases.append(Case(form, skip, rng.choice([0, skip + 1, skip + 2]),
                              rng.choice(STEP) if rng.random() < .5 else "ok",
                              rng.randrange(skip + 1), rng.choice(CLOSE),
                              rng.choice(CLOSE) if form in NESTED else "ok",
                              rng.choice([False, True]), rng.choice([False, True])))
    return cases[:count]


HEADER = """export {};
const log: string[] = [];
const original = new Error("consumer");
function fail(): never { log.push("fail"); throw original; }
function make(name: string, value: any, length: number, step: string, at: number,
              close: string, array: boolean): any {
  function mark(s: string) { log.push(name + s); }
  const input: any = array ? [] : {};
  input[Symbol.iterator] = function () {
    mark("open");
    if (step === "open") throw "open-error";
    let i = 0;
    return {
      next() {
        const pos = i++;
        mark("next" + pos);
        if (pos === at && step === "next") throw "next-error";
        if (pos === at && step === "primitive") return 7;
        return {
          get done() {
            mark("done");
            if (pos === at && step === "done") throw "done-error";
            return pos >= length;
          },
          get value() {
            mark("value");
            if (pos === at && step === "value") throw "value-error";
            return value;
          }
        };
      },
      get return() {
        mark("get-return");
        if (close === "getter") throw "getter-error";
        if (close === "missing") return null;
        if (close === "invalid") return 1;
        return function () {
          mark("return");
          if (close === "throw") throw "close-error";
          if (close === "primitive") return 3;
          return {};
        };
      }
    };
  };
  return input;
}
function test(id: number, run: () => void) {
  log.length = 0;
  try { run(); }
  catch (e) { log.push(e === original ? "original" : e instanceof TypeError ? "TypeError" : String(e)); }
  console.log(id, log.join(" "));
}
"""


def render(cases):
    parts = [HEADER]
    for index, c in enumerate(cases):
        value = "5" if c.defined else "undefined"
        args = ", ".join(map(json.dumps, (c.length, c.step, c.at, c.close, c.array)))
        parts.append(f'test({index}, () => {{\n  const src = make("", {value}, {args});')
        if c.form in NESTED:
            parts.append(f'  const outer = make("outer.", src, 1, "ok", 0, "{c.outer}", false);')
        parts.append("  " + FORMS[c.form].replace("@", "," * c.skip) + "\n});")
    return "\n".join(parts) + "\n"


def shrink(cases, fails):
    # Delta-debug batches first. Retain the same backend and failure class
    # throughout (a compile failure cannot stand in for a wrong answer).
    parts = 2
    while len(cases) > 1:
        width = (len(cases) + parts - 1) // parts
        for start in range(0, len(cases), width):
            candidate = cases[:start] + cases[start + width:]
            if candidate and fails(candidate):
                cases = candidate
                parts = max(2, parts - 1)
                break
        else:
            if parts >= len(cases):
                break
            parts = min(len(cases), 2 * parts)
    for i, case in enumerate(cases):
        defaults = Case(case.form)
        for field, value in asdict(defaults).items():
            if getattr(cases[i], field) != value:
                candidate = cases.copy()
                candidate[i] = replace(cases[i], **{field: value})
                if fails(candidate):
                    cases = candidate
    return cases


def run(args, work):
    env = dict(os.environ, TSN_NO_TELEMETRY="1")
    env.pop("TSN_NO_TYPECHECK", None)
    env.setdefault("TSN_CACHE_DIR", str(work / "cache"))
    env.setdefault("TSN_HOME", str(Path(__file__).resolve().parents[2]))
    env.setdefault("TSN_LIB", str(Path(env["TSN_HOME"]) / "lib"))
    (work / "tsconfig.json").write_text(json.dumps({
        "compilerOptions": {"strict": True, "target": "ESNext", "module": "ESNext",
                            "moduleResolution": "bundler", "types": []},
        "files": ["main.ts"],
    }))

    def invoke(cmd):
        try:
            p = subprocess.run(cmd, cwd=work, env=env, timeout=args.timeout,
                               capture_output=True, check=False)
            return p.returncode, p.stdout, p.stderr
        except subprocess.TimeoutExpired as e:
            return "timeout", e.stdout or b"", e.stderr or b""

    def compare(cases, backend):
        (work / "main.ts").write_text(render(cases))
        code, expected, stderr = invoke([args.node, "main.ts"])
        if code or len(expected.splitlines()) != len(cases):
            raise RuntimeError(f"Node reference failed ({code}): {stderr[-2000:]!r}")
        flags = ["--backend", backend] + (["--release"] if backend == "c" else [])
        code, actual, stderr = invoke([args.tsn, "build", *flags, "main.ts", "-o", "native"])
        phase = "build"
        if not code:
            phase = "run"
            code, actual, stderr = invoke([str(work / "native")])
        failure = (phase, code) if code else ("output" if actual != expected else None)
        return failure, expected, actual, stderr

    def save(path, batch, result):
        path.mkdir()
        (path / "main.ts").write_text(render(batch))
        shutil.copyfile(work / "tsconfig.json", path / "tsconfig.json")
        data = {"seed": args.seed, "backend": backend, "failure": result[0],
                "cases": [asdict(c) for c in batch]}
        (path / "cases.json").write_text(json.dumps(data, indent=2) + "\n")
        for name, blob in zip(("node.stdout", "tsn.stdout", "tsn.stderr"), result[1:]):
            (path / name).write_bytes(blob)

    batch = generate(args.seed, args.cases)
    failed = False
    for backend in [args.backend] if args.backend else ["forge", "c"]:
        result = compare(batch, backend)
        if result[0] is None:
            print(f"PASS {backend} seed={args.seed} cases={len(batch)}")
            continue
        failed = True
        args.out.mkdir(parents=True, exist_ok=True)
        path = Path(tempfile.mkdtemp(prefix=f"iterator-{args.seed}-{backend}-", dir=args.out))
        save(path / "original", batch, result)
        print(f"FAIL {backend} seed={args.seed} {result[0]} saved in {path}", flush=True)
        reduced = shrink(batch, lambda trial: compare(trial, backend)[0] == result[0])
        replay = compare(reduced, backend)
        if replay[0] == result[0]:
            save(path / "reduced", reduced, replay)
            print(f"Reduced to {len(reduced)} cases: {path / 'reduced/main.ts'}")
        else:
            print("Failure did not reproduce on replay. Kept original only.")
    return int(failed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tsn", nargs="?", default="tsn")
    parser.add_argument("--node", default="node")
    parser.add_argument("--backend", choices=("forge", "c"))
    parser.add_argument("--seed", type=int, default=41)
    parser.add_argument("--cases", type=int, default=48)
    parser.add_argument("--timeout", type=int, default=180, help="seconds per command")
    parser.add_argument("--out", type=Path, default=Path("iterator-failures"))
    args = parser.parse_args()
    if args.cases < 1 or args.timeout < 1:
        parser.error("--cases and --timeout must be positive")
    for option in ("tsn", "node"):
        binary = shutil.which(getattr(args, option))
        if not binary:
            parser.error(f"cannot find {getattr(args, option)}")
        setattr(args, option, str(Path(binary).resolve()))
    with tempfile.TemporaryDirectory() as tmp:
        return run(args, Path(tmp))


if __name__ == "__main__":
    raise SystemExit(main())
