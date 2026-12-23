#!/usr/bin/env python3
"""Compare every public builtin directly and through JS and TS stars (Node 24.22.2)."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile

from check_module_reads import build


CHECK = """
function check(name: string, direct: any, js: any, ts: any) {
  const keys = Object.keys(direct).filter(k => k !== "default").sort();
  if (!Object.hasOwn(direct, "default")) throw Error(name + " lacks default");
  for (const wrapper of [js, ts]) {
    if (JSON.stringify(Object.keys(wrapper).sort()) !== JSON.stringify(keys))
      throw Error(name + " forwarded different keys");
    for (const k of keys) {
      if (!Object.is(direct[k], wrapper[k])) throw Error(name + " changed " + k);
    }
  }
  console.log(JSON.stringify([name, keys]));
}
"""


def generate(root, names):
    imports, calls = [], []
    for i, name in enumerate(names):
        (root / f'b{i}.mjs').write_text(f'export * from "node:{name}";\n')
        (root / f'c{i}.mts').write_text(f'export * from "./b{i}.mjs";\n')
        imports.extend([f'import * as a{i} from "node:{name}";',
                        f'import * as b{i} from "./b{i}.mjs";',
                        f'import * as c{i} from "./c{i}.mts";'])
        calls.append(f'check("{name}", a{i}, b{i}, c{i});')
    (root / 'main.mts').write_text('\n'.join(imports + [CHECK] + calls) + '\n')


def run(root, names, *cmd):
    lines = subprocess.check_output(cmd, cwd=root, text=True, timeout=30).splitlines()
    result = {}
    for line in lines:
        name, keys = json.loads(line)
        if name in result or len(keys) != len(set(keys)) or 'default' in keys:
            raise SystemExit(f'Invalid namespace result for {name}')
        result[name] = set(keys)
    if list(result) != names:
        raise SystemExit('Incomplete or reordered builtin results')
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path)
    parser.add_argument('--backend', choices=['forge', 'c'], default='forge')
    args = parser.parse_args()
    script = 'JSON.stringify(require("node:module").builtinModules)'
    specs = json.loads(subprocess.check_output(['node', '-p', script], text=True))
    names = [s.removeprefix('node:') for s in specs if not s.startswith('_')]
    if len(set(names)) != 58 or not all(re.fullmatch(r'[A-Za-z0-9_/-]+', n) for n in names):
        raise SystemExit('Expected public builtins from Node 24.22.2')
    total = 0
    for start in range(0, len(names), 10):
        batch = names[start:start + 10]
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            generate(root, batch)
            public = run(root, batch, 'node', 'main.mts')
            build(args, root, 1 + 2 * len(batch), 5 * len(batch))
            actual = run(root, batch, root / 'main')
            for name in batch:
                extra = actual[name] - public[name]
                if extra:
                    raise SystemExit(f'{name} exposed private names {sorted(extra)}')
                total += len(actual[name])
                print(name, len(actual[name]))
    print(f'{args.backend}: {len(names)} builtins, {total} named exports forwarded unchanged')


if __name__ == '__main__':
    main()
