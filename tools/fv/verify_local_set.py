"""One-step induction for the two tagged words in rt/tsn2_collfn.h.

Normal mode only. Assume the pinned empty Set constructor, built-in has and
discarded add, an unobservable receiver and a separate slot per activation.
Keys are arbitrary SameValueZero equivalence classes (including one class
for both zeros). The HOLE tag is outside that domain. No bound on traces
or table size. We assume correct equality, normalization and heap Set
operations. This does not verify emitted code, escape analysis, the GC,
diagnostic counting mode, or the implementation of the hash table.
"""
from typing import NamedTuple
import z3 as z


def check(label, *facts, expect=z.unsat):
    solver = z.Solver()
    solver.set(timeout=5000)
    solver.add(*facts)
    got = solver.check()
    if got != expect:
        raise AssertionError((label, got, expect))
    print(got, label)


Key = z.DeclareSort("Key")
Word = z.Datatype("Word")
Word.declare("hole")
Word.declare("key", ("value", Key))
Word = Word.create()
empty = z.K(Key, False)
k, q, a, b = z.Consts("k q a b", Key)
spec = z.Array("spec", Key, z.BoolSort())


class State(NamedTuple):
    heap: z.BoolRef     # s[0] != HOLE
    first: z.ExprRef    # s[1]
    table: z.ArrayRef   # heap membership, unconstrained when s[0] == HOLE
    left: z.ExprRef     # two ghost witnesses of distinct keys after promotion
    right: z.ExprRef


def valid(s, model):
    # The witnesses make needless promotion of a singleton observable here
    # even though it would preserve all subsequent membership answers.
    return z.If(s.heap,
                z.And(s.first == Word.hole, s.table == model,
                      s.left != s.right, model[s.left], model[s.right]),
                model == z.If(s.first == Word.hole, empty,
                              z.Store(empty, Word.value(s.first), True)))


def has(s, query):
    return z.If(s.heap, s.table[query],
                z.And(s.first != Word.hole, Word.value(s.first) == query))


def add(s, key, *, lose_first=False, promote_duplicate=False):
    old = Word.value(s.first)  # only relevant in the singleton case
    promote = z.And(z.Not(s.heap), s.first != Word.hole,
                    z.Or(old != key, promote_duplicate))
    heap = z.Or(s.heap, promote)
    first = z.If(heap, Word.hole, z.If(s.first == Word.hole, Word.key(key), s.first))
    seed = empty if lose_first else z.Store(empty, old, True)
    table = z.If(s.heap, z.Store(s.table, key, True),
                 z.If(promote, z.Store(seed, key, True), s.table))
    return State(heap, first, table, z.If(promote, old, s.left), z.If(promote, key, s.right))


s = State(z.Bool("heap"), z.Const("first", Word), z.Array("table", Key, z.BoolSort()), a, b)
# Construction overwrites both words, independent of the previous iteration.
reset = s._replace(heap=z.BoolVal(False), first=Word.hole)
check("new resets any slot to empty", z.Not(valid(reset, empty)))
pre = valid(s, spec)
check("has reads the reference set without a state change", pre, has(s, q) != spec[q])
after = add(s, k)
updated = z.Store(spec, k, True)
check("add preserves representation and membership", pre, z.Not(valid(after, updated)))
check("has after add at an arbitrary key", pre, has(after, q) != z.Or(spec[q], q == k))
single = z.And(z.Not(s.heap), s.first != Word.hole)
check("first key stays local", pre, z.Not(s.heap), s.first == Word.hole, after.heap)
check("duplicate leaves the singleton in place", pre, single, spec[k],
      z.Or(after.heap, after.first != s.first))
check("second distinct key promotes", pre, single, z.Not(spec[k]), z.Not(after.heap))
check("materialized set stays on heap", pre, s.heap, z.Not(after.heap))

# Negative controls. The first breaks membership. The second keeps the right
# membership but breaks the stronger two-distinct-keys invariant.
lost = add(s, k, lose_first=True)
check("missing first insertion loses a member", pre, single, z.Not(spec[k]),
      spec[q], z.Not(has(lost, q)), expect=z.sat)
early = add(s, k, promote_duplicate=True)
check("unnecessary duplicate promotion", pre, single, spec[k], early.heap,
      early.table == updated, z.Not(valid(early, updated)), expect=z.sat)
