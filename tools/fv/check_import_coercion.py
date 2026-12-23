#!/usr/bin/env python3
"""Check when import() converts its argument and how failures propagate.

    python3 tools/fv/check_import_coercion.py /path/to/tsn --backend forge
    python3 tools/fv/check_import_coercion.py --generate DIR

Requires Node 24 for execution. See import-coercion.md for the finite model.
"""
import argparse
from itertools import zip_longest
import os
from pathlib import Path
import subprocess
import tempfile


# Traces describe calls made before import() returns, independent of job order.
SUCCESS = {
    'path': '',
    'hook': '/hook:string',
    'string': '/string',
    'fallback': '/string/value',
    'null-hook': '/string',
    'skip-string': '/value',
}
TYPE_ERRORS = {
    'symbol': '',
    'hook-symbol': '/hook:string',
    'hook-object': '/hook:string',
    'string-symbol': '/string',
    'value-symbol': '/string/value',
    'both-objects': '/string/value',
    'invalid-hook': '',
}
THROWS = {
    'argument-throw': '',
    'hook-throw': '/hook:string',
    'string-throw': '/string',
    'value-throw': '/string/value',
}
REASONS = {
    'object': '{}', 'symbol': 'Symbol("reason")', 'false': 'false',
    'null': 'null', 'undefined': 'undefined', 'zero': '0', 'empty': '""',
}


def cases():
    for table in (SUCCESS, TYPE_ERRORS):
        for mode, trace in table.items():
            yield mode, trace, 'none', '{}'
    for mode, trace in THROWS.items():
        for label, expr in REASONS.items():
            yield mode, trace, label, expr


def oracle():
    for mode, conversion, label, _ in cases():
        for index, name in enumerate('aba'):
            trace = 'arg' + conversion
            if mode == 'argument-throw':
                result = 'sync:same'
            else:
                trace += '/return'
                if mode in SUCCESS:
                    result = 'load:' + name
                elif mode in TYPE_ERRORS:
                    result = 'reject:TypeError'
                else:
                    result = 'reject:same'
            yield f'{mode} {label} {index} {trace} {result}'
    yield 'end'


PROGRAM = """function otherSite(make: () => any) {
  return import(make());
}

async function probe(mode: string, label: string, reason: any) {
  let trace = "";
  const input: any = {
    path: "./a.mts",
    get then() {
      trace += "/then";
      return undefined;
    },
    toString() {
      trace += "/string";
      if (mode === "string-throw") throw reason;
      if (mode === "string-symbol") return Symbol("path");
      if (mode === "fallback" || mode === "both-objects" ||
          mode === "value-throw" || mode === "value-symbol") return {};
      return this.path;
    },
    valueOf() {
      trace += "/value";
      if (mode === "value-throw") throw reason;
      if (mode === "value-symbol") return Symbol("path");
      if (mode === "both-objects") return {};
      return this.path;
    }
  };
  if (mode === "hook" || mode === "hook-throw" ||
      mode === "hook-symbol" || mode === "hook-object") {
    input[Symbol.toPrimitive] = function(this: any, hint: string) {
      trace += "/hook:" + hint;
      if (mode === "hook-throw") throw reason;
      if (mode === "hook-symbol") return Symbol("path");
      if (mode === "hook-object") return {};
      return this.path;
    };
  }
  if (mode === "null-hook") input[Symbol.toPrimitive] = null;
  if (mode === "invalid-hook") input[Symbol.toPrimitive] = 1;
  if (mode === "skip-string") input.toString = null;
  function argument(): any {
    trace += "arg";
    if (mode === "argument-throw") throw reason;
    if (mode === "path") return input.path;
    if (mode === "symbol") return Symbol("path");
    return input;
  }
  function result(e: unknown): string {
    if (e === reason) return "same";
    if (e instanceof TypeError) return "TypeError";
    return "other";
  }
  for (let i = 0; i < 3; i++) {
    trace = "";
    let request: any;
    try {
      if (i === 1) request = otherSite(argument);
      else request = import(argument());
    } catch (e) {
      console.log(mode, label, i, trace, "sync:" + result(e));
      continue;
    }
    trace += "/return";
    input.path = i === 1 ? "./a.mts" : "./b.mts";
    let outcome: string;
    try {
      const loaded = await request;
      outcome = "load:" + loaded.name;
    } catch (e) {
      outcome = "reject:" + result(e);
    }
    console.log(mode, label, i, trace, outcome);
  }
}

async function main() {
  await import("./a.mts");
  await import("./b.mts");
  const cases: [string, string, any][] = [
CASES
  ];
  for (const item of cases) await probe(item[0], item[1], item[2]);
  console.log("end");
}
main();
"""


def generate(root):
    root.mkdir(parents=True, exist_ok=True)
    if any(root.iterdir()):
        raise SystemExit(f'Expected an empty output directory: {root}')
    rows = [f'    ["{mode}", "{label}", {expr}],' for mode, _, label, expr in cases()]
    outputs = {
        'main.mts': PROGRAM.replace('CASES', '\n'.join(rows)),
        'a.mts': 'export const name = "a";\n',
        'b.mts': 'export const name = "b";\n',
        'expected': '\n'.join(oracle()) + '\n',
    }
    for filename, text in outputs.items():
        (root / filename).write_bytes(text.encode())
    return outputs['expected'].encode()


def check(label, actual, expected):
    for i, (got, want) in enumerate(zip_longest(actual.splitlines(True), expected.splitlines(True)), 1):
        if got != want:
            raise SystemExit(f'{label} line {i}: expected {want!r}, got {got!r}')
    print(f'{label} matched {len(expected.splitlines()) - 1} requests and the final marker')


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
