#!/usr/bin/env python3
"""Check selected ECMAScript builtins against Node v24.22.2.

    python3 tools/fv/check_builtin_api.py /path/to/tsn

Node enumerates string-keyed data properties on selected globals and
prototypes. Both runtimes then evaluate the same direct JS reads. The
runtime baseline (also consumed by the compiler) allows only undefined
values. A different typeof, including a non-function method, always fails.
Separately, tsn check must accept the corresponding TS property reads
except for the exact diagnostics in builtin-api/declarations.txt.

This does not test signatures, actual calls, constant values, property
ownership, accessors or symbol keys. In particular a stub can have typeof
"function". Keep behavior tests alongside the implementation.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
DATA = HERE / 'builtin-api'
GAPS = HERE.parents[1] / 'src/diag/builtin_gaps.txt'


def javascript(paths):
    # Bound function size to keep native compilation quick. Guard unknown
    # globals so one absent constructor does not abort the remaining reads.
    lines = []
    for i in range(0, len(paths), 20):
        lines.append(f'function probe{i}() {{')
        for path in paths[i:i + 20]:
            root = path.split('.')[0]
            lines.append(f'  console.log("{path}", typeof {root} === "undefined" '
                         f'? "undefined" : typeof {path});')
        lines.append(f'}}\nprobe{i}();')
    return '\n'.join(lines) + '\n'


def types(paths, output):
    rows = [line.split() for line in output.splitlines()]
    if any(len(row) != 2 for row in rows) or [row[0] for row in rows] != paths:
        raise SystemExit('Incomplete, malformed or reordered builtin results')
    return dict(rows)


def declarations(compiler, root, paths):
    (root / 'reads.ts').write_text(''.join(f'void {p};\n' for p in paths))
    cmd = [compiler, 'check', '--format', 'json', '--max-errors', str(len(paths)), 'reads.ts']
    result = subprocess.run(cmd, cwd=root, text=True, stdout=subprocess.PIPE, timeout=60)
    if result.returncode not in (0, 1):
        result.check_returncode()
    report = json.loads(result.stdout)
    errors = [d for d in report['diagnostics'] if d['severity'] == 'error']
    if (report['omitted'] or len(errors) != report['errors']
            or bool(errors) != bool(result.returncode)):
        raise SystemExit('Incomplete tsn check diagnostics')
    gaps = []
    for d in errors:
        if Path(d['file']).name != 'reads.ts' or not 1 <= d['line'] <= len(paths):
            raise SystemExit(d['message'])
        gaps.append(f"{paths[d['line'] - 1]} {d['code']}")
    return sorted(gaps)


def compare(label, baseline, actual):
    expected = baseline.read_text().splitlines()
    if sorted(set(expected)) != expected:
        raise SystemExit(f'Expected unique sorted lines in {baseline}')
    for gap in sorted(set(actual) - set(expected)):
        print(f'New {label} gap: {gap}')
    for gap in sorted(set(expected) - set(actual)):
        print(f'Stale {label} gap: {gap}')
    return expected == actual


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path)
    parser.add_argument('--backend', choices=['forge', 'c'], default='forge')
    args = parser.parse_args()
    compiler = args.compiler.resolve()
    os.environ['TSN_NO_TELEMETRY'] = '1'
    os.environ.pop('TSN_NO_TYPECHECK', None)
    if subprocess.check_output(['node', '-v'], text=True).strip() != 'v24.22.2':
        raise SystemExit('Expected Node v24.22.2')
    paths = json.loads(subprocess.check_output(['node', DATA / 'inventory.cjs']))
    if paths != sorted(set(paths)) or 'RegExp.escape' not in paths:
        raise SystemExit('Invalid builtin inventory')

    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        (root / 'probe.js').write_text(javascript(paths))
        node = types(paths, subprocess.check_output(
            ['node', 'probe.js'], cwd=root, text=True, timeout=30))
        cmd = [compiler, 'run', '--backend', args.backend, '--no-cache', 'probe.js']
        native = types(paths, subprocess.check_output(cmd, cwd=root, text=True, timeout=120))
        diagnostics = declarations(compiler, root, paths)

    missing = []
    ok = True
    for path in paths:
        if node[path] == 'undefined':
            raise SystemExit(f'Unexpected undefined in Node: {path}')
        if native[path] == 'undefined':
            missing.append(path)
        elif native[path] != node[path]:
            print(f'{path}: expected {node[path]}, got {native[path]}')
            ok = False
    ok &= compare('runtime', GAPS, missing)
    ok &= compare('declaration', DATA / 'declarations.txt', diagnostics)
    print(f'{args.backend}: {len(paths)} reads, {len(missing)} undefined, '
          f'{len(diagnostics)} declaration errors')
    if not ok:
        raise SystemExit(1)


if __name__ == '__main__':
    main()
