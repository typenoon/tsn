#!/usr/bin/env python3
"""Check module reads before, during and after a cyclic graph initializes.

    python3 tools/fv/check_module_reads.py /path/to/tsn --backend forge

Requires Node 24. Each edge captures a value (S), exports a live import (L),
or directly re-exports (R). Source writes get unique labels. A snapshot gets
the label of its input when evaluated. Reading a pending snapshot must throw.
"""
import argparse
import itertools
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


DEEP = 'S' + 'R' * 72


def diamond_reads():
    # Both star orders must resolve to the same three slots.
    yield 'merged', 'merged'
    for join in ('joinLR', 'joinRL'):
        for name, slot in [('live', ''), ('saved', DEEP), ('pick', 'merged')]:
            yield f'{join}_{name}', slot
            yield f'{join}.{name}', slot
            yield f'lookup({join}, "{name}")', slot


def expected(edges, leaves, extra=()):
    # Live edges never introduce a slot. The last S on a path owns the read.
    def read(path):
        return cells.get(path.rstrip('LR'), 'TDZ')

    def observe():
        return [read(p) for p in leaves] + [read('self'), read('view'), read('fn')] + [
            read(slot) for _, slot in extra]

    cells = {}
    yield observe()
    for i, path in enumerate(edges, 1):
        cells[''] = str(i)
        yield observe()
        if path.endswith('S'):
            cells[path] = read(path[:-1])
        yield observe()
    # Reading a namespace member and calling a closure both observe live x
    # once the corresponding default expression has been evaluated.
    cells['view'] = cells['fn'] = cells['']
    if extra:
        cells['merged'] = cells['']
    yield observe()
    cells['self'] = cells['']
    cells[''] = cells['view'] = cells['fn'] = str(len(edges) + 1)
    yield observe()


def diamonds(write, imports, code):
    write('bridge', 'export type K = number; export { x as K } from "./source.mts";')
    write('wrapper', 'import { K } from "./bridge.mts"; export default K;')
    write('hub', f'export {{ default as saved }} from "./{DEEP}.mts"; export {{ x as live }} from "./source.mts";')
    write('left', 'export * from "./hub.mts"; export { live as pick, live as default } from "./hub.mts";')
    write('right', 'export * from "./hub.mts"; import { saved as local } from "./hub.mts"; export { local as pick };')
    imports.append('import merged from "./wrapper.mts";')
    code.append('function lookup(ns: typeof joinLR, key: keyof typeof joinLR) { return ns[key]; }')
    for join, order in [('joinLR', ('left', 'right')), ('joinRL', ('right', 'left'))]:
        stars = [f'export * from "./{side}.mts";' for side in order]
        write(join, '\n'.join(stars + ['export { default as pick } from "./wrapper.mts";']))
        imports.append(f'import * as {join} from "./{join}.mts";')
        names = ', '.join(f'{key} as {join}_{key}' for key in ('live', 'saved', 'pick'))
        imports.append(f'import {{ {names} }} from "./{join}.mts";')
        code.append(f'if (Object.keys({join}).join(",") !== "live,pick,saved") throw new Error("{join} keys");')


def generate(root, leaves, edges, extra=()):
    def write(name, code):
        (root / (name + '.mts')).write_text(code + '\n')

    write('start', 'import { observe } from "./main.mts"; observe();')
    write('source', 'export let x = 0; export { x as default }; export function put(n: number) { x = n; }')
    for i, path in enumerate(edges, 1):
        src = '"./' + (path[:-1] or 'source') + '.mts"'
        code = ['import { put } from "./source.mts";', 'import { observe } from "./main.mts";']
        if not path.endswith('R'):
            code.append(f'import value from {src};')
        code += [f'put({i});', 'observe();',
                 {'S': 'export default value;', 'L': 'export { value as default };',
                  'R': f'export {{ default }} from {src};'}[path[-1]], 'observe();']
        write(path, '\n'.join(code))
    write('view', 'import * as ns from "./source.mts"; export default ns;')
    write('fn', 'import live from "./source.mts"; export default () => live;')
    imports = ['import "./start.mts";', 'import live, { put } from "./source.mts";',
               'import saved from "./main.mts";']
    imports += [f'import v{p} from "./{p}.mts";' for p in leaves]
    imports += ['import view from "./view.mts";', 'import fn from "./fn.mts";']
    reads = [f'v{p}' for p in leaves] + ['saved', 'view.x', 'fn()']
    reads.extend(expr for expr, _ in extra)
    code = ['function check(get: () => number): string {',
            '  let v: unknown;',
            '  try { v = get(); }',
            '  catch (e) { if (e instanceof ReferenceError) return "TDZ"; throw e; }',
            '  return typeof v === "number" ? String(v) : typeof v;',
            '}', 'export function observe() {', '  console.log([']
    code += [f'    check(() => {expr}),' for expr in reads]
    code += ['  ].join(" "));', '}', 'observe();', 'export default live;',
             f'put({len(edges) + 1});', 'observe();']
    if extra:
        diamonds(write, imports, code)
    write('main', '\n'.join(imports + code))


def check(tool, output, matrix, names):
    rows = output.splitlines()
    if len(rows) != len(matrix):
        raise SystemExit(f'{tool}: got {len(rows)} rows, expected {len(matrix)}')
    errors = 0
    shown = set()
    for i, (row, want) in enumerate(zip(rows, matrix)):
        got = row.split()
        if len(got) != len(names):
            raise SystemExit(f'{tool}: bad column count in row {i}')
        for name, a, b in zip(names, got, want):
            if a != b:
                kind = name if name in ('self', 'view', 'fn', 'merged') else 'chain'
                if kind not in shown:
                    print(f'{tool} row {i} {name} expected {b}, got {a}')
                    shown.add(kind)
                errors += 1
    n = len(matrix) * len(names)
    print(f'{tool} {n - errors}/{n} reads matched')
    if errors:
        raise SystemExit(1)


def build(args, root, modules, requests):
    # A fallback or cached executable can print the right values without
    # exercising the implementation we meant to check.
    result = subprocess.run(
        [args.compiler.resolve(), 'build', '--no-cache', '-v', '--backend', args.backend,
         'main.mts', '-o', 'main'], cwd=root, text=True, stderr=subprocess.PIPE, timeout=180)
    if result.returncode:
        sys.stderr.write(result.stderr)
        raise SystemExit(result.returncode)
    lines = result.stderr.splitlines()
    linker = 'C' if args.backend == 'c' else 'forge'
    links = [line for line in lines if line.startswith('tsn: linking ')]
    if links != [f'tsn: linking ({linker} backend)'] or any(
            line.startswith('tsn: up to date') for line in lines):
        raise SystemExit(f'Expected one fresh {linker} link, got {links}')
    if 'TSN_MODULE_GRAPH_CHECK' in os.environ:
        edges = re.findall(r'^tsn: module graph cross-check passed \(files=(\d+), edges=(\d+)\)$',
                           result.stderr, re.M)
        ranks = re.findall(r'^tsn: verified module components \(modules=(\d+)\)$', result.stderr, re.M)
        plans = re.findall(r'^tsn: verified module evaluation order \(plans=([1-9]\d*)\)$', result.stderr, re.M)
        events = re.findall(r'^tsn: verified module evaluation events \(plans=([1-9]\d*)\)$', result.stderr, re.M)
        # The compiler can also include library modules.
        if (len(edges) != 1 or len(ranks) != 1 or len(plans) != 1 or events != plans or int(edges[0][0]) < modules
                or int(edges[0][1]) < requests or int(ranks[0]) < modules):
            raise SystemExit(f'Expected one checked graph covering at least {modules} modules '
                             f'and {requests} requests, got {edges}, {ranks}, {plans}, {events}')
        print(f'Checked {edges[0][0]} files, {edges[0][1]} edges, {ranks[0]} module ranks')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path)
    parser.add_argument('--backend', choices=['forge', 'c'], default='forge')
    parser.add_argument('--depth', type=int, choices=range(1, 5), default=3)
    parser.add_argument('--diamonds', action='store_true', help='also check converging star exports and aliases')
    args = parser.parse_args()
    extra = list(diamond_reads()) if args.diamonds else []
    leaves = list(map(''.join, itertools.product('SLR', repeat=args.depth))) + [DEEP]
    edges = list(dict.fromkeys(p[:k] for p in leaves for k in range(1, len(p)+1)))
    matrix = list(expected(edges, leaves, extra))
    names = leaves + ['self', 'view', 'fn'] + [expr for expr, _ in extra]
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        generate(root, leaves, edges, extra)

        def run(*cmd):
            return subprocess.check_output(cmd, cwd=work, text=True, timeout=180)

        check('node', run('node', 'main.mts'), matrix, names)
        # Each path step requests source, main and its predecessor. Main
        # imports all leaves and five fixed modules. start, view and fn
        # each import one module. Count requests even for a repeated target.
        requests = 3 * len(edges) + len(leaves) + 8
        modules = len(edges) + 5
        if args.diamonds:
            modules += 7
            requests += 19  # bridge + wrapper + hub + arms + joins + main: 1+1+2+4+6+5
            files = list(root.glob('*.mts'))
            # Only import and re-export sites contain relative .mts strings in this fixture.
            sites = sum(len(re.findall(r'"\./[a-zA-Z]+\.mts"', f.read_text())) for f in files)
            if (len(files), sites) != (modules, requests):
                raise SystemExit(f'Generated {len(files)} modules and {sites} requests, expected {modules}, {requests}')
        build(args, root, modules, requests)
        check(args.backend, run(root / 'main'), matrix, names)


if __name__ == '__main__':
    main()
