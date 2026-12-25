#!/usr/bin/env python3
"""Check one induction step for the local rules in guarded.md."""
import z3 as z


def check(name, *facts, want=z.unsat):
    s = z.Solver()
    s.set(timeout=5000)
    s.add(*facts)
    actual = s.check()
    if actual != want:
        raise ValueError(f"{name}: expected {want}, got {actual}")
    print(actual, name)


# A single activation and site. A full record is represented by its
# generation (>0), null by 0, undefined by -1. The optimized marker is
# 1 (true) for a record, and the original tag otherwise.
generation, tag, epoch, index, length, slot, other = z.Ints(
    "generation tag epoch index length slot other")
present = generation > 0
marker = tag == 1
correct = z.And(generation >= -1, tag == z.If(present, 1, generation),
                z.Implies(present, epoch == generation))
check("truth test", correct, marker != present)
check("nullish test", correct, (tag <= 0) != (generation <= 0))
check("destructuring sees a present record", correct, marker, generation <= 0)
check("no read of a retired generation", correct, marker, epoch != generation)
check("absence cannot take a field edge", generation <= 0, correct, marker)

# Each slot is an opaque boxed JS value (including references and -0).
# The relation holds for every valid index, used here at the observed one.
I = z.IntSort()
values = z.Array("fields", I, I)
old = z.Array("old", I, I)
updated = z.Array("updated", I, I)
valid = z.And(index >= 0, index < length)
for n in range(1, 9):
    init = old
    for j in range(n):
        init = z.Store(init, j, values[j])
    check(f"complete initialization ({n})", length == n, valid, init[index] != values[index])
check("another slot cannot change a read", index != other,
      z.Store(values, other, slot)[index] != values[index])
check("guarded projection", correct, marker, valid, updated[index] == values[index],
      z.Or(epoch != generation, updated[index] != values[index]))

# Iterator input is dense, immutable, private, and has the same length.
# Its cursor is wholly owned by one record. At the end no slot is read.
cursor, pos, size = z.Ints("cursor pos size")
same = z.And(cursor == pos, size == length, length >= 1, cursor >= 0)
check("iterator exhaustion", same, (cursor >= length) != (pos >= size))
check("iterator step", same, cursor < length, updated[cursor] == values[cursor],
      z.Or(updated[pos] != values[cursor], cursor + 1 != pos + 1))
plain, custom_observer, materialize = z.Bools("plain custom_observer materialize")
check("only a heap copy reaches user code", z.Implies(plain, z.Not(custom_observer)),
      materialize == z.Not(plain), custom_observer, z.Not(materialize))

check("counterexample: missing guard", correct, generation == 0, epoch > 0, want=z.sat)
check("counterexample: incomplete initialization", length == 2, index == 1,
      z.Store(old, 0, values[0])[index] != values[index], want=z.sat)
check("counterexample: wrong key", index == 0, other == 1, values[index] != values[other], want=z.sat)
check("counterexample: escaped alias", correct, marker, other > 0, other < epoch,
      other != generation, want=z.sat)
check("counterexample: overridden iterator without a copy", z.Not(plain),
      custom_observer, z.Not(materialize), want=z.sat)
