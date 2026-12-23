#!/usr/bin/env python3
"""Check .cts export assignments against a small namespace model and tsc 5.9.3 + Node 24."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


# Only the module.exports assignment emitted by tsc. No extra exports.foo writes.
CASES = {
    'object': ('const x = {a: 42}; export = x;', 42),
    'fields': ('const x = {a: 42, default: 7, "module.exports": 8}; export = x;', 42),
    'array': ('const x = [42]; export = x;', 42),
    'number': ('const x = 42; export = x;', 42),
    'string': ('const x = "str"; export = x;', 'str'),
    'literal': ('export = {a: 42};', 42),
    'callable': ('function f(i: number) { return i + 40; } export = f;', 42),
    'rebind': ("""
function replace(): number { x = {a: 99, replace}; return x.a; }
let x = {a: 42, replace};
export = x;
x = {a: 13, replace};
""", 13),
    'esm': ('let x = {a: 42}; export default x; x = {a: 13};', 42),
}

CHECK = """
function check(name: string, ns: any, dyn: any, value: any) {
  const d = dyn.default;
  const marker = dyn["module.exports"];
  const item = typeof d === "function" ? d(2) : Array.isArray(d) ? d[0] :
    d && typeof d === "object" ? d.a : d;
  const row: any[] = [name, Object.keys(ns).sort(), ns === dyn, ns !== value,
    Object.is(ns.default, value), Object.is(marker, value), item];
  if (name === "fields") row.push(value.default, value["module.exports"]);
  if (name === "object") {
    value.a = 100;
    row.push(ns.default?.a, marker?.a);
  }
  console.log(JSON.stringify(row));
}
"""


def generate(root):
    imports, calls, expected = [], [], []
    for i, (name, (body, item)) in enumerate(CASES.items()):
        cjs = name != 'esm'
        file = name + ('.cts' if cjs else '.mts')
        (root / file).write_text(body + '\n')
        spec = f'"./{file}"'
        imports.append(f'import x{i} from {spec};')
        # TS2497 forbids a static namespace import in these two cases.
        decl = f'const ns{i} = await import({spec});' if name in ('literal', 'callable') else None
        if decl:
            calls.append(decl)
        else:
            imports.append(f'import * as ns{i} from {spec};')
        calls.append(f'check("{name}", ns{i}, await import({spec}), x{i});')
        keys = ['default', 'module.exports'] if cjs else ['default']
        extra = {'fields': [7, 8], 'object': [100, 100]}.get(name, [])
        expected.append([name, keys, True, True, True, cjs, item, *extra])
        if name == 'rebind':
            # Read the import again after changing the local variable in the exporter.
            calls.append(f'''const before = x{i};
const changed = before.replace();
console.log(JSON.stringify(["after", changed, before === x{i}, x{i}.a,
  Object.is(before, (ns{i} as any).default)]));''')
            expected.append(['after', 99, True, 13, True])
    (root / 'main.mts').write_text('\n'.join(imports + [CHECK] + calls) + '\n')
    # A .cts caller's static namespace import is emitted via require.
    # Its named property is visible even though the ESM wrapper omits it.
    (root / 'caller.cts').write_text('''import * as n from "./object.cts";
console.log(JSON.stringify(["caller", n.a]));
''')
    return expected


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
            '--rewriteRelativeImportExtensions', *opts, '--outDir', 'out', 'main.mts', 'caller.cts')
        check(root, expected, node, 'out/main.mjs')
        caller = [['caller', 42]]
        check(root, caller, node, 'out/caller.cjs')
        backend = 'C' if args.backend == 'c' else 'forge'
        for entry, name, rows in [('main.mts', 'main', expected), ('caller.cts', 'caller', caller)]:
            result = run(root, tsn, 'build', '--no-cache', '-v', '--backend', args.backend, entry, '-o', name)
            links = [s for s in result.stderr.splitlines() if s.startswith('tsn: linking ')]
            if links != [f'tsn: linking ({backend} backend)']:
                raise SystemExit(f'Expected a fresh {backend} link, got {links}')
            check(root, rows, root / name)
        print(f'{args.backend}: {len(CASES)} modules, delayed rebinding and .cts caller match Node 24 and the model')


if __name__ == '__main__':
    main()
