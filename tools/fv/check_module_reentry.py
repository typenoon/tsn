#!/usr/bin/env python3
"""Check synchronous require(ESM) reentry against reachability and Node 24.

    python3 tools/fv/check_module_reentry.py /path/to/tsn --backend forge
    python3 tools/fv/check_module_reentry.py --generate DIR

For each directed graph on three vertices without self-edges, load it at
startup and by dynamic import. Each module calls a CommonJS bridge in its
body. Of the modules already entered, exactly those that can reach this
body (including itself) must reject synchronous reentry.
"""
import argparse
from itertools import zip_longest
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


VERTICES = range(3)
EDGES = [(u, v) for u in VERTICES for v in VERTICES if u != v]


def observations(graph):
    # Snapshot the entered set at each body in DFS postorder.
    seen = set()

    def visit(u):
        if u in seen:
            return
        seen.add(u)
        for v in graph[u]:
            yield from visit(v)
        yield u, sorted(seen)

    for u in VERTICES:
        yield from visit(u)


def reachable(graph, start):
    found = {start}
    todo = [start]
    while todo:
        for v in graph[todo.pop()]:
            if v not in found:
                found.add(v)
                todo.append(v)
    return found


def package(root, name, source, bridge=False):
    path = root / 'node_modules' / name
    path.mkdir(parents=True)
    spec = {'name': name, 'main': 'index.js', 'types': 'index.d.ts'}
    if bridge:
        decl = 'declare const bridge: { load(u:number):unknown }; export = bridge;'
    else:
        spec.update(type='module', exports={'.': {'types': './index.d.ts', 'default': './index.js'}})
        decl = 'export declare const value: number;'
    for filename, text in [('package.json', json.dumps(spec)), ('index.d.ts', decl), ('index.js', source)]:
        (path / filename).write_bytes((text + '\n').encode())


def generate_graph(root, key, graph):
    names = [f'{key}-m{i}' for i in VERTICES]
    bridge = key + '-b'
    reach = [reachable(graph, x) for x in VERTICES]

    def imports(row):
        return ''.join(f'import "{names[x]}";\n' for x in row)

    package(root, key, imports(VERTICES) + 'export const value = 5;')
    cases = []
    for u, targets in observations(graph):
        package(root, names[u], imports(graph[u]) + f'import b from "{bridge}";\n'
                f'b.load({u});\nexport const value={u};')
        calls = []
        for x in targets:
            tag = f'{key} {u} {x}'
            answer = 'ERR_REQUIRE_CYCLE_MODULE' if u in reach[x] else str(x)
            yield f'{tag} {answer}'
            calls.append(f'    try {{ console.log("{tag}",require("{names[x]}").value); }}\n'
                         f'    catch(e) {{ console.log("{tag}",e.code); }}')
        cases.append(f'  if(u==={u}){{\n' + '\n'.join(calls) + '\n  }')
    package(root, bridge, 'function load(u){\n' + '\n'.join(cases) + '\n}\nmodule.exports={load};', bridge=True)


def generate(root):
    root.mkdir(parents=True, exist_ok=True)
    if any(root.iterdir()):
        raise SystemExit(f'Expected an empty output directory: {root}')
    startup, lazy, expected = [], [], []
    for mode in ('startup', 'lazy'):
        for bits in range(1 << len(EDGES)):
            graph = [[] for _ in VERTICES]
            for i, (u, v) in enumerate(EDGES):
                if bits & (1 << i):
                    graph[u].append(v)
            key = f'{mode}-{bits}'
            if mode == 'startup':
                startup.append(f'import "{key}";')
            else:
                lazy.append(f'  await import("{key}");')
            expected.extend(generate_graph(root, key, graph))
    program = startup + ['async function run(){'] + lazy + ['  console.log("end");', '}', 'run();', '']
    (root / 'main.mts').write_bytes('\n'.join(program).encode())
    data = '\n'.join(expected + ['end', '']).encode()
    (root / 'expected').write_bytes(data)
    return data


def build(compiler, backend, root):
    result = subprocess.run(
        [compiler.resolve(), 'build', '--no-cache', '-v', '--backend', backend,
         '--cc-flag', '-ffp-contract=off', 'main.mts', '-o', 'main'],
        cwd=root, text=True, stderr=subprocess.PIPE, timeout=300)
    if result.returncode:
        sys.stderr.write(result.stderr)
        raise SystemExit(result.returncode)
    lines = result.stderr.splitlines()
    linker = 'C' if backend == 'c' else 'forge'
    links = [line for line in lines if line.startswith('tsn: linking ')]
    if links != [f'tsn: linking ({linker} backend)'] or any(
            line.startswith('tsn: up to date') for line in lines):
        raise SystemExit(f'Expected one fresh {linker} link, got {links}')
    if 'TSN_MODULE_GRAPH_CHECK' in os.environ:
        def count(pattern, minimum):
            values = re.findall('^tsn: ' + pattern + '$', result.stderr, re.M)
            if len(values) != 1 or int(values[0]) < minimum:
                raise SystemExit(f'Expected one count >= {minimum} for {pattern}, got {values}')
            return int(values[0])

        # Each graph includes its root, three observed modules and one bridge.
        # Each bridge requires all three modules. Half the roots are lazy.
        graphs = 2 * (1 << len(EDGES))
        modules = count(r'verified module components \(modules=(\d+)\)', 1 + 5 * graphs)
        plans = count(r'verified module evaluation order \(plans=(\d+)\)', 1 + 3 * graphs + graphs // 2)
        if count(r'verified module evaluation events \(plans=(\d+)\)', plans) != plans:
            raise SystemExit('Missing or extra evaluation schedules')
        files = count(r'module graph cross-check passed \(files=(\d+), edges=\d+\)', modules)
        print(f'Checked {files} files, {modules} modules, {plans} plans')


def check(label, actual, expected):
    rows = zip_longest(actual.splitlines(keepends=True), expected.splitlines(keepends=True))
    for i, (got, want) in enumerate(rows, 1):
        if got != want:
            raise SystemExit(f'{label} line {i}: expected {want!r}, got {got!r}')
    print(f'{label} matched {len(expected.splitlines()) - 1} calls and the final marker')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path, nargs='?')
    parser.add_argument('--backend', choices=['forge', 'c'], default='forge')
    parser.add_argument('--generate', type=Path, metavar='DIR', help='only write fixtures and expected stdout')
    args = parser.parse_args()
    if args.generate is not None:
        generate(args.generate)
        return
    if args.compiler is None:
        parser.error('provide a compiler path or --generate DIR')
    with tempfile.TemporaryDirectory() as work:
        root = Path(work).resolve()
        expected = generate(root)
        node = subprocess.check_output(['node', 'main.mts'], cwd=root, timeout=60)
        check('node', node, expected)
        build(args.compiler, args.backend, root)
        for stress in ('0', '1'):
            env = dict(os.environ, TSN2_GC_STRESS=stress)
            output = subprocess.check_output([root / 'main'], cwd=root, env=env, timeout=60)
            check(f'{args.backend} GC stress {stress}', output, expected)


if __name__ == '__main__':
    main()
