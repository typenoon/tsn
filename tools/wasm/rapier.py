#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Offline Rapier 3D regression and build timings. See tools/wasm/README.md."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess as sp
import tarfile
import tempfile
from time import perf_counter

HERE = Path(__file__).resolve().parent
ARCHIVE = 'e036e2e958b8d314b5731cbae256d3c4e42198cda8a56bf3b25fce983ded05b4'
OUTPUT = 'e3aa152f59db589c8526047ff2c35fb147e7ce9874af1686cd0b3174f464ef69'
MODULE = 'a95bb1c0e44c76a6ddf13da03394e532'
OPT = ['-O2', '-ffp-contract=off', '-flto=thin']


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def tool(name):
    exe = shutil.which(name)
    require(exe, f'cannot find {name}')
    return os.path.abspath(exe)  # Keep the invoked name of clang and ld.lld.


def report(**record):
    print(json.dumps(record, sort_keys=True), flush=True)


def reference(archive, work, env):
    require(sha256(archive.read_bytes()).hexdigest() == ARCHIVE, 'expected @dimforge/rapier3d-compat 0.21.0')
    with tarfile.open(archive, 'r:gz') as package:
        for src, dst in [('rapier_wasm3d_bg.wasm', 'rapier.wasm'), ('rapier.cjs', 'rapier.cjs')]:
            member = package.getmember('package/dist/' + src)
            require(member.isfile(), f'bad archive member {src}')
            (work / dst).write_bytes(package.extractfile(member).read())
    for name in ('reference.cjs', 'fall.ts'):
        shutil.copyfile(HERE / name, work / name)
    node = ['node', '--permission', '--allow-fs-read=' + str(work)]
    expected = sp.check_output([*node, 'reference.cjs', work / 'rapier.cjs'], cwd=work, env=env)
    actual = sp.check_output([*node, 'fall.ts'], cwd=work, env=env)
    require(expected == actual and sha256(expected).hexdigest() == OUTPUT,
            f'Node reference mismatch: wrapper={expected!r}, raw={actual!r}')
    report(reference='ok', stdout_sha256=OUTPUT, snapshots=expected.decode().splitlines())
    return expected


def wasm_files(directory, split):
    manifest = json.loads((directory / 'wasm.json').read_text())
    require(manifest['version'] == 1, 'expected wasm.json version 1')
    module, = manifest['modules']
    require(module['id'] == 'wasm' + MODULE[:16] and module['hash'] == MODULE
            and module['bytes'] == 3082103 and module['status'] == 'ok'
            and {'kind': 'file', 'path': 'rapier.wasm'} in module['sources'], f'unexpected module: {module}')
    files = module['files']
    actual = {f.name for f in directory.glob('wasm*.c')}
    require(files and len(files) == len(actual) and set(files) == actual, 'stale or missing Wasm files')
    require((len(files) > 1) == split, f'unexpected Wasm C file count: {len(files)}')
    return {directory / file for file in files}


def benchmark(mode, root, env, tsn, home, cc, jobs, link, expected):
    work = root / mode
    work.mkdir()
    for name in ('fall.ts', 'rapier.wasm'):
        shutil.copyfile(root / name, work / name)
    c = work / 'c'
    rt = home / 'rt'
    runtime = rt / 'tsn2_rt.c'
    exe = work / 'fall'
    settings = dict(env, TSN_HOME=str(home), TSN_LIB=str(home / 'lib'), TSN_V2_WASM='rapier.wasm',
                    TSN_V2_SPLIT=str(c), TSN_OUT=str(work / 'main.c'), TSN_NO_TYPECHECK='1',
                    TSN_CACHE_DIR=str(work / 'cache'), TSN_V2_CACHE=str(work / 'units'))
    if mode == 'single':
        settings['TSN_V2_WASM_PART_BYTES'] = '0'
    (work / 'lto').mkdir()
    previous = {}
    for step in ('cold', 'unchanged', 'host_edit'):
        if step == 'host_edit':
            with (work / 'fall.ts').open('a') as source:
                source.write('\nconsole.log(1234);\n')
            expected += b'1234\n'
        start = perf_counter()
        sp.run([tsn, 'build', 'fall.ts'], cwd=work, env=settings, stdout=sp.DEVNULL, check=True)
        emitted = perf_counter()
        wasm = wasm_files(c, mode == 'split')
        sources = set(c.glob('*.c')) | {runtime}
        flags = [*OPT, '-std=gnu17', '-w', '-fPIC', '-fno-strict-aliasing', '-DTSN2_MULTI',
                 '-I', rt, *(c / 'rt.defs').read_text().split()]
        libs = sp.check_output(['bash', home / 'tools/v2-libs.sh', c / 'main.c'],
                               cwd=work, env=env, text=True).split()
        # The compiler, flags and headers must stay fixed for these three builds.
        if previous:
            require(flags == prior_flags and libs == prior_libs, 'build flags changed')
        prior_flags, prior_libs = flags, libs
        objects = {src: work / (src.stem + '.o') for src in sources}
        stamps = {src: (src.stat().st_mtime_ns, sha256(src.read_bytes()).digest()) for src in sources}
        changed = {src for src in sources if stamps[src] != previous.get(src)}
        if step == 'unchanged':
            require(stamps == previous, 'unchanged input regenerated C files')
        if step == 'host_edit':
            require(changed and not changed & wasm, 'expected only host C to change')

        def compile_one(src):
            extra = ['-DTSN2_RT_IMPL'] if src == runtime else []
            sp.run([cc, *flags, *extra, '-c', src, '-o', objects[src]], cwd=work, env=env, check=True)

        def compile_phase(files):
            begin = perf_counter()
            if files:
                order = sorted(files, key=lambda p: (-p.stat().st_size, p.name))
                with ThreadPoolExecutor(jobs) as pool:
                    list(pool.map(compile_one, order))
            return round(perf_counter() - begin, 4)

        host_time = compile_phase(changed - wasm)
        wasm_time = compile_phase(changed & wasm)
        before_link = perf_counter()
        if changed:
            sp.run([cc, *OPT, *link, *sorted(objects.values()), *libs, '-lm', '-o', exe],
                   cwd=work, env=env, check=True)
        end = perf_counter()
        for stress in ('0', '17'):
            result = sp.check_output([exe], cwd=work, env=dict(env, TSN2_GC_STRESS=stress), timeout=180)
            require(result == expected, f'{mode} {step} GC={stress}: {result[:500]!r}')
        sizes = [src.stat().st_size for src in wasm]
        report(mode=mode, step=step, wasm_files=len(wasm), wasm_c_bytes=sum(sizes), largest_c_bytes=max(sizes),
               wasm_compiled=len(changed & wasm), host_compiled=len(changed - wasm), exe_bytes=exe.stat().st_size,
               emit_s=round(emitted - start, 4), host_cc_s=host_time, wasm_cc_s=wasm_time,
               link_s=round(end - before_link, 4) if changed else 0, build_s=round(end - start, 4),
               stdout_sha256=sha256(expected).hexdigest(), gc_stress=[0, 17])
        previous = stamps


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive', type=Path, help='local rapier3d-compat-0.21.0.tgz')
    parser.add_argument('--jobs', type=int, default=4, help='concurrent Clang workers (default 4)')
    parser.add_argument('--quick', action='store_true', help='skip the slow single-file baseline')
    args = parser.parse_args()
    require(args.jobs > 0, '--jobs must be positive')
    home = Path(os.environ.get('TSN_HOME', HERE.parents[1])).resolve()
    default = home / 'bin/tsn' if (home / 'bin/tsn').exists() else home / 'target/release/tsn'
    tsn = tool(os.environ.get('TSN', str(default)))
    cc = tool(os.environ.get('CC', 'clang'))
    version = sp.check_output([cc, '--version'], text=True).splitlines()[0]
    require('clang' in version.lower(), 'CC must be Clang')
    if platform.system() == 'Linux':
        lld = tool(os.environ.get('LLD', 'ld.lld'))
        link = ['--ld-path=' + lld, f'-Wl,--threads={args.jobs}', f'-Wl,--thinlto-jobs={args.jobs}',
                '-Wl,--thinlto-cache-dir=lto']
    elif platform.system() == 'Darwin':
        link = ['-Wl,-cache_path_lto,lto']
    else:
        parser.error('requires Linux or macOS')
    report(jobs=args.jobs, compiler=version, platform=platform.platform(), link=link, opt=OPT,
           node=sp.check_output(['node', '--version'], text=True).strip(), tsn_sha256=sha256(Path(tsn).read_bytes()).hexdigest())
    with tempfile.TemporaryDirectory(prefix='tsn-rapier-') as tmp:
        root = Path(tmp).resolve()
        env = {k: v for k, v in os.environ.items() if not k.startswith(('TSN_', 'TSN2_', 'NODE_OPTIONS'))}
        env.update(TMPDIR=str(root), TSN_NO_TELEMETRY='1', DO_NOT_TRACK='1')
        expected = reference(args.archive, root, env)
        for mode in (['split'] if args.quick else ['split', 'single']):
            benchmark(mode, root, env, tsn, home, cc, args.jobs, link, expected)
        report(result='pass')


if __name__ == '__main__':
    main()
