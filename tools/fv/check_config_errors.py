#!/usr/bin/env python3
"""An invalid inherited config must block cached and uncached builds alike.

    TSC=/path/to/tsc python3 tools/fv/check_config_errors.py /path/to/tsn --backend forge

Use the project's pinned TypeScript. For the native TypeScript driver, set
TSN_CORE_BIN to the matching core. Only the last parent outside the project changes.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


CASES = [
    ('syntax', '{"compilerOptions":{}', 'TS1005'),
    ('unknown', '{"compilerOptions":{"noImplicitAnyy":true}}', 'TS5025'),
    ('type', '{"compilerOptions":{"noImplicitAny":"wrong"}}', 'TS5024'),
    ('missing', None, 'TS5083'),
]


def check(root, driver, tsc, backend, entry):
    project = root / 'project'
    (project / 'src').mkdir(parents=True)
    (project / 'src/main.ts').write_text('console.log("EXEC42");\n')
    (project / 'defaults.json').write_text('{}')
    (project / 'tsconfig.json').write_text(json.dumps({
        'extends': ['./defaults.json', '../base.json'],
        'compilerOptions': {'module': 'commonjs', 'target': 'es2021', 'noEmit': True},
        'files': ['src/main.ts'],
    }))
    parent = root / 'base.json'
    output = root / 'app'
    env = dict(os.environ, TSN_CACHE_DIR=str(root / 'cache'), TSN_NO_TELEMETRY='1', NO_COLOR='1')
    for key in ('TSN_MODULE_GRAPH_DIR', 'TSN_MODULE_GRAPH_CHECK', 'TSN_NO_TYPECHECK', 'TSN_OUT'):
        env.pop(key, None)

    def run(cmd):
        return subprocess.run(cmd, cwd=project, env=env, capture_output=True, timeout=180)

    def reference(code=None):
        proc = run([tsc, '--showConfig', '--pretty', 'false', '-p', 'tsconfig.json'])
        text = (proc.stdout + proc.stderr).decode(errors='replace')
        codes = re.findall(r'error (TS\d+):', text)
        if proc.returncode != int(bool(code)) or codes != ([code] if code else []):
            raise SystemExit(f'{entry} expected tsc {code}, got exit {proc.returncode}\n{text}')
        return codes

    def build(uncached=False):
        output.unlink(missing_ok=True)
        cmd = [driver, 'build', '-v', '--backend', backend, '--cc-flag', '-ffp-contract=off']
        if uncached:
            cmd.append('--no-cache')
        return run([*cmd, entry, '-o', output]), output.exists()

    def valid(*allowed):
        proc, exists = build()
        text = (proc.stdout + proc.stderr).decode(errors='replace')
        linker = 'C' if backend == 'c' else 'forge'
        links = [line for line in text.splitlines() if line.startswith('tsn: linking ')]
        hits = text.count('tsn: up to date (')
        fresh = 'fresh' in allowed and not hits and links == [f'tsn: linking ({linker} backend)']
        hit = 'hit' in allowed and hits == 1 and not links
        if proc.returncode or not exists or not (fresh or hit) or 'error[' in text:
            raise SystemExit(f'{entry} expected {allowed}, got exit {proc.returncode}\n{text}')
        app = run([output])
        if app.returncode or app.stdout != b'EXEC42\n':
            raise SystemExit(f'{entry} unexpected program result {app}')

    parent.write_text('{}')
    reference()
    valid('fresh')
    for case, contents, code in CASES:
        valid('hit')
        if contents is None:
            parent.unlink()
        else:
            parent.write_text(contents)
        expected = reference(code)
        for proc, exists in (build(), build(uncached=True)):
            text = (proc.stdout + proc.stderr).decode(errors='replace')
            codes = re.findall(r'error\[(TSN?\d+)\]', text)
            if (proc.returncode != 1 or exists or codes != expected or 'tsn: compiling ' not in text
                    or 'tsn: up to date (' in text or 'tsn: linking ' in text):
                raise SystemExit(f'{entry} {case} expected {expected}, output={exists}\n{proc}')
        parent.write_text('{}')
        valid('fresh', 'hit')
        print(f'PASS {backend} {entry} {case} {code}', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('driver', type=Path)
    parser.add_argument('--backend', choices=['forge', 'c'], default='forge')
    args = parser.parse_args()
    tsc = shutil.which(os.environ.get('TSC', 'tsc'))
    if not tsc:
        parser.error('set TSC or put tsc on PATH')
    for entry in ('.', 'src/main.ts'):
        with tempfile.TemporaryDirectory(prefix='config-errors-') as tmp:
            check(Path(tmp).resolve(), args.driver.resolve(), Path(tsc).absolute(), args.backend, entry)
    print(f'CONFIG_ERRORS_OK {args.backend}')


if __name__ == '__main__':
    main()
