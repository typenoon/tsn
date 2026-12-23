#!/usr/bin/env python3
"""Check static imports in a .cts caller against a value model and tsc 5.9.3 + Node 24."""
import argparse
import itertools
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


# Each module exports a single object. current() exposes the local variable
# so the caller can distinguish mutation from rebinding after module evaluation.
MODULE = """
function who(this: any): any { return this; }
function make(a: number) {
  return { MARKER a, default: 7, who, current, reset };
}
let box = make(1);
function current(): any { return box; }
function reset(): void { box = make(99); }
export = box;
box = make(42);
"""


def forwarding_paths(root, imports, calls, expected):
    # Every unmarked star adds one layer of .default. A default import
    # preserves depth. On a marked value with a self default both are identity.
    calls.append("""function path(label: string, value: any, star: any, original: any) {
  let depth = 0, current = value;
  while (current && current !== original && depth < 4) {
    current = current.default;
    depth++;
  }
  const x = value.a, y = star.a;
  original.a = 57;
  console.log(JSON.stringify([label, depth, value === star, value === original,
    star.default === value, x, y, value.a, star.a]));
  original.a = 42;
}""")
    for marked in (False, True):
        start = 'self' if marked else 'raw'
        marker = 'true' if marked else 'false'
        (root / f'{start}.cts').write_text(f"""
const box = {{ a: 42, __esModule: {marker}, default: 7 as any }};
if (box.__esModule) box.default = box;
export = box;
""")
        for size in range(4):
            for steps in itertools.product('DS', repeat=size):
                name = start + ''.join(steps)
                if steps:
                    binding = '* as v' if steps[-1] == 'S' else 'v'
                    (root / f'{name}.cts').write_text(
                        f'import {binding} from "./{name[:-1]}.cts";\nconst output = v;\nexport = output;\n')
                imports.append(f'import value{name} from "./{name}.cts";')
                imports.append(f'import * as star{name} from "./{name}.cts";')
                calls.append(f'path("{name}", value{name}, star{name}, value{start});')
                depth = 0 if marked else steps.count('S')
                expected.append([name, depth, marked, depth == 0, True, 42, 42, 57, 57])


def generate(root):
    # A local declaration with export= can describe a different runtime file.
    (root / 'package.json').write_text(json.dumps({
        'imports': {'#box': {'types': './types.cts', 'default': './real.cjs'}}
    }))
    (root / 'types.cts').write_text('const obj = {a: 42}; export = obj;\n')
    (root / 'real.cjs').write_text('module.exports = {a: 77};\n')
    # A function can reach the binding before its import has run.
    before = ["""function observe(read: () => any): string {
  try { read(); return "read"; }
  catch (e) { return (e as Error).name; }
}"""]
    early, imports, calls, expected = [], [], [], []
    for name, marked in [('plain', False), ('marked', True)]:
        path = f'{name}.cts'
        marker = '__esModule: true,' if marked else ''
        (root / path).write_text(MODULE.replace('MARKER', marker))
        before.append(f'''console.log(JSON.stringify(["{name}.early",
  observe(() => {name}First), observe(() => {name}Default),
  observe(() => {name}Read), observe(() => {name}Other)]));''')
        early.append([name + '.early'] + ['ReferenceError'] * 4)
        imports.append(f'''import {name}Default from "./{path}";
import * as {name}First from "./{path}";
import * as {name}Second from "./{path}";
import {{a as {name}Read, who as {name}Who}} from "./{path}";
import {name}Mixed, {{a as {name}Other}} from "./{path}";''')
        calls.append(f'''{{
  const left: any = {name}First;
  const right: any = {name}Second;
  const raw = left.current();
  const firstDefault: any = {name}Default;
  console.log(JSON.stringify(["{name}.identity", left === right, left === raw,
    firstDefault === raw, firstDefault === left.default, firstDefault === {name}Mixed,
    raw.default, {name}Read, {name}Other]));
  console.log(JSON.stringify(["{name}.receiver", {name}First.who() === left,
    {name}Second.who() === right, {name}Who() === undefined]));
  raw.a = 57;
  raw.default = 8;
  raw.extra = 63;
  console.log(JSON.stringify(["{name}.write", left.a, right.a, {name}Read, {name}Other,
    Object.hasOwn(left, "extra"), raw.extra,
    left.default === raw ? left.default.a : left.default,
    firstDefault === {name}Default, left.default === {name}Default, left.default === {name}Mixed]));
  raw.reset();
  console.log(JSON.stringify(["{name}.rebind", raw.current().a, left.a, {name}Read, {name}Other,
    left.default === {name}Default, {name}Default === {name}Mixed]));
}}''')
        # A marked value is used directly. Otherwise each star captures the
        # original property names and reads their values through the object.
        # Its reserved default key always points at the original object.
        expected.extend([
            [name + '.identity', marked, marked, not marked, True, True, 7, 42, 42],
            [name + '.receiver', True, True, True],
            [name + '.write', 57, 57, 57, 57, marked, 63, 8 if marked else 57,
             not marked, True, True],
            [name + '.rebind', 99, 57, 57, 57, True, True],
        ])
    imports.append('import actual from "#box";')
    calls.append('console.log(JSON.stringify(["route", actual.a]));')
    expected.append(['route', 77])
    forwarding_paths(root, imports, calls, expected)
    (root / 'main.cts').write_text('\n'.join(before + imports + calls) + '\n')
    return early + expected


def run(root, *cmd):
    p = subprocess.run(cmd, cwd=root, capture_output=True, text=True, timeout=180)
    if p.returncode:
        raise SystemExit(f'{cmd[0]} exited {p.returncode}\n' + (p.stdout + p.stderr)[-1600:])
    return p


def check(root, expected, *cmd):
    rows = run(root, *cmd).stdout.splitlines()
    if len(rows) != len(expected):
        raise SystemExit(f'{cmd[0]} emitted {len(rows)} rows, expected {len(expected)}')
    for line, want in zip(rows, expected):
        if line != json.dumps(want, separators=(',', ':')):
            raise SystemExit(f'{cmd[0]} {want[0]} expected {want!r}, got {line[:400]}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', nargs='?', default=os.getenv('TSN', 'tsn'))
    parser.add_argument('--node', default=os.getenv('NODE', 'node'))
    parser.add_argument('--tsc', default=os.getenv('TSC', 'tsc'))
    parser.add_argument('--backend', choices=['forge', 'c'], default='forge')
    args = parser.parse_args()

    def tool(name):
        path = shutil.which(name)
        if not path:
            parser.error(f'Cannot locate {name}')
        return Path(path).absolute()
    node, tsc, tsn = map(tool, [args.node, args.tsc, args.compiler])
    roots = os.getenv('TSN_TYPE_ROOTS')
    if not roots and os.getenv('TSN_TYPES_NODE'):
        roots = Path(os.environ['TSN_TYPES_NODE']).parent
    opts = ['--typeRoots', str(Path(roots).resolve()), '--types', 'node'] if roots else []
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        expected = generate(root)
        if not run(root, node, '-v').stdout.startswith('v24.') or run(root, tsc, '-v').stdout.strip() != 'Version 5.9.3':
            parser.error('Expected Node 24 and TypeScript 5.9.3')
        run(root, tsc, '--strict', '--module', 'nodenext', '--target', 'esnext', '--skipLibCheck',
            '--rewriteRelativeImportExtensions', *opts, '--rootDir', '.', '--outDir', 'out', 'main.cts')
        check(root, expected, node, 'out/main.cjs')
        result = run(root, tsn, 'build', '--no-cache', '-v', '--backend', args.backend,
                     'main.cts', '-o', 'main')
        links = [s for s in result.stderr.splitlines() if s.startswith('tsn: linking ')]
        backend = 'C' if args.backend == 'c' else 'forge'
        if links != [f'tsn: linking ({backend} backend)']:
            raise SystemExit(f'Expected a fresh {backend} link, got {links}')
        check(root, expected, root / 'main')
        print(f'{args.backend}: {len(expected)} .cts caller observations match Node 24 and the model')


if __name__ == '__main__':
    main()
