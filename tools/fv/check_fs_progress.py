#!/usr/bin/env python3
"""Check asynchronous whole-file I/O against Node v24.22.2 on POSIX.

    python3 tools/fv/check_fs_progress.py /absolute/path/to/tsn

Requires an installed tsn with bundled Node declarations. Each backend builds
one executable. Each case must report success exactly once and exit naturally,
including cases where only outstanding I/O keeps the event loop alive.
Ignored AbortSignals, timeouts and early exits all fail the check.
"""
import argparse
import math
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


BATCH = 24


def cases():
    for api in ('promise', 'callback'):
        yield 'regular', api
        for op in ('read', 'write', 'append'):
            yield 'fifo', api, op
    yield 'batch', str(BATCH)
    yield ('fd',)
    yield ('handle',)
    for api in ('promise', 'callback'):
        for op in ('read', 'write', 'append'):
            yield 'preabort', api, op
        # Abort in the same turn after submission. No write rollback assumed.
        yield 'abort', api, 'read'


def check(runtime, command, root, env, timeout):
    failures = 0
    for case in cases():
        name = '/'.join((runtime, *case))
        with tempfile.TemporaryDirectory(dir=root) as work:
            cwd = Path(work)
            settings = env.copy()
            if case[0] == 'fifo':
                os.mkfifo(cwd / 'pipe')
            if case[0] == 'batch':
                for i in range(BATCH):
                    os.mkfifo(cwd / f'pipe{i}')
                settings.update(TSN2_GC='1', TSN2_GC_NURSERY='64K', TSN2_GC_VERIFY='1')
            try:
                result = subprocess.run([*command, *case], cwd=cwd, env=settings,
                                        capture_output=True, text=True, timeout=timeout)
            except subprocess.TimeoutExpired as e:
                print(f'FAIL {name} timeout after {timeout}s stdout={e.stdout!r} stderr={e.stderr!r}', flush=True)
                failures += 1
                continue
            if result.returncode == 0 and not result.stderr:
                if result.stdout == 'ok\n':
                    print(f'PASS {name}')
                    continue
            print(f'FAIL {name} exit={result.returncode} '
                  f'stdout={result.stdout!r} stderr={result.stderr!r}')
            failures += 1
    print(f'{runtime} failures={failures}', flush=True)
    return failures == 0


def build(compiler, backend, root, env):
    exe = root / backend
    command = [compiler, 'build', '--no-cache', '-v', '--backend', backend, 'main.ts', '-o', exe]
    print(f'Building {backend}', flush=True)
    try:
        result = subprocess.run(command, cwd=root, env=env, capture_output=True,
                                text=True, timeout=240)
    except subprocess.TimeoutExpired as e:
        print(f'FAIL {backend} build timeout stdout={e.stdout!r} stderr={e.stderr!r}')
        return None
    links = [s for s in result.stderr.splitlines() if s.startswith('tsn: linking ')]
    expected = 'C' if backend == 'c' else 'forge'
    if result.returncode or not exe.is_file() or links != [f'tsn: linking ({expected} backend)']:
        print(f'FAIL {backend} build exit={result.returncode}\n{result.stdout}{result.stderr}')
        return None
    return exe


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path)
    parser.add_argument('--backend', choices=['forge', 'c', 'both'], default='both')
    parser.add_argument('--timeout', type=float, default=3, help='watchdog seconds per case')
    args = parser.parse_args()
    if not 0 < args.timeout < math.inf:
        parser.error('--timeout must be positive and finite')
    if not (args.compiler.is_absolute() and args.compiler.is_file() and os.access(args.compiler, os.X_OK)):
        parser.error('expected an absolute path to the installed tsn executable')
    version = subprocess.check_output(['node', '--version'], text=True, timeout=10).strip()
    if version != 'v24.22.2':
        parser.error(f'expected Node v24.22.2, got {version}')
    with tempfile.TemporaryDirectory() as work:
        root = Path(work).resolve()
        source = root / 'main.ts'
        shutil.copyfile(Path(__file__).with_name('fs_progress') / 'main.ts', source)
        env = dict(os.environ, TSN_NO_TELEMETRY='1', TSN_CACHE_DIR=str(root / 'cache'),
                   UV_THREADPOOL_SIZE='4')
        for key in ('TSN_HOME', 'TSN_LIB', 'TSN_NO_TYPECHECK', 'TSN2_GC_STATS', 'NODE_OPTIONS'):
            env.pop(key, None)
        if not check('node', ['node', source], root, env, args.timeout):
            return 1
        passed = True
        for backend in (('forge', 'c') if args.backend == 'both' else (args.backend,)):
            exe = build(args.compiler, backend, root, env)
            if exe is None or not check(backend, [exe], root, env, args.timeout):
                passed = False
        return 0 if passed else 1


if __name__ == '__main__':
    raise SystemExit(main())
