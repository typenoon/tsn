#!/usr/bin/env python3
"""Compare the Rust resolver, Node 24 running TypeScript, and tsn-native TypeScript."""

import argparse
import difflib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
PROJECT = "$ROOT/project"
SRC = PROJECT + "/src"
DEPS = PROJECT + "/node_modules"
DUAL = DEPS + "/dual"


def build_reference(work, env):
    # Compile the real resolver in isolation, using the same dependency version.
    # Include the exact AST-independent npm helper bodies to avoid rebuilding tsrs.
    npm_source = (REPO / "src/npm.rs").read_text()
    nodelib_source = (REPO / "src/nodelib.rs").read_text()

    def function(source, name):
        return re.search(rf"^(?:pub )?fn {name}\b.*?^}}", source, re.M | re.S).group()

    builtins = re.search(r"^pub const BUILTINS:.*?^\];", nodelib_source, re.M | re.S).group()
    prefix_only = re.search(r"^const PREFIX_ONLY:.*?\];", nodelib_source, re.M | re.S).group()
    nodelib = work / "nodelib.rs"
    nodelib.write_text(builtins + "\n" + prefix_only + "\n" + function(nodelib_source, "builtin_name") + "\n")
    npm = work / "npm.rs"
    require_prefix = re.search(r"^const REQUIRE_PREFIX: .*?;$", npm_source, re.M).group()
    npm.write_text(require_prefix + "\n" + "\n\n".join(function(npm_source, name) for name in (
        "is_js_name", "is_ts_name", "is_text_name", "handles", "dir_of",
        "resolve_ts_relative", "script_kind_of", "dyn_not_found", "require_key",
    )) + "\n")

    dependencies = tomllib.loads((REPO / "Cargo.lock").read_text())["package"]
    version = next(dep["version"] for dep in dependencies if dep["name"] == "rustc-hash")
    manifest = work / "Cargo.toml"
    manifest.write_text(f"""[package]
name = "resolve-reference"
version = "0.0.0"
edition = "2024"

[dependencies]
rustc-hash = "={version}"

[[bin]]
name = "resolve-reference"
path = {json.dumps(str(HERE / 'resolve-reference.rs'))}
""")
    rust_env = env | {
        "RESOLVE_NODELIB_SOURCE": str(nodelib),
        "RESOLVE_NPM_SOURCE": str(npm),
        "CARGO_TARGET_DIR": str(work / "rust-target"),
    }
    for action in ("test", "build"):
        subprocess.run(["cargo", action, "-q", "--manifest-path", str(manifest)], env=rust_env, check=True)
    return work / "rust-target/debug/resolve-reference", re.findall(r'"([^"]+)"', builtins)


def fixtures(root):
    def write(path, data=""):
        file = root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(data if isinstance(data, bytes) else data.encode())

    write("project/package.json", r"""{
      "name": "self", "type": "module", "exports": "./src/index.js",
      "imports": {
        "#dep": "dual", "#dep/*": "dual/features/*", "#x": "./src/index.js",
        "#typed": {"types": "./src/type-only.d.ts", "node": "./src/runtime.ts", "default": "./src/index.js"},
        "#path/*": "./src/*", "#path/*.js": "./src/suffix/*.js", "#path/nested/*": "./src/nested/*",
        "#path/exact.js": "./src/index.js", "#blocked": null, "#bad": "../outside.js",
        "#absent": "no-dependency", "#array": [null, "../outside.js", "./src/index.js"],
        "#require": {"require": "./src/one.cjs", "module-sync": "./src/index.js"},
        "#nul": "./src/index.js\u0000suffix"
      }
    }""")
    write("project/node_modules/dual/package.json", r"""{
      "type": "commonjs", "exports": {
        ".": {"types": "./types.d.ts", "node": {"import": "./entry.mjs", "require": "./entry.cjs"}, "default": "./default.js"},
        "./order": {"default": "./default.js", "import": "./entry.mjs"},
        "./addons": {"node-addons": "./entry.cjs", "node": "./default.js"},
        "./sync": {"module-sync": "./entry.mjs", "require": "./entry.cjs"},
        "./features/*": "./wide/*", "./features/*.js": "./suffix/*.js", "./features/nested/*": "./nested/*",
        "./features/exact.js": "./default.js", "./features/private/*": null,
        "./multi/*": "./copies/*/*.js", "./invalid**": "./default.js", "./invalid*": "./wide/*",
        "./unicode/\u00e9": "./caf\u00e9.js", "./unicode/\ud83d\ude00": "./\ud83d\ude00.js",
        "./unicode/\ud800": "./\ud800.js", "./unicode/*": "./wide/*",
        "./unknown-escape": "./\é.js",
        "./duplicate": "./default.js", "./duplicate": "./entry.mjs",
        "./dupcond": {"import": "./default.js", "import": "./entry.mjs"},
        "./empty": [], "./no-condition": {"types": "./types.d.ts"},
        "./fallback": ["bad", "./not-present.js", null, 2, true, {}, "./default.js"],
        "./last-error": ["bad", "./not-present.js", "./../outside.js", null],
        "./condition-error": {"node": "bad", "default": "./default.js"},
        "./blocked": {"node":{"default":null},"default":"./default.js"},
        "./empty-array": {"node":[],"default":"./default.js"},
        "./array-ok": [null,"./default.js"],
        "./unmatched": {"node":{"browser":"./browser.js"},"default":"./default.js"},
        "./condition-missing": {"node": "./missing.js", "default": "./default.js"},
        "./exact-no-probe": "./entry", "./directory": "./wide", "./out": "./../dual-extra/out.js",
        "./symlink": "./link.js", "./package.json": "./package.json",
        "./__proto__": "./default.js"
      }
    }""")
    for path in (
        "src/index.js", "src/one.cjs", "src/runtime.ts", "src/fallback-dir/index.tsx", "src/exists.ts",
        "src/exists.tsx", "src/varied.mts", "src/other.cts", "src/type-only.d.ts",
        "src/suffix/file.js", "src/nested/file.js", "src/directory/index.js", "src/data.json",
        "src/text.md", "src/addon.node", "src/ambig.js", "src/ambig.json", "src/.js",
        "src/main-dir/index.js", "src/main-dir/else.json",
        "node_modules/dual/entry.mjs", "node_modules/dual/entry.cjs", "node_modules/dual/default.js",
        "node_modules/dual/types.d.ts", "node_modules/dual/café.js", "node_modules/dual/😀.js",
        "node_modules/dual/�.js", "node_modules/dual/Ã�.js", "node_modules/dual/wide/é/file", "node_modules/dual/wide/$&",
        "node_modules/dual/wide/q", "node_modules/dual/wide/other", "node_modules/dual/suffix/file.js",
        "node_modules/dual/nested/file.js", "node_modules/dual/copies/$&/$&.js",
        "node_modules/dual-extra/out.js", "node_modules/dual/nested-app/source.js",
        "node_modules/old/lib/start/index.json", "node_modules/old/lib/feature.js",
        "node_modules/old/lib/folder/index.node", "node_modules/old/ignored.js",
        "node_modules/old/node_modules/dual/index.js", "node_modules/@scope/app/index.js",
        "node_modules/plain/index.json", "node_modules/no-exports/index.js",
        "node_modules/null-exports/index.js", "node_modules/bad-json/index.js",
        "node_modules/bad-utf8/index.js", "node_modules/bom/index.js", "node_modules/legacy-num/index.js",
        "node_modules/mixed/condition.js", "node_modules/mixed/sub.js",
        "node_modules/node_modules/skip/index.js", "node_modules/skip/index.js",
        "node_modules/old/node_modules/null-exports/child",
        "src/node_modules/real/index.js",
        "node_modules/empty-dir/child/readme",
    ):
        write("project/" + path)
    write("outside/loose.js")
    write("outside/.js")
    write("outside/type/common.js")
    write("outside/type/package.json", '{"type":"commonjs"}')
    write("outside/deep/child")
    write("outside/node_modules/real/index.js")
    write("project/src/scope/bad/file.js")
    write("project/src/scope/bad/package.json", '{"type":"module",}')
    write("project/src/scope/no-type/file.js")
    write("project/src/scope/no-type/package.json", '[]')
    write("project/src/main-dir/package.json", '{"main":"else"}')
    write("project/node_modules/.hidden/package.json", '{"exports":{"./tool":"./other.js"}}')
    write("project/node_modules/.hidden/other.js")
    write("project/node_modules/.hidden/tool.js")
    write("project/src/node_modules/.hidden/index.js")
    write("project/src/..hidden/tool.js")
    write("project/src/node_modules/..hidden/tool.js")
    write("project/node_modules/.dotfile.js")
    write("project/node_modules/old/package.json", '{"main":"lib/start","module":"./ignored.js"}')
    write("project/node_modules/no-exports/package.json", '{"main":"missing"}')
    write("project/node_modules/null-exports/package.json", '{"exports":null}')
    write("project/node_modules/bad-json/package.json", '{"exports":null,}')
    write("project/node_modules/bad-utf8/package.json", b'{"x":"\xff","exports":null}')
    write("project/node_modules/bom/package.json", '\ufeff\ufeff{"exports":"./index.js"}')
    write("project/node_modules/legacy-num/package.json", '{"x":+.1,"exports":"./index.js"}')
    write("project/node_modules/mixed/package.json", '{"1":"./sub.js","default":"./sub.js","exports":{"default":"./condition.js","./sub":"./sub.js"}}')
    (root / "project/node_modules/alias").symlink_to("dual", target_is_directory=True)
    (root / "project/node_modules/dual/link.js").symlink_to("../../src/index.js")
    (root / "project/src/symlink.ts").symlink_to("exists.ts")
    (root / "project/src/dead.js").symlink_to("missing.js")
    (root / "project/src/cycle.js").symlink_to("cycle.js")
    (root / "project/src/redirect").symlink_to("../../outside/deep", target_is_directory=True)


def cases(builtins):
    rows = []
    expected = {}

    def add(id, op, base="", spec="", mode="", want=None):
        rows.append((id, op, base, spec, mode))
        if want is not None:
            expected[id] = want

    def resolution(id, spec, want=None, *, source=SRC, kind="import"):
        add(id, "resolve", source, spec, kind, "ok\t" + want if want is not None else None)

    def rejected(id, spec, error, *, source=SRC, kind="import"):
        add(id, "resolve", source, spec, kind, "error\t" + error)

    def not_exported(spec, package=DUAL):
        return f'Package subpath \'./{spec}\' is not defined by "exports" in {package}/package.json'

    def not_found(spec, source=SRC):
        return f"Cannot find module '{spec}' imported from {source}"

    def directory(path):
        return f"Directory import '{path}' is not supported resolving ES modules imported from {SRC}"

    for kind, file in (("import", "entry.mjs"), ("require", "entry.cjs")):
        resolution("dual-" + kind, "dual", DUAL + "/" + file, kind=kind)
        resolution("imports-dep-" + kind, "#dep", DUAL + "/" + file, kind=kind)
    for id, spec, dest in (
        ("exports-default-order", "dual/order", "default.js"),
        ("exports-addon-condition", "dual/addons", "entry.cjs"),
        ("exports-sync-condition", "dual/sync", "entry.mjs"),
        ("exports-prefix-precedence", "dual/features/nested/file.js", "nested/file.js"),
        ("exports-suffix-precedence", "dual/features/file.js", "suffix/file.js"),
        ("exports-exact-precedence", "dual/features/exact.js", "default.js"),
        ("exports-wide", "dual/features/other", "wide/other"),
        ("exports-wildcard-dollar", "dual/features/$&", "wide/$&"),
        ("exports-repeated-wildcard", "dual/multi/$&", "copies/$&/$&.js"),
        ("exports-multi-star-key-ignored", "dual/invalidq", "wide/q"),
        ("exports-unicode-key", "dual/unicode/é", "café.js"),
        ("exports-surrogate-pair", "dual/unicode/😀", "😀.js"),
        ("exports-unpaired-surrogate", "dual/unicode/�", "�.js"),
        ("exports-unknown-escape", "dual/unknown-escape", "Ã�.js"),
        ("exports-unicode-wildcard", "dual/unicode/é/file", "wide/é/file"),
        ("exports-duplicate-subpath", "dual/duplicate", "default.js"),
        ("exports-duplicate-condition", "dual/dupcond", "default.js"),
        ("exports-array", "dual/array-ok", "default.js"),
        ("exports-condition-fallthrough", "dual/unmatched", "default.js"),
        ("exports-metadata", "dual/package.json", "package.json"),
        ("exports-proto-key", "dual/__proto__", "default.js"),
        ("imports-dep-pattern", "#dep/file.js", "suffix/file.js"),
        ("symlink-install", "alias", "entry.mjs"),
    ):
        resolution(id, spec, DUAL + "/" + dest)
    resolution("module-sync-before-require", "dual/sync", DUAL + "/entry.mjs", kind="require")
    resolution("symlink-target", "dual/symlink", SRC + "/index.js")
    for suffix in ("features/private/x", "features/", "exact-no-probe", "directory", "empty", "no-condition", "hidden"):
        rejected("exports-" + suffix, "dual/" + suffix, not_exported(suffix), kind="require")
    for suffix in ("blocked", "empty-array", "condition-missing", "fallback", "last-error"):
        rejected("selected-" + suffix, "dual/" + suffix, not_exported(suffix))
    for id, target in (("condition-error", "bad"), ("out", "./../dual-extra/out.js")):
        rejected(id, "dual/" + id, f'Invalid "exports" target "{target}" in {DUAL}/package.json')

    for id, spec, path in (
        ("import-ts", "#typed", "/runtime.ts"),
        ("import-exact", "#path/exact.js", "/index.js"),
        ("import-suffix", "#path/file.js", "/suffix/file.js"),
        ("import-prefix", "#path/nested/file.js", "/nested/file.js"),
        ("import-root", "#x", "/index.js"),
        ("import-array", "#array", "/index.js"),
        ("import-sync", "#require", "/index.js"),
        ("self", "self", "/index.js"),
    ):
        resolution(id, spec, SRC + path)
    resolution("require-condition", "#require", SRC + "/one.cjs", kind="require")
    for spec in ("#blocked", "#absent", "#missing", "#path/", "#nul"):
        rejected(f"missing-{spec}", spec, f'Package import specifier "{spec}" is not defined in package {PROJECT}/package.json')
    rejected("bad-import-target", "#bad", f'Invalid "exports" target "../outside.js" in {PROJECT}/package.json')
    rejected("no-scope", "#missing", 'Package import specifier "#missing" is not defined imported from $ROOT/outside', source="$ROOT/outside")
    rejected("bad-nearest-scope", "#x", f'Package import specifier "#x" is not defined imported from {SRC}/scope/bad', source=SRC + "/scope/bad")
    rejected("nonobject-nearest-scope", "#x", f'Package import specifier "#x" is not defined in package {SRC}/scope/no-type/package.json', source=SRC + "/scope/no-type")

    for id, spec, result, kind in (
        ("legacy-esm", "old", DEPS + "/old/lib/start/index.json", "import"),
        ("legacy-cjs", "old", DEPS + "/old/lib/start/index.json", "require"),
        ("legacy-subpath-exact", "old/lib/feature.js", DEPS + "/old/lib/feature.js", "import"),
        ("legacy-subpath-probe", "old/lib/feature", DEPS + "/old/lib/feature.js", "require"),
        ("legacy-index-addon", "old/lib/folder", DEPS + "/old/lib/folder/index.node", "require"),
        ("legacy-index-fallback", "no-exports", DEPS + "/no-exports/index.js", "require"),
        ("legacy-no-metadata", "plain", DEPS + "/plain/index.json", "import"),
        ("legacy-malformed-metadata", "bad-json", DEPS + "/bad-json/index.js", "import"),
        ("legacy-invalid-utf8", "bad-utf8", DEPS + "/bad-utf8/index.js", "import"),
        ("legacy-bom", "bom", DEPS + "/bom/index.js", "import"),
        ("legacy-num", "legacy-num", DEPS + "/legacy-num/index.js", "require"),
        ("null-exports", "null-exports", DEPS + "/null-exports/index.js", "import"),
        ("scoped", "@scope/app", DEPS + "/@scope/app/index.js", "import"),
        ("cjs-dir-main", "./main-dir", SRC + "/main-dir/else.json", "require"),
        ("cjs-dir-index", "./directory", SRC + "/directory/index.js", "require"),
        ("cjs-probe-order", "./ambig", SRC + "/ambig.js", "require"),
        ("cjs-json", "./data", SRC + "/data.json", "require"),
        ("cjs-addon", "./addon", SRC + "/addon.node", "require"),
        ("esm-exact", "./index.js", SRC + "/index.js", "import"),
        ("esm-absolute", SRC + "/index.js", SRC + "/index.js", "import"),
        ("esm-dot-segments", "./dummy/.././index.js", SRC + "/index.js", "import"),
        ("esm-parent", "../src//index.js", SRC + "/index.js", "import"),
    ):
        resolution(id, spec, result, kind=kind)
    resolution("nested-install", "dual", DEPS + "/old/node_modules/dual/index.js", source=DEPS + "/old/lib")
    resolution("skip-node-modules", "skip", DEPS + "/skip/index.js", source=DEPS)
    resolution("realpath-raw-symlink", "real", "$ROOT/outside/node_modules/real/index.js", source=SRC + "/redirect/..")
    rejected("nested-install-shadow", "null-exports", not_found("null-exports", DEPS + "/old/lib"), source=DEPS + "/old/lib")
    resolution("relative-dir", "./index.js", SRC + "/index.js", source="project/src")
    resolution("empty-dir", "./project/src/index.js", SRC + "/index.js", source="")
    for spec in ("./index", "old/lib/feature", "empty-dir", "./dead.js", "./cycle.js", "./index.js\0junk", "no-dependency"):
        rejected("unresolved-" + spec, spec, not_found(spec))
    for spec, path in (("./directory", SRC + "/directory"), ("./index.js/", SRC + "/index.js"),
                       ("./does-not-exist/", SRC + "/does-not-exist"), ("old/lib/folder", DEPS + "/old/lib/folder")):
        rejected("directory-" + spec, spec, directory(path))
    resolution("double-dot-name", "..hidden/tool", SRC + "/..hidden/tool.js", kind="require")
    resolution("dot-file", ".dotfile", DEPS + "/.dotfile.js", kind="require")
    resolution("dot-root", ".hidden", SRC + "/node_modules/.hidden/index.js", kind="require")
    resolution("dot-ancestor", ".hidden/tool", DEPS + "/.hidden/tool.js", kind="require")
    rejected("dot-missing", ".hidden/missing", not_found(".hidden/missing"), kind="require")
    for spec in ("", "@scope", "bad%name", r"bad\name", ".bad", ".hidden/tool"):
        rejected("invalid-" + spec, spec, f"Invalid module specifier '{spec}' imported from {SRC}")
    rejected("mixed-keys", "mixed", f"""Invalid package config {DEPS}/mixed/package.json. "exports" cannot contain some keys starting with '.' and some not. The exports object must either be an object of package subpath keys or an object of main entry condition name keys only.""")

    for path, syntax, want in (
        (SRC + "/index.js", "cjs", "esm\t0"), (DUAL + "/default.js", "esm", "cjs\t0"),
        (DUAL + "/entry.mjs", "", "esm\t0"), (DUAL + "/entry.cjs", "esm", "cjs\t0"),
        (SRC + "/data.json", "esm", "json\t0"), (SRC + "/runtime.ts", "esm", "other\t0"),
        ("$ROOT/outside/.js", "esm", "other\t0"), ("$ROOT/outside/loose.js", "esm", "esm\t1"),
        ("$ROOT/outside/loose.js", "cjs", "cjs\t1"), (SRC + "/scope/bad/file.js", "cjs", "cjs\t1"),
        (SRC + "/scope/no-type/file.js", "cjs", "cjs\t1"), (SRC + "/index.js/.", "cjs", "esm\t0"),
    ):
        add(f"format-{len(rows)}", "format", path, mode=syntax, want=want)

    for spec, missing_file, missing_package, cjs in (
        ("./index", SRC + "/index", None, False),
        ("./does-not-exist", SRC + "/does-not-exist", None, True),
        ("./does-not-exist/", None, None, True),
        ("./directory", None, None, False),
        ("./data.json", None, None, False),
        ("old/lib/feature", DEPS + "/old/lib/feature", None, False),
        ("old/missing", DEPS + "/old/missing", None, True),
        ("old", None, None, False),
        (".hidden/tool", None, None, False),
        (".hidden/missing", None, None, True),
        ("dual/hidden", None, None, False),
        ("null-exports/index.js", None, None, False),
        ("self/hidden", None, None, False),
        ("#missing", None, None, False),
        ("@scope/not-installed/optional", None, "@scope/not-installed", True),
        ("@invalid", None, None, False),
    ):
        add("missing-file-" + spec, "missing-file", SRC, spec, want="some\t" + missing_file if missing_file else "none")
        add("missing-package-" + spec, "missing-package", SRC, spec, want="some\t" + missing_package if missing_package else "none")
        add("missing-require-" + spec, "missing-require", SRC, spec, want=str(cjs).lower())

    for spec, expected_value in (
        ("fs", "none"), ("node:unknown", "none"), ("dual/hidden", "none"), ("old/missing", "file\t" + DEPS + "/old/missing"),
        ("./missing", "file\t" + SRC + "/missing"), ("@scope/gone", "package\t@scope/gone"),
    ):
        add("dyn-" + spec, "dyn-missing", SRC + "/entry.ts", spec, want=expected_value)
    for id, from_file, spec, take in (
        ("ts-bare", "entry.ts", "dual", True), ("js-relative", "entry.js", "./unknown.ts", True),
        ("ts-relative", "entry.ts", "./exists.ts", False), ("hash", "entry.ts", "#typed", True),
        ("builtin", "entry.js", "fs/promises", False), ("unknown-node", "entry.js", "node:unknown", True),
        ("bare-sqlite", "entry.ts", "sqlite", True), ("node-sqlite", "entry.ts", "node:sqlite", False),
        ("existing-js", "entry.ts", "./index.js", True), ("missing-js", "entry.ts", "./missing.js", False),
        ("absolute-js", "entry.ts", SRC + "/index.js", True), ("json", "entry.ts", "./unknown.json", True),
        ("md", "entry.ts", "./unknown.md", True), ("txt", "entry.ts", "./unknown.txt", True),
        ("unknown-ext", "entry.ts", "./unknown.csv", False),
    ):
        add("handles-" + id, "handles", SRC + "/" + from_file, spec, want=str(take).lower())

    for spec, path in (
        ("./exists.js", "exists.ts"), ("./exists.ts", "exists.ts"), ("./exists", "exists.ts"),
        ("./varied.mjs", "varied.mts"), ("./other.cjs", "other.cts"),
        ("./fallback-dir", "fallback-dir/index.tsx"), ("./fallback-dir.js", None),
        ("./type-only.d.ts", None), ("./type-only", None), ("./symlink.ts", "exists.ts"),
    ):
        add("ts-relative-" + spec, "ts-relative", SRC, spec, want="some\t" + SRC + "/" + path if path else "none")

    for name in ("app.js", "app.mjs", "app.cjs", "app.jsx", "app.ts", "app.d.ts", "app.mts",
                 "app.d.mts", "app.cts", "app.d.cts", "app.tsx", "APP.JS", "app.txt", "app.md", "app.json", ""):
        add("names-" + name, "names", name)
    for name in builtins:
        add("builtin-node:" + name, "builtin", spec="node:" + name, want="some\t" + name)
        want = "none" if name in {"test", "test/reporters", "sqlite", "sea"} else "some\t" + name
        add("builtin-" + name, "builtin", spec=name, want=want)
    add("builtin-unknown", "builtin", spec="node:unknown", want="none")
    add("require-key", "require-key", spec="dual", want="\0require\0dual")
    for spec in (".", "..", "./", "../", "/", "///a", ".bare", "bare", "file:///a", r".\a", ""):
        add("path-spec-" + spec, "path-spec", spec=spec)
    for path in ("", ".", "..", "./.", "../a", "a", "a/.", "a//./.", "a/../", "a/.././b", "./a/b",
                 "./a//./b", "a//b//", "///", "///a/b", "/../../", "/./x/..", "//x//../a"):
        add("normalize-" + path, "normalize", path)
        add("parent-" + path, "parent", path)

    for i, (base, spec, kind, fresh, result) in enumerate((
        (SRC, "./index.js", "import", 1, "ok\t" + SRC + "/index.js"),
        (SRC, "./index.js", "import", 0, "ok\t" + SRC + "/index.js"),
        (SRC, "./index.js", "require", 1, "ok\t" + SRC + "/index.js"),
        (SRC, "./unknown", "import", 1, "error\t" + not_found("./unknown")),
        (SRC, "./unknown", "import", 0, "error\t" + not_found("./unknown")),
        (PROJECT, "./index.js", "import", 1, "error\t" + not_found("./index.js", PROJECT)),
    )):
        add(f"cached-{i}", "cached", base, spec, kind, f"{fresh}\t{result}")

    repo_case = "$REPO/tests/v2/v2_node_108_meta_resolve_pkg"
    repo_deps = repo_case + "/node_modules"
    for kind, file in (("import", "esm.js"), ("require", "cjs.js")):
        resolution("repo-dual-" + kind, "dualpkg", repo_deps + "/dualpkg/" + file, source=repo_case, kind=kind)
        resolution("repo-sub-" + kind, "dualpkg/sub", repo_deps + "/dualpkg/sub.js", source=repo_case, kind=kind)
        resolution("repo-scope-" + kind, "@scope/scoped", repo_deps + "/@scope/scoped/index.js", source=repo_case, kind=kind)
        rejected("repo-private-" + kind, "dualpkg/private", not_exported("private", repo_deps + "/dualpkg"), source=repo_case, kind=kind)
    npm_case = "$REPO/tests/cases-npm"
    npm_deps = npm_case + "/node_modules"
    for kind, folder in (("import", "libesm"), ("require", "libcjs")):
        resolution("repo-diff-" + kind, "diff", f"{npm_deps}/diff/{folder}/index.js", source=npm_case, kind=kind)
        resolution("repo-diff-pattern-" + kind, "diff/lib/diff/word.js", f"{npm_deps}/diff/{folder}/diff/word.js", source=npm_case, kind=kind)
    resolution("repo-micromark", "micromark-util-resolve-all", npm_deps + "/micromark-util-resolve-all/index.js", source=npm_case, kind="require")
    return rows, expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tsn", default=os.environ.get("TSN_BIN", REPO / "target/release/tsn"), type=Path)
    parser.add_argument("--node", default="node", help="path to Node.js 24")
    args = parser.parse_args()
    tsn = args.tsn.resolve(strict=True)
    node_path = shutil.which(args.node)
    if node_path is None:
        parser.error(f"Cannot find Node executable {args.node!r}")
    node = Path(node_path).resolve()
    node_version = subprocess.check_output([node, "--version"], text=True).strip()
    if not node_version.startswith("v24."):
        parser.error(f"Node 24 is required (found {node_version})")
    target = REPO / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="resolve-diff-", dir=target) as tmp:
        work = Path(tmp)
        root = work / "fs"
        fixtures(root)
        env = os.environ | {
            "TSN_HOME": os.environ.get("TSN_HOME", str(Path.home() / ".tsn")),
            "TSN_LIB": os.environ.get("TSN_LIB", str(REPO / "lib")),
            "TSN_CACHE_DIR": str(work / "tsn-cache"),
            "TSN_NO_TELEMETRY": "1",
        }
        reference, builtins = build_reference(work, env)
        rows, expected = cases(builtins)
        request = work / "cases.tsv"
        request.write_text("\n".join("\t".join(row) for row in rows) + "\n", encoding="utf-8")
        argv = [str(request), str(root), str(REPO)]

        def run(command, run_env=env):
            proc = subprocess.run([*command, *argv], cwd=root, env=run_env, capture_output=True, check=True)
            if proc.stderr:
                raise SystemExit(f"{command[0]} wrote unexpected stderr: {proc.stderr!r}")
            return proc.stdout

        rust_output = run([reference])
        actual = dict(line.split("\t", 1) for line in rust_output.decode().splitlines())
        if len(actual) != len(rows):
            raise SystemExit(f"Rust returned {len(actual)} result rows for {len(rows)} cases")
        for id, want in expected.items():
            value = want.replace("$ROOT", str(root)).replace("$REPO", str(REPO))
            if actual[id] != value:
                raise SystemExit(f"{id}: Rust expected {value!r}, got {actual[id]!r}")

        runner = HERE / "resolve-runner.ts"
        native = work / "resolve-native"
        commands = ((node_version, [node, runner], env), ("tsn-native", [native], env | {"PATH": ""}))
        for label, command, run_env in commands:
            if label == "tsn-native":
                subprocess.run([tsn, "build", runner, "-o", native], cwd=REPO, env=env, check=True)
            try:
                output = run(command, run_env)
            except subprocess.CalledProcessError as error:
                raise SystemExit(f"{label} exited {error.returncode}: {error.stderr!r}\n{error.stdout!r}") from error
            if rust_output != output:
                diff = difflib.unified_diff(
                    rust_output.decode().splitlines(), output.decode().splitlines(),
                    fromfile="Rust", tofile=label, lineterm="",
                )
                raise SystemExit("\n".join(diff) or f"{label} bytes differ from Rust")
            print(f"{label}: {len(rows)} cases match Rust byte-for-byte")
        print(f"Rust: {len(expected)} explicit expected outcomes checked")


if __name__ == "__main__":
    main()
