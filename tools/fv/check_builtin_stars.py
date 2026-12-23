#!/usr/bin/env python3
"""Check builtin star forwarding against reachable definitions (Node 24.22.2)."""
import argparse
from pathlib import Path
import subprocess
import tempfile

from check_module_reads import build


U, B = 'unescapeBuffer', 'bytesPerElement'
QUERY = set('decode encode escape parse stringify unescape'.split())
BUFFER = set('Blob Buffer File INSPECT_MAX_BYTES SlowBuffer atob btoa constants '
             'isAscii isUtf8 kMaxLength kStringMaxLength resolveObjectURL'.split())
CONSOLE = set('Console assert clear context count countReset createTask debug dir dirxml '
              'error group groupCollapsed groupEnd info log profile profileEnd table time '
              'timeEnd timeLog timeStamp trace warn'.split())
BUILTINS = {'q': 'node:querystring', 'b': 'node:buffer', 'logger': 'node:console'}


def spec(name):
    return BUILTINS.get(name, './' + name + ('.mjs' if name.endswith('JS') else '.mts'))


def graph():
    # Each entry gives runtime star edges, local exports and erased syntax.
    modules = {}
    for p, key, public in [('q', U, QUERY | {U}), ('b', B, BUFFER)]:
        def add(label, *edges, local=None, erased=''):
            modules[p + label] = ([p + e for e in edges], local or {}, erased)

        add('', local=dict.fromkeys(public | {'default'}))
        add('Base', '')
        add('JS', '')
        add('Via', 'JS')
        add('OwnJS', local={key: 7})
        add('OwnVia', 'OwnJS')
        add('Type', erased=f'export type * from "{spec(p + "Base")}";')
        add('Typed', 'Via', erased=f'export type {key} = number;')
        add('Iface', 'Base', erased=f'export interface {key} {{}}')
        add('TypeEdge', 'OwnVia', erased=f'export type * from "{spec(p + "JS")}";')
        add('TypeName', 'Base', erased=f'export type {{ {key} }} from "{spec(p + "OwnJS")}";')
        add('Shadow', 'Via', 'OwnVia', local={key: 11})
        add('LoopA', 'LoopB', 'Base')
        add('LoopB', 'LoopC')
        add('LoopC', 'LoopA', 'Via')
        add('RingA', 'RingB', 'OwnVia')
        add('RingB', 'Base', 'RingA')
        for order in ['LR', 'RL']:
            def pair(label, left, right, **options):
                edges = [left, right] if order == 'LR' else [right, left]
                add(order + label, *edges, **options)

            pair('Diamond', 'LoopB', 'Via')
            pair('Local', 'OwnJS', 'OwnVia')
            pair('JoinJS', 'JS', 'OwnJS')
            pair('Join', 'Base', 'OwnVia')
            pair('Nested', order + 'JoinJS', 'Via')
            pair('Override', order + 'Join', 'Base', local={key: 19})
    modules['together'] = (['qLRDiamond', 'bRLDiamond'], {}, '')
    modules['mixed'] = (['bLRNested', 'qRLNested'], {}, '')
    # @types/node uses export= here. It cannot turn a TS wrapper of a JS
    # star into an assignment, or add an export= property to its namespace.
    modules['logger'] = ([], dict.fromkeys(CONSOLE | {'default'}), '')
    modules['loggerJS'] = (['logger'], {}, '')
    modules['loggerVia'] = (['loggerJS'], {}, '')
    return modules


def resolve(modules, root, key):
    # A name exists iff exactly one defining module is reachable. A local
    # definition stops that path. Multiple routes to one definition agree.
    todo, seen, owners = [root], set(), set()
    while todo:
        node = todo.pop()
        if node in seen:
            continue
        seen.add(node)
        stars, local, _ = modules[node]
        if key in local:
            owners.add(node)
        elif key != 'default':
            todo.extend(stars)
    if len(owners) == 1:
        return owners.pop()


def expected(modules):
    names = {k for _, local, _ in modules.values() for k in local}
    for label in modules:
        owners = {k: owner for k in names if (owner := resolve(modules, label, k))}

        def value(key):
            if key not in owners:
                return '-'
            if owners[key] == 'q':
                return 'a_b!'
            return str(modules[owners[key]][1][key])

        yield ' '.join((label, ','.join(sorted(owners)), value(U), value(B)))


def generate(root, modules, reverse):
    imports, calls = [], []
    for name, (stars, local, erased) in modules.items():
        if name not in BUILTINS:
            body = [f'export * from "{spec(target)}";' for target in stars]
            body.extend(f'export const {k} = {v};' for k, v in local.items())
            (root / spec(name)).write_text('\n'.join(body + [erased, '']))
        imports.append(f'import * as {name} from "{spec(name)}";')
        calls.append(f'read("{name}", {name}, q);')
    if reverse:
        imports.reverse()
    helper = """
function scalar(x:any) {
  return x === undefined ? "-" : typeof x === "number" ? String(x) : typeof x;
}
function read(id:string, m:any, ref:any) {
  // transcode is an independent missing API recorded in node-compat/gaps.tsv.
  const keys = Object.keys(m).filter(k => k !== "transcode").sort().join(",");
  const u = m.unescapeBuffer;
  const result = typeof u === "function" && u === ref.unescapeBuffer
    ? (u("a+b%21", true).toString() === "a b!" ? "a_b!" : "bad-decode") : scalar(u);
  console.log(id, keys, result, scalar(m.bytesPerElement));
}
"""
    (root / 'main.mts').write_text('\n'.join(imports + [helper] + calls) + '\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path)
    parser.add_argument('--backend', choices=['forge', 'c'], default='forge')
    args = parser.parse_args()
    modules = graph()
    wanted = list(expected(modules))
    for reverse in [False, True]:
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            generate(root, modules, reverse)
            # Node 24 can retain one path through a conflict. Report these
            # differences separately and always check tsn against the rule.
            node = subprocess.check_output(['node', 'main.mts'], cwd=root, text=True, timeout=30).splitlines()
            if len(node) != len(wanted):
                raise SystemExit('Incomplete Node reference')
            differences = [name for name, a, b in zip(modules, node, wanted) if a != b]
            print('Node differences from reachability:', differences)
            files = len(modules) - len(BUILTINS) + 1
            requests = len(modules) + sum(len(stars) for stars, _, _ in modules.values())
            build(args, root, files, requests)
            result = subprocess.check_output([root / 'main'], cwd=root, text=True, timeout=30).splitlines()
            if len(result) != len(wanted):
                raise SystemExit('Incomplete compiler output')
            for actual, expected_line in zip(result, wanted):
                if actual != expected_line:
                    raise SystemExit(f'Expected {expected_line!r}, got {actual!r}')
            print(f'{args.backend} reverse={reverse}: {len(result)} namespaces matched')


if __name__ == '__main__':
    main()
