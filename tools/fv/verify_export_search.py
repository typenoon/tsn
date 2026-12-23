#!/usr/bin/env python3
"""Check a bounded model of export_in's resolve set and cross-query cache."""
import z3 as z


# A vertex is a (module, name) pair after type erasure and precedence.
# 0..2 forward, 3 and 4 identify distinct public bindings, 5..7 are empty.
# Five positions allow every order of the destinations, including repeats.
vertices = range(3)
rows = [[z.BitVec(f'dest_{i}_{k}', 3) for k in range(5)] for i in vertices]
cached = [z.Bool(f'cached_{i}') for i in vertices]
missing, first, second, conflict = [z.BitVecVal(k, 2) for k in range(4)]


def reachability(slot):
    # A shortest path uses at most two nonterminal edges, even with loops.
    def points(i, target):
        return z.Or(*[dest == target for dest in rows[i]])

    terminal = [points(i, slot) for i in vertices]
    reachable = terminal
    for _ in range(len(vertices) - 1):
        reachable = [z.Or(terminal[i], *[z.And(points(i, j), reachable[j]) for j in vertices])
                     for i in vertices]
    return reachable


def discrepancy(root, expected, *, cache_partial=False, first_wins=False, drop_conflicts=False):
    # Assume any correctly populated subset of the cache. An ambiguous
    # result must never have been published, even as a miss.
    known = list(cached)
    hit = list(expected)
    seen = [z.BoolVal(False) for _ in vertices]
    repeated = z.BoolVal(False)

    def merge(old, new):
        if first_wins:
            return z.If(old == missing, new, old)
        if drop_conflicts:
            new = z.If(new == conflict, missing, new)
        return z.If(old == missing, new,
                    z.If(z.Or(new == missing, old == new), old, conflict))

    def visit(i, requested, ancestors):
        nonlocal repeated
        old = z.If(z.And(requested, known[i]), hit[i], missing)
        search = z.And(requested, z.Not(known[i]))
        repeated = z.Or(repeated, z.And(search, seen[i]))
        if i in ancestors:
            return old
        enter = z.And(search, z.Not(seen[i]))
        seen[i] = z.Or(seen[i], enter)
        found = old
        for dest in rows[i]:
            follow = z.And(enter, found != conflict)
            value = z.If(dest == 3, first, z.If(dest == 4, second, missing))
            for j in vertices:
                child = visit(j, z.And(follow, dest == j), ancestors + (i,))
                value = z.If(dest == j, child, value)
            found = z.If(follow, merge(found, value), found)
        publish = z.And(enter, found != conflict)
        if ancestors and not cache_partial:
            publish = z.And(publish, z.Not(repeated))
        known[i] = z.Or(known[i], publish)
        hit[i] = z.If(publish, found, hit[i])
        return found

    result = visit(root, z.BoolVal(True), ())
    wrong_cache = [z.And(known[i], z.Or(hit[i] == conflict, hit[i] != expected[i])) for i in vertices]
    return z.Or(result != expected[root], *wrong_cache)


def check(name, expected, *facts):
    solver = z.Solver()
    solver.set(timeout=30000)
    solver.add(*facts)
    actual = solver.check()
    if actual != expected:
        raise ValueError(f'{name}: wanted {expected}, got {actual}')
    print(actual, name)


if __name__ == '__main__':
    print('Z3', z.get_version_string())
    # Reference: collect the defining bindings reachable from the root.
    reference = [z.If(a, z.If(b, conflict, first), z.If(b, second, missing))
                 for a, b in zip(reachability(3), reachability(4))]
    valid = [z.Implies(cached[i], reference[i] != conflict) for i in vertices]
    for root in vertices:
        check(f'lookup and cache preservation from {root}', z.unsat, *valid, discrepancy(root, reference))

    def reject(label, edges, **mutation):
        graph = [dest == value for row, values in zip(rows, edges)
                 for dest, value in zip(row, values + [5] * (len(row) - len(values)))]
        check(label, z.sat, *graph, *[z.Not(c) for c in cached], discrepancy(0, reference, **mutation))

    reject('publishing a partial miss in a two-module cycle', [[1, 3], [0], []], cache_partial=True)
    reject('selecting the first of two different bindings', [[3, 4], [], []], first_wins=True)
    reject('treating a nested conflict as missing', [[1, 3], [3, 4], []], drop_conflicts=True)
    print('EXPORT_SEARCH_OK')
