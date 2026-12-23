"""Runtime decorators must be lowered or stop emission, including checked builds."""
from itertools import product
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

top = Path(__file__).resolve().parents[1]
tsn = Path(os.environ["STAGE0"]).resolve()
lib = Path(os.environ.get("TSN_LIB", top / "lib")).resolve() / "node"
graph = top / "compiler/ts/graph.ts"
env = dict(os.environ, TSN_NO_TELEMETRY="1")
for key in ("TSN_MODULE_GRAPH_DIR", "TSN_MODULE_GRAPH_CHECK", "TSN_NO_TYPECHECK", "TSN_OUT"):
    env.pop(key, None)


def run(*args, status=0, data=None, cwd=None, stdout_only=False, **extra):
    result = subprocess.run(args, cwd=cwd or work, env={**env, **extra}, input=data,
                            capture_output=True, timeout=180)
    assert result.returncode == status, (args, result.returncode, result.stdout, result.stderr)
    return result.stdout if stdout_only else result.stdout + result.stderr


def reject(*args, message=b"TSN2002", **extra):
    output = run(tsn, *args, status=1, **extra)
    assert message in output, (args, output)
    assert not (work / "out.c").exists() and not (work / "app").exists(), args
    return output


with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    env["TSN_CACHE_DIR"] = str(work / "cache")
    (work / "package.json").write_text('{"type":"module"}')
    source = """const calls: string[] = [];
function record(_fn: Function, ctx: ClassMethodDecoratorContext) {
  ctx.addInitializer(function() { calls.push(String(ctx.name)); });
}
export class Example {
  @record test() { return 10; }
}
console.log(new Example().test(), new Example().test(), calls.join(","));
"""
    (work / "standard.mts").write_text(source)
    (work / "type.mts").write_text("""import type { Example } from "./standard.mts";
// @record in a comment or string has no effect.
const x: Example | null = null;
console.log("@record", x);
""")
    expected = b"10 10 test,test\n"
    run(tsn, "check", "standard.mts")
    run(tsn, "audit", "standard.mts")
    assert run(tsn, "run", "--no-cache", "standard.mts") == expected
    assert not (work / "standard.mjs").exists()

    # Check the imported source under each target. Lowering may use a
    # different emit target, but must keep the original project's diagnostics.
    project = work / "project"
    project.mkdir()
    (project / "standard.ts").write_text(source)
    (project / "main.ts").write_text('import "./standard.js";\n')
    (project / "dynamic.ts").write_text('void import("./standard.js");\n')
    config = project / "tsconfig.json"
    opts = dict(module="ESNext", moduleResolution="bundler", strict=True, noEmit=True)
    for target, backend in (("ES2023", "c"), ("ESNext", "forge")):
        opts["target"] = target
        config.write_text(json.dumps(dict(compilerOptions=opts, files=["main.ts"])))
        run(tsn, "check", config)
        run(tsn, "build", "--no-cache", "--backend", backend, "--cc-flag", "-ffp-contract=off",
            config, "-o", "app")
        assert run(work / "app") == expected, target
        (work / "app").unlink()
    assert not list(project.glob("*.js"))
    assert (project / "standard.ts").read_text() == source
    (project / "standard.ts").write_text(source + 'const wrong: string = 42;\n')
    for verb in ("check", "build"):
        report = json.loads(reject(verb, "--format", "json", config, message=b"TS2322"))
        [error] = report["diagnostics"]
        assert error["code"] == "TS2322" and error["file"] == "project/standard.ts", error
        assert error["line"] == len(source.splitlines()) + 1, error
    assert run(tsn, "run", "--no-cache", "project/dynamic.ts", TSN_NO_TYPECHECK="1") == expected
    config.write_text(json.dumps(dict(compilerOptions=dict(opts, noCheck=True), files=["main.ts"])))
    assert run(tsn, "run", "--no-cache", config) == expected
    print("PASS standard decorators in bare, ES2023 and ESNext builds, diagnostics and unchecked imports", flush=True)

    # A valid member must not hide a later, unsupported parameter decorator.
    (work / "parameter.ts").write_text("""function parameter(...args: unknown[]) {}
class Example {
  @parameter ok() {}
  bad(@parameter value: number) {}
}
""")
    for code, flags in (("TS1206", {}), ("TSN2002", {"TSN_NO_TYPECHECK": "1"})):
        report = json.loads(reject("build", "--format", "json", "parameter.ts", message=code.encode(), **flags))
        [error] = report["diagnostics"]
        assert error["code"] == code and error["file"] == "parameter.ts", error
        if code == "TSN2002":
            assert (error["line"], error["col"]) == (4, 7) and error["end"] == {"line": 4, "col": 17}, error

    # Raw JS bypasses the TS emit pass. Never compile away its decorators.
    (work / "raw.js").write_text("""function record(fn, ctx) { ctx.addInitializer(() => console.log(ctx.name)); }
export class Example {
  @record test() { return 10; }
}
new Example();
""")
    for verb in ("check", "build", "audit"):
        report = json.loads(reject(verb, "--format", "json", "raw.js"))
        [error] = report["diagnostics"]
        assert error["code"] == "TSN2002" and error["file"] == "raw.js", error
        assert (error["line"], error["col"]) == (3, 3) and error["end"] == {"line": 3, "col": 10}, error
    for verb in ("build", "audit"):
        report = reject(verb, "--color", "never", "raw.js").decode()
        assert "raw.js:3:3" in report and "⟦" not in report, report
    for backend in ("forge", "c"):
        reject("build", "--backend", backend, "raw.js", "-o", "app")
    reject("run", "--no-cache", "raw.js")
    (work / "dynamic.js").write_text('void import("./raw.js");\n')
    reject("build", "dynamic.js", TSN_NO_TYPECHECK="1")
    (work / "unchecked.json").write_text('{"compilerOptions":{"allowJs":true,"noCheck":true},"files":["raw.js"]}')
    reject("build", "unchecked.json")
    # Dependencies may not be in the set scanned by the project checker.
    dep = work / "node_modules/decorated"
    dep.mkdir(parents=True)
    (dep / "package.json").write_text('{"name":"decorated","type":"module","exports":"./index.ts"}')
    (dep / "index.ts").write_bytes((work / "standard.mts").read_bytes())
    (work / "npm.mts").write_text('import { Example } from "decorated"; new Example();\n')
    reject("build", "npm.mts", TSN_NO_TYPECHECK="1")
    previous = work / "existing"
    previous.write_bytes(b"untouched")
    reject("build", "raw.js", "-o", previous)
    assert previous.read_bytes() == b"untouched"
    print("PASS residual decorator rejection in check/build/audit/run, imports, and unchecked builds", flush=True)

    helper = work / "graph"
    run(tsn, "build", "--no-cache", graph, "-o", helper, cwd=top)
    # Check the real consumers, including the loop that combines file decisions.
    clean = dict(path=str(work / "type.mts"), esmSyntax=True, sites=[], runtime=True, decorated=False)
    for program in (["node", graph], [helper]):
        for runtime, decorated in product((False, True), repeat=2):
            row = dict(clean, path=str(work / "raw.js"), runtime=runtime, decorated=decorated)
            bad = runtime and decorated
            out = run(*program, "--check-v2", lib, data=json.dumps(dict(files=[clean, row], deps=[[1], []])).encode(), status=int(bad))
            assert out == (b"" if bad else b"TSN-GRAPH/2 0\nTSN-SCC/1 0 1\n"), out
        for key in ("runtime", "decorated"):
            for value in (None, 0, "true"):
                row = clean.copy()
                if value is None:
                    del row[key]
                else:
                    row[key] = value
                assert not run(*program, "--check-v2", lib, data=json.dumps(dict(files=[row], deps=[[]])).encode(), status=2)
    print("PASS native and Node helper decisions and malformed facts", flush=True)

    # All three spellings must share one lowered module. Its type-only
    # dependency has a real JS sibling which must remain untouched.
    aliases = work / "aliases"
    aliases.mkdir()
    options = dict(opts, allowImportingTsExtensions=True, paths={"local-service": ["./service.ts"]})
    (aliases / "tsconfig.json").write_text(json.dumps(dict(compilerOptions=options, files=["main.ts"])))
    (aliases / "service.ts").write_text(source)
    (aliases / "types.ts").write_text(source)
    sentinel = 'throw new Error("unreachable sibling");\n'
    (aliases / "types.js").write_text(sentinel)
    (aliases / "main.ts").write_text("""import { Example as Alias } from "local-service";
import { Example as Direct } from "./service.ts";
import { Example as JS } from "./service.js";
import type { Example } from "./types.ts";
const x: Example = new Alias();
console.log(Alias === Direct, Direct === JS, x.test());
""")
    for flags in ({}, {"TSN_MODULE_GRAPH_CHECK": str(helper)}):
        log = run(tsn, "build", "--no-cache", aliases, "-o", "app", **flags)
        assert (b"module graph cross-check passed" in log) == bool(flags), log
        assert run(work / "app") == expected + b"true true 10\n"
        (work / "app").unlink()
        assert (aliases / "types.js").read_text() == sentinel
        assert not (aliases / "service.js").exists()
    print("PASS standard decorator module identity with local paths, .ts and .js imports", flush=True)
    # Rewriting a runtime .ts specifier to .js must not bring back elided imports.
    options["rewriteRelativeImportExtensions"] = True
    (aliases / "tsconfig.json").write_text(json.dumps(dict(compilerOptions=options, files=["main.ts"])))
    main = aliases / "main.ts"
    main.write_text(main.read_text().replace('import type { Example }', 'import { type Example }'))
    for flags in ({}, {"TSN_MODULE_GRAPH_CHECK": str(helper)}):
        run(tsn, "build", "--no-cache", aliases, "-o", "app", **flags)
        assert run(work / "app") == expected + b"true true 10\n"
        (work / "app").unlink()
        assert (aliases / "types.js").read_text() == sentinel
    print("PASS rewritten relative specifiers and erased type imports", flush=True)

    env["TSN_MODULE_GRAPH_CHECK"] = str(helper)
    assert run(tsn, "run", "standard.mts", stdout_only=True) == expected
    # A type-only dependency must not claim or execute its JS sibling.
    sibling = work / "standard.mjs"
    sibling.write_text(sentinel)
    # Without verbatimModuleSyntax, even an ordinary import used exclusively
    # in a type position is erased.
    original = (work / "type.mts").read_text()
    for clause in ("type { Example }", "{ type Example }", "{ Example }"):
        (work / "type.mts").write_text(original.replace("type { Example }", clause))
        run(tsn, "check", "type.mts")
        assert run(tsn, "run", "type.mts", stdout_only=True) == b"@record null\n", clause
        assert sibling.read_text() == sentinel, clause
    sibling.unlink()

    # Disagree deliberately in each direction and observe the native exit status.
    (work / "raw-type.mts").write_text('import type { Example } from "./raw.js";\nconsole.log("type only");\n')
    (work / "raw-type.json").write_text(json.dumps(
        dict(compilerOptions=dict(opts, allowJs=True), files=["raw-type.mts"])))
    wrapper = work / "wrapper"
    wrapper.write_text(f"#!{sys.executable}\n" + """
import json, subprocess, sys
from pathlib import Path
base = Path(__file__).parent
request = json.load(sys.stdin)
files = request["files"]
mode = (base / "mode").read_text()
[example] = [f for f in files if Path(f["path"]).name == "raw.js"]
assert example["decorated"] and example["runtime"] == (mode != "force")
if mode == "force":
    example["runtime"] = True
if mode == "erase":
    example["decorated"] = False
p = subprocess.run([base / "graph", *sys.argv[1:]], input=json.dumps(request).encode())
(base / "status").write_text(str(p.returncode))
sys.exit(p.returncode)
""")
    wrapper.chmod(0o700)
    env["TSN_MODULE_GRAPH_CHECK"] = str(wrapper)
    for mode, code in (("normal", "1"), ("erase", "0"), ("force", "1")):
        (work / "mode").write_text(mode)
        if mode == "force":
            reject("run", "raw-type.json", message=b"module graph cross-check")
        else:
            reject("build", "raw.js", "-o", "app")
        assert (work / "status").read_text() == code, mode
        (work / "status").unlink()
    print("PASS type-only import, native veto, and independent Rust veto", flush=True)

    env["TSN_MODULE_GRAPH_CHECK"] = str(helper)
    run(env.get("TSC", "tsc"), "--target", "es2022", "--module", "nodenext", "--skipLibCheck",
        "--strict", "--outDir", "emitted", "standard.mts")
    assert run("node", "emitted/standard.mjs") == expected
    run(tsn, "build", "emitted/standard.mjs", "-o", "app")
    assert run(work / "app") == expected
    print("PASS both initializers after TypeScript lowering")
