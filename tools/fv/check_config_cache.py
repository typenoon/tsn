#!/usr/bin/env python3
"""A build after a config edit must agree with the same build with --no-cache.

    python3 tools/fv/check_config_cache.py /path/to/tsn --backend forge

For the native TypeScript driver, set TSN_CORE_BIN to the matching core.
The edits below affect only inherited settings or their package selector.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def write(path, config):
    path.write_text(json.dumps(config) + "\n")


def fixture(root, case):
    main = root / 'main.ts'
    base = root / 'base.json'
    defaults = root / 'defaults.json'
    write(defaults, {'compilerOptions': {'experimentalDecorators': False}})
    extends = ['./defaults.json', './base.json']
    options = {'module': 'commonjs', 'target': 'es2021', 'strict': True, 'noEmit': True}
    if case in ('paths', 'package'):
        # Both modules exist before the first build. Only the config chooses one.
        options['moduleResolution'] = 'node'
        main.write_text('import { read } from "@fixture/value"; console.log(read());\n')
        for name in ('A', 'B'):
            (root / name).mkdir()
            (root / name / 'value.ts').write_text(f'export function read() {{ return "{name}"; }}\n')

        def aliases(name, prefix):
            return {'compilerOptions': {'baseUrl': prefix, 'paths': {'@fixture/*': [name + '/*']}}}

        if case == 'package':
            extends = 'fixture-config'
            package = root / 'node_modules' / extends
            package.mkdir(parents=True)
            for name in ('A', 'B'):
                write(package / (name + '.json'), aliases(name, '../..'))

            def select(name):
                write(package / 'package.json', {'name': extends, 'version': '1.0.0', 'tsconfig': './' + name + '.json'})
        else:
            def select(name):
                write(base, aliases(name, '.'))
        first, changed = 'A', 'B'
    else:
        main.write_text("""let calls = 0;
function mark(...args: unknown[]): void { calls += args.length; }
@mark
class Service {}
console.log("decorator", calls);
""")
        if case == 'directory':
            # A directory is skipped when probing for a file before base.json.
            extends = ['./defaults.json', './base']
            write(base, {'compilerOptions': {'experimentalDecorators': True}})
        elif case == 'relative':
            extends = './base'
        elif case == 'nested':
            write(root / 'middle.json', {'extends': './base.json'})
            extends = './middle.json'

        def select(value):
            legacy = value == 'decorator 1'
            if case != 'directory':
                write(base, {'compilerOptions': {'experimentalDecorators': legacy}})
            elif legacy:
                (root / 'base').unlink(missing_ok=True)
                (root / 'base').mkdir()
            else:
                (root / 'base').rmdir()
                write(root / 'base', {'compilerOptions': {'experimentalDecorators': False}})
        first, changed = 'decorator 1', 'decorator 2'
    write(root / 'tsconfig.json', {'extends': extends, 'files': ['main.ts'], 'compilerOptions': options})
    return select, first, changed


def check(driver, backend, root, case):
    project = root / 'project'
    project.mkdir()
    select, first, changed = fixture(project, case)
    env = dict(os.environ, TSN_CACHE_DIR=str(root / 'cache'), TSN_NO_TELEMETRY='1')
    for key in ('TSN_MODULE_GRAPH_DIR', 'TSN_MODULE_GRAPH_CHECK', 'TSN_NO_TYPECHECK', 'TSN_OUT'):
        env.pop(key, None)
    output = root / 'app'
    linker = 'C' if backend == 'c' else 'forge'

    def build(uncached=False):
        output.unlink(missing_ok=True)
        cmd = [driver, 'build', '-v', '--backend', backend, '--cc-flag', '-ffp-contract=off']
        if uncached:
            cmd.append('--no-cache')
        cmd.extend(['.', '-o', output])
        proc = subprocess.run(cmd, cwd=project, env=env, capture_output=True, timeout=180)
        text = (proc.stdout + proc.stderr).decode(errors='replace')
        links = [line for line in text.splitlines() if line.startswith('tsn: linking ')]
        hits = sum(line.startswith('tsn: up to date (') for line in text.splitlines())
        fresh = hits == 0 and links == [f'tsn: linking ({linker} backend)']
        hit = hits == 1 and not links
        if proc.returncode == 0 and 'TSN2002' not in text and output.is_file() and (fresh or hit):
            run = subprocess.run([output], cwd=project, env=env, capture_output=True, timeout=30)
            if run.returncode == 0 and run.stdout in (b'A\n', b'B\n', b'decorator 1\n', b'decorator 2\n'):
                return 'fresh' if fresh else 'hit', run.stdout.decode().rstrip('\n')
            text += f'program exited {run.returncode}, stdout={run.stdout!r} stderr={run.stderr!r}\n'
        raise SystemExit(f'{case} build exited {proc.returncode}, output exists={output.exists()}\n{text}')

    def expect(step, actual, *allowed):
        if actual not in allowed:
            raise SystemExit(f'{case} {step}: got {actual}, expected one of {allowed}')

    select(first)
    expect('cold', build(), ('fresh', first))
    expect('repeat', build(), ('hit', first))
    if case == 'directory':
        unrelated = project / 'base' / 'unrelated.txt'
        unrelated.write_text('unrelated')
        expect('unrelated file', build(), ('hit', first))
        unrelated.unlink()
    select(changed)
    cached, reference = build(), build(uncached=True)
    expect('control', reference, ('fresh', changed))
    expect('changed', cached, reference)
    select(first)
    expect('restored', build(), ('fresh', first), ('hit', first))
    expect('restored control', build(uncached=True), ('fresh', first))
    print(f'PASS {case} {backend} {first} -> {changed} -> {first}', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('driver', type=Path)
    parser.add_argument('--backend', choices=['forge', 'c'], default='forge')
    args = parser.parse_args()
    for case in ('paths', 'package', 'relative', 'array', 'nested', 'directory'):
        with tempfile.TemporaryDirectory(prefix='config-cache-') as tmp:
            check(args.driver.resolve(), args.backend, Path(tmp).resolve(), case)
    print(f'CONFIG_CACHE_OK {args.backend}')


if __name__ == '__main__':
    main()
