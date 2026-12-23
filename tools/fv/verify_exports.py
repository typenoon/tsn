#!/usr/bin/env python3
"""Conditional read equivalence for finite chains of live and snapshot exports."""
import z3 as z


def check(label, *premises, expect=z.unsat):
    solver = z.Solver()
    solver.set(timeout=5000)
    solver.add(*premises)
    result = solver.check()
    if result != expect:
        raise ValueError(f"{label}: expected {expect}, got {result}")
    print(result, label)


Slot = z.DeclareSort("Slot")
Cell = z.Datatype("Cell")
Cell.declare("uninitialized")
Cell.declare("ready", ("payload", z.IntSort()))
Cell = Cell.create()
Result = z.Datatype("Result")
Result.declare("ReferenceError")
Result.declare("returns", ("value", z.IntSort()))
Result = Result.create()
# Integers are opaque value identities, including undefined and functions.
Memory = z.ArraySort(Slot, Cell)
m = z.Const("m", Memory)
x, y, w = z.Consts("x y w", Slot)


def read(cell):
    return z.If(Cell.is_ready(cell), Result.returns(Cell.payload(cell)), Result.ReferenceError)


# Build a chain from the source out to the importer. Each snapshot owns a
# separate cell. Its initializer may not have run at the time of this read.
P = z.Datatype("Chain")
P.declare("source", ("base", Slot))
P.declare("live", ("target", P))
P.declare("snapshot", ("own", Slot), ("input", P))
P = P.create()
p = z.Const("p", P)
direct = z.RecFunction("direct", P, Memory, Result)
resolve = z.RecFunction("resolve", P, Slot)
# Direct semantics forwards a read result (including a throw) over live
# links. A snapshot reads its own cell without evaluating its input again.
z.RecAddDefinition(direct, [p, m], z.If(P.is_source(p), read(m[P.base(p)]),
    z.If(P.is_live(p), direct(P.target(p), m), read(m[P.own(p)]))))
# The resolver only sees the chain. Its output can be reused across writes.
z.RecAddDefinition(resolve, [p], z.If(P.is_live(p), resolve(P.target(p)),
    z.If(P.is_snapshot(p), P.own(p), P.base(p))))


def agrees(p, m):
    return direct(p, m) == read(m[resolve(p)])


def proof():
    # Structural induction. A snapshot cuts the walk, so no hypothesis
    # about the input is needed in that case.
    check("source", z.Not(agrees(P.source(x), m)))
    check("live step", agrees(p, m), z.Not(agrees(P.live(p), m)))
    check("snapshot step", z.Not(agrees(P.snapshot(y, p), m)))
    # Instantiate the theorem for two arbitrary stores a single write apart.
    after = z.Store(m, x, z.Const("cell", Cell))
    check("other slots cannot change the result", x != resolve(p),
          agrees(p, m), agrees(p, after), direct(p, m) != direct(p, after))


def controls():
    empty = z.K(Slot, Cell.uninitialized)
    source = P.source(x)
    frozen = P.snapshot(y, source)
    distinct = z.Distinct(x, y, w)
    initial = z.Store(empty, x, Cell.ready(0))
    captured = z.Store(initial, y, Cell.ready(Result.value(direct(source, initial))))
    later = z.Store(captured, x, Cell.ready(9))
    trace = [distinct, direct(source, initial) == Result.returns(0)]
    pending = P.live(P.snapshot(w, frozen))
    check("uninitialized source and pending outer snapshot", *trace,
          agrees(P.live(source), empty), agrees(frozen, later), agrees(pending, later),
          direct(P.live(source), empty) == Result.ReferenceError,
          direct(frozen, later) == Result.returns(0),
          direct(pending, later) == Result.ReferenceError,
          expect=z.sat)
    check("snapshot treated as live", *trace,
          direct(frozen, later) == Result.returns(0),
          direct(P.live(source), later) == Result.returns(9), expect=z.sat)

    # A faulty walk stops after 64 live links and resolves the remaining
    # alias chain all the way to its source, bypassing any snapshots.
    origin = z.RecFunction("origin", P, Slot)
    z.RecAddDefinition(origin, [p], z.If(P.is_source(p), P.base(p),
        origin(z.If(P.is_live(p), P.target(p), P.input(p)))))
    fuel = z.Int("fuel")
    limited = z.RecFunction("limited", P, z.IntSort(), Slot)
    z.RecAddDefinition(limited, [p, fuel], z.If(fuel <= 0, origin(p),
        z.If(P.is_live(p), limited(P.target(p), fuel - 1),
             z.If(P.is_snapshot(p), P.own(p), P.base(p)))))
    deep = frozen
    for _ in range(72):
        deep = P.live(deep)
    check("depth fallback skips snapshot", *trace,
          resolve(deep) == y, direct(deep, later) == Result.returns(0),
          limited(deep, 73) == y, limited(deep, 64) == x,
          read(later[limited(deep, 64)]) == Result.returns(9), expect=z.sat)

    # A default function expression owns a pending slot until evaluation.
    # An early read through a cycle can distinguish premature publication.
    expr = P.live(P.source(w))
    fn = z.Int("function_identity")
    published = z.Store(empty, w, Cell.ready(fn))
    check("default function expression incorrectly hoisted",
          direct(expr, empty) == Result.ReferenceError,
          direct(expr, published) == Result.returns(fn), expect=z.sat)


if __name__ == "__main__":
    print("Z3", z.get_version_string())
    proof()
    controls()
    print("EXPORTS_PROOF_OK")
