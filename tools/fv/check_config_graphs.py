#!/usr/bin/env python3
"""Check that neutral config files fail exactly on reachable extends cycles.

Use python3 tools/fv/check_config_graphs.py /path/to/tsn. This checks all 512
directed graphs on three files, including repeated paths and isolated cycles.
For the native TypeScript driver, set TSN_CORE_BIN to the matching core.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


def has_cycle(edges):
    # A walk of n edges among n files repeats a file. Conversely, a reachable
    # cycle allows walks of arbitrary length from the entry.
    frontier = {0}
    for _ in edges:
        frontier = {parent for child in frontier for parent in edges[child]}
    return bool(frontier)


def check(driver, root, verbose):
    names = ('tsconfig.json', 'b.json', 'c.json')
    n = len(names)
    (root / 'main.ts').write_text('export const answer = 42;\n')
    env = dict(os.environ, NO_COLOR='1', TSN_NO_TELEMETRY='1', TSN_CACHE_DIR=str(root / 'cache'))
    for key in ('TSN_NO_TYPECHECK', 'TSN_MODULE_GRAPH_DIR', 'TSN_MODULE_GRAPH_CHECK', 'TSN_OUT'):
        env.pop(key, None)
    rejected = failures = 0
    count = 1 << (n * n)
    for mask in range(count):
        edges = [[j for j in range(n) if mask & (1 << (i * n + j))] for i in range(n)]
        for name, targets in zip(names, edges):
            cfg = {'files': ['main.ts'], 'compilerOptions': {'target': 'es2021', 'module': 'commonjs'}}
            parents = ['./' + names[j] for j in targets]
            if parents:
                cfg['extends'] = parents[0] if len(parents) == 1 else parents
            (root / name).write_text(json.dumps(cfg) + '\n')
        proc = subprocess.run([driver, 'check', names[0]], cwd=root, env=env,
                              capture_output=True, text=True, timeout=30)
        text = proc.stdout + proc.stderr
        codes = re.findall(r'error\[([A-Z]+[0-9]+)\]', text)
        bad = has_cycle(edges)
        rejected += int(bad)
        ok = (proc.returncode in (1, 2) and set(codes) == {'TS18000'}) if bad else (
            proc.returncode == 0 and not codes)
        if verbose:
            print('GRAPH', mask, int(bad), proc.returncode, ','.join(codes) or '-', text.count('{0}'))
        if not ok:
            failures += 1
            if failures <= 5:
                print(f'Unexpected exit {proc.returncode} for edges {edges}\n{text}')
    if failures:
        raise SystemExit(f'{failures} of {count} graphs failed')
    print(f'CONFIG_GRAPHS_OK {count} graphs, {rejected} cyclic, {count - rejected} accepted')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('driver', type=Path)
    parser.add_argument('--verbose', action='store_true')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='config-graph-') as tmp:
        check(args.driver.resolve(), Path(tmp).resolve(), args.verbose)


if __name__ == '__main__':
    main()
