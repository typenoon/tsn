#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Linux split-output integration test. Requires Node 24, GNU make, gcc and TSN=/path/to/tsn."""
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import tempfile

ROOT = Path(__file__).resolve().parents[2]
HOME = Path(os.environ.get('TSN_HOME', ROOT)).resolve()
TSN = Path(os.environ.get('TSN', ROOT / 'target/release/tsn')).resolve()


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def emit(work, source, target, external=(), invalid=False):
    out = work / 'split'
    env = dict(os.environ, TSN_HOME=str(HOME), TSN_LIB=str(HOME / 'lib'),
               TSN_NO_TYPECHECK='1', TSN_NO_TELEMETRY='1', TSN_OUT=str(work / 'main.c'),
               TSN_V2_SPLIT=str(out), TSN_V2_WASM_PART_BYTES=str(target),
               TSN_V2_WASM=':'.join(external))
    cmd = [TSN, 'build', source]
    if invalid:
        result = sp.run(cmd, cwd=work, env=env, capture_output=True, timeout=120)
        require(result.returncode > 0 and b'not a valid WebAssembly module' in result.stderr,
                f'expected invalid external module diagnostic, got {result.stderr!r}')
        return
    sp.run(cmd, cwd=work, env=env, check=True, timeout=120)
    data = json.loads((out / 'wasm.json').read_text(encoding='utf-8'))
    modules = data['modules']
    ids = [m['id'] for m in modules]
    require(data['version'] == 1 and ids == sorted(set(ids)), f'bad manifest order or version: {data}')
    names = [name for m in modules for name in m['files']]
    require(sorted(names) == sorted(p.name for p in out.glob('wasm*.c')), 'wrong or stale Wasm files')
    for m in modules:
        require(m['id'] == 'wasm' + m['hash'][:16] and m['files'][0] == m['id'] + '.c', m)
    return modules


def build(out):
    libs = sp.check_output(['bash', ROOT / 'tools/v2-libs.sh', out / 'main.c'], text=True).strip()
    sp.run(['make', '-s', '-C', out, '-j4', 'CC=gcc', f'RT={HOME / "rt"}', f'LIBS={libs}',
            'PIE=', 'PIELD=', 'PACK=', 'FRAMES=', 'ORDERLD=', 'ALIGN=', 'DEBUGSPLIT=:', 'STACKFLAGS=',
            'CFLAGS=-O0 -fPIC -ffp-contract=off -fno-strict-aliasing -w', 'LDFLAGS=-no-pie', 'prog'],
           check=True, timeout=600)
    return libs


def program(work, source):
    shutil.copyfile(ROOT / 'tests/v2' / source, work / source)
    expected = sp.check_output(['node', source], cwd=work, timeout=120)
    out = work / 'split'
    modules = emit(work, source, 1)
    parts = list(out.glob('wasm*_part*.c'))
    require(len(parts) >= 2, f'{source} did not split')
    libs = build(out)
    for stress in ('0', '1'):
        actual = sp.check_output([out / 'prog'], cwd=work, env=dict(os.environ, TSN2_GC_STRESS=stress), timeout=120)
        require(actual == expected, f'{source} stdout differs from Node at GC stress {stress}')
    require(all(p.with_suffix('.o').is_file() for p in parts), 'part objects not built')

    # A host can retain constructor-only modules by combining all units before archiving.
    # Keep main in the same archive member so that the final link pulls it in.
    objects = sorted(out.glob('*.o'))
    sp.run(['gcc', '-no-pie', '-nostdlib', '-r', *objects, '-o', 'all.o'], cwd=work, check=True)
    sp.run(['ar', 'rcs', 'program.a', 'all.o'], cwd=work, check=True)
    sp.run(['gcc', '-no-pie', 'program.a', *libs.split(), '-lm', '-o', 'archived'], cwd=work, check=True)
    require(sp.check_output([work / 'archived'], cwd=work, timeout=120) == expected, 'archive link')

    # Give unchanged files an unmistakably old mtime even on coarse filesystems.
    tracked = [out / 'wasm.json', *out.glob('wasm*.c'), *objects]
    for path in tracked:
        os.utime(path, (1000000000, 1000000000))
    require(emit(work, source, 1) == modules, 'manifest changed on identical build')
    require(all(p.stat().st_mtime == 1000000000 for p in tracked), 'unchanged output rewritten')
    require(all(len(m['files']) == 1 for m in emit(work, source, 0)), 'zero must disable splitting')
    require(not list(out.glob('wasm*_part*')), 'stale Wasm C or object files')
    print(f'{source}: {len(parts)} extra parts, Node match at GC stress 0 and 1, archive and incremental checks passed', flush=True)


def provenance(work):
    # Same size, different types and bodies. The scalar module occurs under two paths and inline.
    head = bytes.fromhex('0061736d01000000')
    common = head + bytes.fromhex('010501600001')
    code = bytes.fromhex('030201000a16011400')
    scalar = common + b'\x7f' + code + b'\x41\x00' + b'\x01' * 16 + b'\x0b'
    simd = common + b'\x7b' + code + b'\xfd\x0c' + bytes(16) + b'\x0b'
    bad = head + b'\x01'
    alias = 'alias "雪".wasm'
    files = {'scalar.wasm': scalar, alias: scalar, 'vector.wasm': simd, 'bad.wasm': bad}
    for path, data in files.items():
        (work / path).write_bytes(data)
    source = 'probe.ts'
    (work / source).write_text(''.join(f'console.log(WebAssembly.validate(new Uint8Array({list(b)})));\n'
                                        for b in (scalar, bad)))
    inputs = ['scalar.wasm', 'vector.wasm', alias, 'scalar.wasm']
    modules = emit(work, source, 1, inputs)
    require(emit(work, source, 1, reversed(inputs)) == modules, 'order depends on file arguments')
    by_status = {m['status']: m for m in modules}
    require(len(modules) == 3 and set(by_status) == {'ok', 'simd', 'invalid'}, modules)
    for status, data, paths in [('ok', scalar, [alias, 'scalar.wasm']), ('simd', simd, ['vector.wasm']),
                                ('invalid', bad, [])]:
        m = by_status[status]
        sources = [(s['kind'], s['path']) for s in m['sources']]
        expected = [('file', path) for path in paths]
        if status != 'simd':
            expected.append(('inline', source))
        require([(kind, Path(path).name) for kind, path in sources] == expected, m)
        require(m['bytes'] == len(data) and len(m['hash']) == 32, m)
        require(m['reason'] is None if status == 'ok' else bool(m['reason']), m)
    emit(work, source, 1, ['bad.wasm'], invalid=True)
    # A valid module with a NUL in an export name exercises a translator diagnostic.
    (work / 'name.wasm').write_bytes(head + bytes.fromhex('01040160000003020100070501010000000a040102000b'))
    extra = emit(work, source, 1, ['name.wasm'])
    unsupported, = [m for m in extra if m['status'] == 'unsupported']
    require('NUL' in unsupported['reason'] and len(unsupported['files']) == 1, unsupported)

    # 257 empty functions. Even a one-byte target must stay within the file cap.
    many = (head + bytes.fromhex('0104016000000383028102') + bytes(257)
            + bytes.fromhex('0a85068102') + bytes.fromhex('02000b') * 257)
    (work / 'many.wasm').write_bytes(many)
    split, = [m for m in emit(work, source, 1, ['many.wasm']) if m['bytes'] == len(many)]
    require(split['status'] == 'ok' and len(split['files']) == 256, 'part count cap')
    owner = (work / 'split' / split['files'][0]).read_text()
    require('_f256(TsnWI *I) {' in owner, 'last function lost at part limit')
    (work / 'plain.ts').write_text('console.log(42);\n')
    require(emit(work, 'plain.ts', 1) == [], 'stale manifest entries')
    print('Wasm module provenance and cleanup passed')


def removal(work):
    # Dropping just one external module changes the list of objects. None of the
    # surviving C files need to change, but the program must be relinked.
    source = 'lookup.ts'
    (work / source).write_text("""
import fs from 'node:fs';
for (const name of ['keep.wasm', 'drop.wasm']) {
    try {
        new WebAssembly.Module(fs.readFileSync(name));
        console.log('loaded');
    } catch (e) {
        console.log(e instanceof WebAssembly.CompileError && e.message.includes('not known at build time'));
    }
}
""")
    head = bytes.fromhex('0061736d01000000')
    (work / 'keep.wasm').write_bytes(head)
    (work / 'drop.wasm').write_bytes(head + bytes.fromhex('00020161'))  # custom section "a"
    out = work / 'split'
    for inputs, expected in [(['keep.wasm', 'drop.wasm'], b'loaded\nloaded\n'),
                             (['keep.wasm'], b'loaded\ntrue\n')]:
        modules = emit(work, source, 0, inputs)
        require(len(modules) == len(inputs), 'unexpected module count')
        build(out)
        actual = sp.check_output([out / 'prog'], cwd=work, timeout=120)
        require(actual == expected, f'stale registration with {inputs}: {actual!r}')
    print('Relink after removing an external module passed')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        provenance(work)
        for name in ('v2_node_82_wasm_ops.ts', 'v2_node_83_wasm_module.ts'):
            program(work, name)
        removal(work)
