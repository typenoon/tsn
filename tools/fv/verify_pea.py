#!/usr/bin/env python3
"""Local simulation for one partially escaped literal in one activation.

Positive integers are logical identities under a fresh allocation renaming.
Token 0 is the internal undefined marker. Values are opaque JS values,
including references. Heap rows are either known own data or arbitrary.
Equality of heaps includes previously published objects. A hidden fresh
row may differ until first exposure. An outside operation is coupled by
its inputs and a shared arbitrary choice, including effects on throws.

Assume evaluated SSA inputs, unobservable allocation, no hidden aliases
while virtual, correct edge/slot selection and ordinary literal semantics.
This checks the local transition rules, not the compiler's recognition,
CFG construction, JS runtime, garbage collector or generated code.
"""
from typing import NamedTuple
import z3 as z


def check(label, *facts, expect=z.unsat):
    solver = z.Solver()
    solver.set(timeout=5000)
    solver.add(*facts)
    got = solver.check()
    if got != expect:
        detail = solver.reason_unknown() if got == z.unknown else (
            solver.model() if got == z.sat else "no witness")
        raise ValueError(f"{label}: expected {expect}, got {got}: {detail}")
    print(got, label)


I = z.IntSort()
V = z.DeclareSort("Value")
Slots = z.ArraySort(I, V)
Row = z.Datatype("Row")
Row.declare("data", ("values", Slots), ("size", I), ("array", z.BoolSort()))
Row.declare("unknown", ("opaque", I))
Row = Row.create()
Heap = z.ArraySort(I, Row)
Effect = z.Datatype("Effect")
Effect.declare("step", ("after", Heap), ("value", V), ("throws", z.BoolSort()),
               ("retains", z.BoolSort()), ("trace", I))
Effect = Effect.create()
get = z.Function("get", Heap, I, I, I, Effect)
use = z.Function("use", Heap, I, I, Effect)
number = z.Function("number", I, V)

obj, choice, key, n, other = z.Ints("obj choice key n other")
array, published = z.Bools("array published")
inputs = z.Const("inputs", Slots)
initial = Row.data(inputs, n, array)
ref = z.Const("reference", Heap)
bounds = z.And(obj > 0, n >= 0)


class State(NamedTuple):
    token: z.ArithRef
    mem: z.ArrayRef


s = State(z.Int("token"), z.Const("lowered", Heap))


def valid(h, seen, t):
    return z.If(t.token == 0,
                z.And(z.Not(seen), h == z.Store(t.mem, obj, initial)),
                z.And(t.token == obj, h == t.mem))


pre = z.And(bounds, valid(ref, published, s))


def ensure(t):
    return State(z.If(t.token == 0, obj, t.token),
                 z.If(t.token == 0, z.Store(t.mem, obj, initial), t.mem))


# -1 represents the property "length" only. An element at index n is
# outside the literal even on an array. A changed row may run arbitrary JS.
def own(row):
    return z.And(Row.is_data(row),
                 z.Or(z.And(key >= 0, key < Row.size(row)),
                      z.And(key == -1, Row.array(row))))


def fast(h):
    value = z.If(key == -1, number(n), inputs[key])
    return Effect.step(h, value, False, False, 0)


def read(h, receiver):
    row = h[receiver]
    value = z.If(key == -1, number(Row.size(row)), Row.values(row)[key])
    return z.If(own(row), Effect.step(h, value, False, False, 0),
                get(h, receiver, key, choice))


def expose():
    first = ensure(s)
    check("ensure reconstructs the exact heap and identity", pre,
          z.Or(first.mem != ref, first.token != obj))
    again = ensure(first)
    check("ensure twice preserves the object", pre,
          z.Or(again.mem != first.mem, again.token != first.token))
    original = use(ref, obj, choice)
    lowered = use(first.mem, first.token, choice)
    seen = z.Or(published, Effect.retains(original))
    updated = State(first.token, Effect.after(lowered))
    check("exposure agrees on effects, retention and exceptions", pre,
          z.Or(original != lowered, z.Not(valid(Effect.after(original), seen, updated))))
    next_use = ensure(updated)
    check("repeat exposure after arbitrary mutation preserves identity and heap",
          pre, z.Or(next_use.token != obj, next_use.mem != Effect.after(original)))
    check("witness: a first exposure can retain, mutate and throw", pre,
          s.token == 0, Effect.throws(original), Effect.retains(original),
          Effect.after(original)[obj] != initial, expect=z.sat)


def reads():
    original = read(ref, obj)
    lowered = z.If(s.token == 0, fast(s.mem), read(s.mem, s.token))
    updated = State(s.token, Effect.after(lowered))
    seen = z.Or(published, Effect.retains(original))
    mismatch = z.Or(*(f(original) != f(lowered) for f in
                      (Effect.value, Effect.throws, Effect.retains, Effect.trace)),
                    z.Not(valid(Effect.after(original), seen, updated)))
    for label, slot in [("own field or dense element", key >= 0),
                        ("array length", key == -1)]:
        check(label + " before or after exposure", pre, own(initial), slot, mismatch)
    changed = z.Const("changed", Row)
    check("unrelated write or mutation via a published alias", pre,
          z.Or(other != obj, published),
          z.Not(valid(z.Store(ref, other, changed), published,
                      State(s.token, z.Store(s.mem, other, changed)))))


def merge():
    left = z.Bool("left")
    h = z.Const("other_ref", Heap)
    seen = z.Bool("other_seen")
    t = State(z.Int("other_token"), z.Const("other_mem", Heap))
    joined = State(z.If(left, s.token, t.token), z.If(left, s.mem, t.mem))
    check("join takes the token from the incoming edge", pre, valid(h, seen, t),
          z.Not(valid(z.If(left, ref, h), z.If(left, published, seen), joined)))
    wrong = State(z.If(left, t.token, s.token), joined.mem)
    check("swapping incoming tokens loses an exposed mutation", pre, published,
          left, valid(h, seen, t), t.token == 0, own(initial), key == 0,
          ensure(wrong).mem[obj] != ref[obj], expect=z.sat)


def lifetime():
    check("definition starts virtual", bounds,
          z.Not(valid(z.Store(s.mem, obj, initial), False, State(0, s.mem))))
    # At redefinition an unexposed old object becomes unreachable. Erase
    # only its reference row. A previously observed row must be preserved.
    retired = z.If(s.token == 0, z.Store(ref, obj, s.mem[obj]), ref)
    check("retirement preserves all observable rows", pre,
          z.Or(retired != s.mem, z.And(z.Or(other != obj, published),
                                      retired[other] != ref[other])))
    fresh = z.Const("fresh", Row)
    check("loop reentry uses a fresh identity and preserves retained objects",
          pre, 0 < other, other <= obj, z.Or(other != obj, published),
          z.Store(s.mem, obj + 1, fresh)[other] != ref[other])


def controls():
    check("stale token on reentry aliases the previous generation", pre,
          published, ensure(s).token != obj + 1, expect=z.sat)
    check("rematerialization clobbers a retained write", pre, published,
          z.Store(s.mem, obj, initial)[obj] != ref[obj], expect=z.sat)
    update = z.Const("update", V)
    changed = Row.data(z.Store(inputs, key, update), n, array)
    alias_write = z.Store(ref, obj, changed)
    check("virtual read after untracked alias write returns stale data",
          pre, s.token == 0, own(initial), key == 0,
          Effect.value(read(alias_write, obj)) != Effect.value(fast(s.mem)), expect=z.sat)
    check("wrong own slot", pre, s.token == 0, n >= 2, key == 0,
          Effect.value(read(ref, obj)) != inputs[1], expect=z.sat)
    check("out-of-bounds read can miss a prototype exception", pre, array,
          s.token == 0, key == n, Effect.throws(read(ref, obj)),
          z.Not(Effect.throws(fast(s.mem))), expect=z.sat)
    check("stale array length after exposure", pre, published, array, key == -1,
          ref[obj] == Row.data(inputs, n + 1, True),
          Effect.value(read(ref, obj)) != Effect.value(fast(s.mem)), expect=z.sat)
    check("discarding a real getter loses a throwing effect", pre, published,
          own(initial), Effect.throws(read(ref, obj)),
          Effect.trace(read(ref, obj)) != Effect.trace(fast(s.mem)), expect=z.sat)


if __name__ == "__main__":
    print("Z3", z.get_version_string())
    lifetime()
    expose()
    reads()
    merge()
    controls()
    print("PEA_PROOF_OK")
