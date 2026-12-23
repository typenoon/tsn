#!/usr/bin/env python3
"""Check that import() ignores replacements of Promise.resolve and Promise.reject.

    python3 tools/fv/check_import_statics.py /path/to/tsn --backend forge
    python3 tools/fv/check_import_statics.py --generate DIR

Requires Node 24 for execution. See import-statics.md for the finite model.
"""
import argparse
from itertools import zip_longest
import os
from pathlib import Path
import subprocess
import tempfile


PROGRAM = """import { one, two } from "./reasons.mts";

async function pair(path: string, literal: () => Promise<any>, literalFirst: boolean, reason?: unknown) {
  let first: any;
  for (let i = 0; i < 2; i++) {
    const direct = (i === 0) === literalFirst;
    let request: any;
    try {
      request = direct ? literal() : import(path);
    } catch (e) {
      console.log(path, "unexpected synchronous throw");
      continue;
    }
    console.log(path, direct ? "literal" : "computed", "returned");
    try {
      const ns = await request;
      if (i === 0) first = ns;
      console.log("loaded", ns.name, ns === first);
    } catch (e) {
      console.log("rejected", e === reason);
    }
  }
}

function trap() {
  console.log("unexpected static call");
  throw 9;
}

async function main() {
  const resolve = Promise.resolve;
  const reject = Promise.reject;
  try {
    (Promise as any).resolve = trap;
    console.log("resolve replaced", Promise.resolve !== resolve);
    await pair("./ok-a.mts", () => import("./ok-a.mts"), true);
    await pair("./bad-a.mts", () => import("./bad-a.mts"), false, one);
  } finally {
    (Promise as any).resolve = resolve;
  }
  try {
    (Promise as any).reject = trap;
    console.log("reject replaced", Promise.reject !== reject);
    await pair("./ok-b.mts", () => import("./ok-b.mts"), false);
    await pair("./bad-b.mts", () => import("./bad-b.mts"), true, two);
  } finally {
    (Promise as any).reject = reject;
  }
  console.log("end");
}
main();
"""


def oracle():
    for method, suffix in [('resolve', 'a'), ('reject', 'b')]:
        yield f'{method} replaced true'
        for kind in ('ok', 'bad'):
            name = f'{kind}-{suffix}'
            first = (kind == 'ok') == (suffix == 'a')
            for i in range(2):
                site = 'literal' if (i == 0) == first else 'computed'
                yield f'./{name}.mts {site} returned'
                if i == 0:
                    yield f'init {name}'
                yield f'loaded {name} true' if kind == 'ok' else 'rejected true'
    yield 'end'


def generate(root):
    root.mkdir(parents=True, exist_ok=True)
    if any(root.iterdir()):
        raise SystemExit(f'Expected an empty output directory: {root}')
    outputs = {
        'main.mts': PROGRAM,
        'reasons.mts': 'export const one = {};\nexport const two = {};\n',
        'expected': '\n'.join(oracle()) + '\n',
    }
    for suffix, reason in [('a', 'one'), ('b', 'two')]:
        outputs[f'ok-{suffix}.mts'] = (
            f'console.log("init ok-{suffix}");\nexport const name = "ok-{suffix}";\n')
        outputs[f'bad-{suffix}.mts'] = (
            f'import {{ {reason} }} from "./reasons.mts";\n'
            f'console.log("init bad-{suffix}");\nthrow {reason};\n')
    for filename, text in outputs.items():
        (root / filename).write_bytes(text.encode())
    return outputs['expected'].encode()


def check(label, actual, expected):
    for i, (got, want) in enumerate(zip_longest(actual.splitlines(True), expected.splitlines(True)), 1):
        if got != want:
            raise SystemExit(f'{label} line {i}: expected {want!r}, got {got!r}')
    print(f'{label} matched 8 imports and 4 initializations')


def run(root, compiler, backend):
    expected = generate(root)
    check('node', subprocess.check_output(['node', 'main.mts'], cwd=root, timeout=60), expected)
    build = subprocess.run(
        [compiler.resolve(), 'build', '--no-cache', '-v', '--backend', backend, 'main.mts', '-o', 'main'],
        cwd=root, stderr=subprocess.PIPE, text=True, timeout=180)
    if build.returncode:
        raise SystemExit(build.stderr or f'tsn build exited with {build.returncode}')
    lines = build.stderr.splitlines()
    linker = 'C' if backend == 'c' else 'forge'
    links = [line for line in lines if line.startswith('tsn: linking ')]
    if links != [f'tsn: linking ({linker} backend)'] or any(line.startswith('tsn: up to date') for line in lines):
        raise SystemExit(f'Expected one fresh {linker} link, got {links}')
    for stress in ('0', '1'):
        env = dict(os.environ, TSN2_GC_STRESS=stress)
        output = subprocess.check_output([root / 'main'], cwd=root, env=env, timeout=60)
        check(f'{backend} GC stress {stress}', output, expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path, nargs='?')
    parser.add_argument('--backend', choices=['forge', 'c'], default='forge')
    parser.add_argument('--generate', type=Path, metavar='DIR', help='only write fixtures and expected stdout')
    args = parser.parse_args()
    if args.generate is not None:
        generate(args.generate)
    elif args.compiler is None:
        parser.error('provide a compiler path or --generate DIR')
    else:
        with tempfile.TemporaryDirectory() as work:
            run(Path(work).resolve(), args.compiler, args.backend)


if __name__ == '__main__':
    main()
