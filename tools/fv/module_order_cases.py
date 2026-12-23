"""Generate the execution trace for tools/test-module-graph.sh.

Each of three modules can name neither, either, or both of the other two
in either order. Pack the 5**3 ordered graphs into one compilation. Enter
through vertex 0 at startup, then 2 and 1 through separate dynamic imports.
The observable trace spans all three plans, including their overlap.
"""
from itertools import product
from pathlib import Path
import sys


def choices(u):
    a, b = [v for v in range(3) if v != u]
    return [(), (a,), (b,), (a, b), (b, a)]


def generate(root):
    graphs = list(product(*(choices(u) for u in range(3))))
    seen = set()
    trace = []

    def visit(g, u):
        if (g, u) in seen:
            return
        seen.add((g, u))
        for v in graphs[g][u]:
            visit(g, v)
        trace.append(f'f{g}_{u}')

    def write(name, lines):
        (root / f'{name}.mts').write_text('\n'.join(lines) + '\n')

    for g, graph in enumerate(graphs):
        for u, row in enumerate(graph):
            name = f'f{g}_{u}'
            lines = ['export {};']
            for j, v in enumerate(row):
                op = 'export * from' if (j + g + u) % 2 else 'import'
                lines.append(f'{op} "./f{g}_{v}.mts";')
            if row and g % 3 == 0:
                lines.append(f'import "./f{g}_{row[0]}.mts";')
            write(name, lines + [f'console.log("{name}");'])

    for u, name in [(0, 'main'), (2, 'second'), (1, 'last')]:
        lines = []
        for g in reversed(range(len(graphs))):
            lines.append(f'import "./f{g}_{u}.mts";')
            visit(g, u)
        lines.append(f'console.log("{name}");')
        trace.append(name)
        if name == 'main':
            lines.extend(['async function load() {', '  await import("./second.mts");',
                          '  await import("./last.mts");', '  await import("./second.mts");',
                          '  console.log("done");', '}', 'load();'])
        write(name, lines)
    trace.append('done')
    if len(graphs) != 125 or len(trace) != 379 or len(set(trace)) != len(trace):
        raise ValueError('incomplete module order fixture')
    (root / 'expected').write_text('\n'.join(trace) + '\n')


if __name__ == '__main__':
    generate(Path(sys.argv[1]))
