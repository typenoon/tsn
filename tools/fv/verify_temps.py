#!/usr/bin/env python3
"""Check the per-definition and per-slot induction in temps.md."""
import z3 as z


def check(label, *terms, expect=z.unsat):
    solver = z.Solver()
    solver.set(timeout=5000)
    solver.add(*terms)
    actual = solver.check()
    if actual != expect:
        detail = solver.reason_unknown() if actual == z.unknown else solver.model()
        raise ValueError(f"{label}: expected {expect}, got {actual}: {detail}")
    print(actual, label)


# One site in one activation. Name values are object generations for
# this site, or 0 for anything else. Include every possible alias carrier.
I = z.IntSort()
root, dest, src, observer, epoch, retired = z.Ints("root dest src observer epoch retired")
names = z.Array("names", I, I)


def private(env, generation, name):
    return env[name] == z.If(name == root, generation, 0)


def lifetime():
    empty = z.K(I, 0)
    check("no object before entry", z.Not(private(empty, 0, observer)))
    # An allocation rebinds the sole root. A scalar result cannot alias it.
    fresh = z.Store(names, root, epoch + 1)
    check("definition replaces only the root", private(names, epoch, observer),
          z.Not(private(fresh, epoch + 1, observer)))
    scalar = z.Store(names, dest, 0)
    check("scalar result", dest != root, private(names, epoch, observer),
          z.Not(private(scalar, epoch, observer)))
    # Includes each component of a parallel copy, read from the incoming env.
    edge = z.Store(names, dest, names[src])
    check("edge without root", src != root, dest != root,
          private(names, epoch, src), private(names, epoch, observer),
          z.Not(private(edge, epoch, observer)))
    check("no read of a retired generation", 0 < retired, retired < epoch,
          private(names, epoch, observer), names[observer] == retired)


# Reference slots are indexed from 0. Optimized locals have an offset in
# their activation. SMT equality distinguishes +0 from -0 and identifies NaNs.
F32, F64 = z.Float32(), z.Float64()
zero = z.fpPlusZero(F64)
x = z.FP("x", F64)
address = z.Datatype("Address")
address.declare("local", ("frame", I), ("offset", I))
address = address.create()
locals_ = z.Array("locals", address, F64)
frame, other, base, start, n, length, i, j = z.Ints("frame other base start n length i j")
at = address.local(frame, base + j)
valid = z.And(0 <= j, j < n)
access = z.And(0 <= i, i < n)


def narrow(v):
    return z.fpToFP(z.RNE(), v, F32)


def widen(v):
    return z.fpToFP(z.RNE(), v, F64)


def storage():
    # Build one fresh literal or a zero-filled typed array, starting with
    # arbitrary old bits. The prefix invariant concerns just the watched slot.
    initial = z.Array("initial", I, F64)
    typed = z.Bool("typed")

    def value(k):
        return z.If(typed, zero, initial[k])

    def prefix(mem, k):
        return z.Implies(j < k, mem[at] == value(j))

    check("empty prefix", valid, z.Not(prefix(locals_, 0)))
    step = z.Store(locals_, address.local(frame, base + i), value(i))
    check("initialize one slot", valid, access, prefix(locals_, i),
          z.Not(prefix(step, i + 1)))
    check("all reads initialized", valid, prefix(locals_, n), locals_[at] != value(j))
    check("binary32 starts at positive zero", widen(z.fpPlusZero(F32)) != zero)

    for label, ty, encode, decode in [
        ("number", F64, lambda v: v, lambda v: v),
        ("binary32", F32, narrow, widen),
    ]:
        # Keep the reference in its actual precision and widen on read.
        # The local always holds a binary64 value, converted at store time.
        obj = z.Array("obj_" + label, I, ty)
        reference = z.Store(obj, i, encode(x))
        lowered = z.Store(locals_, address.local(frame, base + i),
                          widen(narrow(x)) if ty == F32 else x)
        check(label + " last write", valid, access, locals_[at] == decode(obj[j]),
              lowered[at] != decode(reference[j]))

    foreign = z.Store(locals_, address.local(other, start + i), x)
    check("nested activation", other != frame, foreign[at] != locals_[at])
    check("disjoint live sites", valid, 0 <= i, i < length,
          z.Or(base + n <= start, start + length <= base), foreign[at] != locals_[at])


def typed_bits(raw):
    # The reference discards every NaN payload on a typed element load.
    exponent = z.Extract(62, 52, raw)
    fraction = z.Extract(51, 0, raw)
    nan = z.BitVecVal(0x7FF8000000000000, 64)
    expected = z.If(z.And(exponent == 2047, fraction != 0), nan, raw)
    value = z.fpBVToFP(raw, F64)
    actual = z.If(z.fpEQ(value, value), raw, nan)
    return expected, actual


def controls():
    # Short, concrete distinguishing traces. These are models of faulty
    # transformations, not claims that a released compiler performs them.
    a, b = z.FPVal(7, F64), z.FPVal(9, F64)
    old = z.Store(locals_, at, a)
    nested = z.Store(old, address.local(other, start + i), b)
    check("shared scratch on reentry: 7 becomes 9", other == frame, start == base, i == j,
          nested[at] != old[at], expect=z.sat)
    skip = z.Bool("skip")
    incomplete = z.If(skip, old, z.Store(old, at, zero))
    check("branch skips zero fill: stale 7", skip, incomplete[at] != zero, expect=z.sat)

    # A back edge, exception handler or captured cell saves generation 1.
    first = z.Store(z.K(I, 0), root, 1)
    carried = z.Store(first, dest, first[root])
    second = z.Store(carried, root, 2)
    heap = z.Store(z.Store(z.K(I, zero), 1, a), 2, b)
    reused = z.Store(old, at, b)
    check("edge alias reads generation 1 after generation 2", dest != root,
          heap[second[dest]] != reused[at], expect=z.sat)
    check("unseen store through alias changes current object", dest != root,
          z.Store(heap, carried[dest], b)[first[root]] != old[at], expect=z.sat)
    check("wrong slot: neighboring write clobbers 7", n == 2, i == 1, j == 0,
          z.Store(old, address.local(frame, base + i - 1), b)[at] != old[at], expect=z.sat)

    # Store 2^24 + 1, read, subtract 2^24 and store again. Rounding
    # only at the end yields 1, whereas rounding at each store yields 0.
    value, pivot = z.FPVal(16777217, F64), z.FPVal(16777216, F64)
    each = widen(narrow(z.fpSub(z.RNE(), widen(narrow(value)), pivot)))
    late = widen(narrow(z.fpSub(z.RNE(), value, pivot)))
    check("delayed Float32 rounding: +0 becomes 1", each == zero,
          late == z.FPVal(1, F64), each != late, expect=z.sat)
    raw = z.BitVecVal(0xFFF8000000000000, 64)
    check("raw typed load retains negative NaN bits", typed_bits(raw)[0] != raw, expect=z.sat)
    check("sign-blind zero test", x == z.fpMinusZero(F64), z.fpEQ(x, zero),
          widen(narrow(x)) != zero, expect=z.sat)


if __name__ == "__main__":
    print("Z3", z.get_version_string())
    lifetime()
    storage()
    ref, lowered = typed_bits(z.BitVec("raw", 64))
    check("canonical typed read bits", ref != lowered)
    controls()
    print("TEMPS_PROOF_OK")
