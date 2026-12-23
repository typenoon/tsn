#!/usr/bin/env python3
"""Z3 proof obligations for an SCC rank certificate on any directed graph.

A walk lists the vertices after its start. Reachability means existence
of a finite walk. All free constants below are arbitrary. No graph-size
or walk-length bound is used. This checks the mathematical rule only.
"""
import z3 as z


def check(label, *conditions, expect=z.unsat):
    solver = z.Solver()
    solver.set(timeout=5000)
    solver.add(*conditions)
    result = solver.check()
    if result != expect:
        why = solver.model() if result == z.sat else solver.reason_unknown()
        raise ValueError(f"{label}: expected {expect}, got {result} ({why})")
    print(result, label)


V, I, B = z.DeclareSort("Vertex"), z.IntSort(), z.BoolSort()
P = z.Datatype("Path")
P.declare("nil")
P.declare("step", ("head", V), ("tail", P))
P = P.create()
nil, step = P.nil, P.step
edge = z.Function("edge", V, V, B)
rank = z.Function("rank", V, I)
x, y, v, w = z.Consts("x y v w", V)
p, q = z.Consts("p q", P)
walk = z.RecFunction("walk", V, P, V, B)
cat = z.RecFunction("cat", P, P, P)
z.RecAddDefinition(walk, [x, p, y], z.If(p == nil, x == y,
    z.And(edge(x, P.head(p)), walk(P.head(p), P.tail(p), y))))
z.RecAddDefinition(cat, [p, q], z.If(p == nil, q,
    step(P.head(p), cat(P.tail(p), q))))


def ordered(x, y):
    return z.Implies(edge(x, y), rank(x) <= rank(y))


def monotone(x, p, y):
    return z.Implies(walk(x, p, y), rank(x) <= rank(y))


def compose(x, p, y, q, w):
    return z.Implies(z.And(walk(x, p, y), walk(y, q, w)),
                     walk(x, cat(p, q), w))


def induction(name, claim, *premises):
    # Structural induction on p. For step(v, p) the tail starts at v.
    check(name + " base", z.Not(claim(x, nil)))
    check(name + " step", *premises, claim(v, p), z.Not(claim(x, step(v, p))))


def paths():
    induction("ordered walk", lambda x, p: monotone(x, p, y), ordered(x, v))
    induction("concatenation", lambda x, p: compose(x, p, y, q, w))
    check("nonempty prefix", p != nil, cat(p, q) == nil)


# One representative per occupied rank. Only genuine paths are needed.
# Restricting the two searches to that rank also suffices.
root = z.Function("root", I, V)
to_root = z.Function("to_root", V, P)
from_root = z.Function("from_root", V, P)


def legs(x):
    r = root(rank(x))
    return z.And(walk(x, to_root(x), r), walk(r, from_root(x), x))


def via(x, y):
    return cat(to_root(x), from_root(y))


def joined(x, y):
    return z.Implies(rank(x) == rank(y), walk(x, via(x, y), y))


def unsplit(x, p, y, q):
    return z.Implies(z.And(walk(x, p, y), walk(y, q, x)), rank(x) == rank(y))


def components():
    # Any witnesses for mutual reachability force the ranks to agree.
    check("no split", monotone(x, p, y), monotone(y, q, x),
          z.Not(unsplit(x, p, y, q)))
    # Conversely construct an explicit walk. Swapping arbitrary x and y
    # gives its reverse direction, without reversing any directed edge.
    check("no merge", legs(x), legs(y),
          compose(x, to_root(x), root(rank(x)), from_root(y), y),
          z.Not(joined(x, y)))


def cycle(x, p):
    return z.And(p != nil, walk(x, p, x))


def another(x, y):
    return z.And(x != y, rank(x) == rank(y))


def cycles():
    # Every nonempty walk starts with step(v, p). The first edge and
    # remaining tail witness mutual reachability with v.
    check("cycle implies self edge or another member",
          cycle(x, step(v, p)), unsplit(x, step(v, nil), v, p),
          z.Not(z.Or(edge(x, x), another(x, v))))
    check("self edge gives cycle", edge(x, x), z.Not(cycle(x, step(x, nil))))
    a, b = via(x, y), via(y, x)
    check("another member gives cycle", another(x, y), joined(x, y), joined(y, x),
          compose(x, a, y, b, x), z.Implies(a != nil, cat(a, b) != nil),
          z.Not(cycle(x, cat(a, b))))


def spans():
    pos = z.Function("postorder", V, I)
    lo, hi = (z.Function(f, I, I) for f in ("lo", "hi"))
    a, b, m, n = z.Consts("a b m n", V)
    j = pos(y)

    def crosses(a, b):
        return z.And(edge(a, b), pos(a) < j, j <= pos(b))

    def early(x, p):
        return z.And(walk(x, p, y), pos(x) < j)

    some_crossing = z.Exists([a, b], crosses(a, b))
    induction("early walk crosses cut",
              lambda x, p: z.Implies(early(x, p), some_crossing))

    # DFS premise: every increasing edge x -> v ends at an ancestor.
    # q witnesses the directed tree path from that ancestor back to x.
    dfs = z.Implies(z.And(edge(x, v), pos(x) < pos(v)), walk(v, q, x))
    # lo and hi enclose every position of the indicated rank.
    bounds = z.And(lo(rank(x)) <= pos(x), pos(v) <= hi(rank(v)))
    # A nontrivial component covers j. Membership of y is unnecessary.
    covered = z.Exists([m, n], z.And(another(m, n), lo(rank(m)) < j, j <= hi(rank(m))))
    check("crossing edge spans target", crosses(x, v), dfs, bounds,
          unsplit(x, step(v, nil), v, q), z.Not(covered))
    check("early target covered", early(x, p), z.Implies(early(x, p), some_crossing),
          z.ForAll([a, b], z.Implies(crosses(a, b), covered)), z.Not(covered))

    # DFS at A visits B then C. B imports A and C is a leaf. Postorder
    # B,C,A puts C between the members of {A,B}. B can reach C via A.
    # Here x=B, y=C, v=A. Restrict the model to these three vertices.
    check("leaf outside the spanning component",
          z.ForAll([a], z.Or(a == x, a == y, a == v)),
          z.ForAll([a, b], edge(a, b) == z.Or(z.And(a == x, b == v),
                    z.And(a == v, z.Or(b == x, b == y)))),
          pos(x) == 0, pos(y) == 1, pos(v) == 2,
          rank(x) == 0, rank(v) == 0, rank(y) == 1, lo(0) == 0, hi(0) == 2,
          lo(1) == 1, hi(1) == 1, early(x, step(v, step(y, nil))), covered,
          ordered(v, x), ordered(x, v), ordered(v, y), expect=z.sat)


def exposure():
    # A bit in the union of closed edge intervals is also in the union
    # of SCC intervals. Self-edges contribute the same bit on both sides.
    pos = z.Function("postorder", V, I)
    k, cut = z.Ints("position cut")
    a, b = z.Consts("a b", V)

    def covers(a, b):
        return z.And(pos(a) <= k, k <= pos(b))

    dfs = z.Implies(z.And(edge(x, y), pos(x) < pos(y)), walk(y, q, x))
    check("edge interval implies component interval",
          edge(x, y), covers(x, y), x != y, pos(x) != pos(y), dfs,
          unsplit(x, step(y, nil), y, q), z.Not(z.And(another(x, y), covers(x, y))))

    # For the converse use an arbitrary cut, independent of the endpoint
    # of the path. This includes positions strictly inside the interval.
    def crosses(a, b, j):
        return z.And(edge(a, b), pos(a) < j, j <= pos(b))

    def bridge(x, p, j):
        return z.Implies(z.And(walk(x, p, y), pos(x) < j, j <= pos(y)),
                         z.Exists([a, b], crosses(a, b, j)))

    induction("walk crosses arbitrary cut", lambda x, p: bridge(x, p, cut))
    # At the left endpoint cross the cut immediately AFTER it. Otherwise
    # cross the cut immediately BEFORE k. Positions are integers.
    j = z.If(pos(x) == k, k + 1, k)
    check("component interval implies edge interval",
          another(x, y), pos(x) < pos(y), covers(x, y),
          joined(x, y), bridge(x, via(x, y), j),
          z.Not(z.Exists([a, b], z.And(edge(a, b), covers(a, b)))))


def evaluation():
    # Within one walk let finish be the last body position in each SCC.
    # DFS finishes a dependency's component no later than its importer's.
    pos = z.Function("postorder", V, I)
    finish = z.Function("finish", I, I)
    last = z.Function("last", I, V)

    def end(u):
        return finish(rank(u))

    def bound(u, path):
        return z.Implies(walk(u, path, y), end(y) <= end(u))

    induction("component finish along a walk", bound,
              z.Implies(edge(x, v), end(v) <= end(x)))
    check("no reachable body after component finish",
          pos(y) <= end(y), walk(x, p, y), bound(x, p), pos(y) > end(x))
    r = last(rank(x))
    check("last body is reachable",
          rank(r) == rank(x), pos(r) == end(x), joined(x, r),
          z.Not(z.And(walk(x, via(x, r), r), pos(r) == end(x))))

    # Stack top first. Committing a component removes a prefix. Selecting
    # members before the pop or on the emitted events gives the same order.
    keep = z.Function("keep", V, B)
    select = z.RecFunction("select_members", P, P)
    z.RecAddDefinition(select, [p], z.If(p == nil, nil,
        z.If(keep(P.head(p)), step(P.head(p), select(P.tail(p))), select(P.tail(p)))))
    induction("project pending stack across component pop",
              lambda _, prefix: select(cat(prefix, q)) == cat(select(prefix), select(q)))


def controls():
    # Exact two-vertex graphs x,y without self edges. Between distinct
    # vertices reachability is just the direct edge. Choose x as the
    # representative when tied and each vertex itself when ranks differ.
    xy, yx = edge(x, y), edge(y, x)
    tied = rank(x) == rank(y)
    mismatch = tied != z.And(xy, yx)
    tests = {"edge order": z.And(ordered(x, y), ordered(y, x)),
             "outward path": z.Implies(tied, xy),
             "return path": z.Implies(tied, yx)}
    for drop in tests:
        check("counterexample without " + drop, x != y, mismatch,
              *(rule for k, rule in tests.items() if k != drop), expect=z.sat)


if __name__ == "__main__":
    print("Z3", z.get_version_string())
    paths()
    components()
    cycles()
    spans()
    exposure()
    evaluation()
    controls()
    print("SCC_PROOF_OK")
