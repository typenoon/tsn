#!/usr/bin/env python3
"""Check fast-loop guard and transition models. See fast_loops.md for scope."""

from itertools import product

import z3 as z


def check(name, counterexample, *, mutant=False):
    s = z.Solver()
    s.set(timeout=30000)
    s.add(counterexample)
    result = s.check()
    if result == z.unknown:
        raise SystemExit(f"{name}: unknown ({s.reason_unknown()})")
    if result != (z.sat if mutant else z.unsat):
        raise SystemExit(f"{name}: unexpected {result} {s.model() if result == z.sat else ''}")
    print(f"{result} {name}", end="")
    if mutant:
        m = s.model()
        for d in sorted((d for d in m if d.arity() == 0), key=str):
            val = m[d]
            if z.is_bv_value(val):
                val = hex(val.as_long())
            print(f" {d}={val}", end="")
    print(flush=True)


def guards():
    # rt/tsn2_opt.h. Keep the original payload, even for signaling NaNs.
    bits = z.BitVec("bits", 64)
    x = z.fpBVToFP(bits, z.Float64())
    limit = z.FPVal(float(2**63), z.Float64())
    in_range = z.And(x >= -limit, x < limit)
    # Masked CVTTSD2SI. Never rely on SMT's unspecified invalid fp.to_sbv.
    minimum = z.BitVecVal(-(2**63), 64)
    j = z.If(in_range, z.fpToSBV(z.RTZ(), x, z.BitVecSort(64)), minimum)
    back = z.fpSignedToFP(z.RNE(), j, z.Float64())
    shadow = bits == z.fpToIEEEBV(back)  # tsn2_numr on a finite double
    index = z.fpEQ(x, back)
    integral = z.And(in_range, z.fpEQ(x, z.fpRoundToIntegral(z.RTZ(), x)))
    neg_zero = bits == 1 << 63
    old = z.And(index, z.Or(j != 0, z.Extract(63, 63, bits) == 0))
    check("shadow vs old x86", shadow != old)
    check("shadow spec", shadow != z.And(integral, z.Not(neg_zero)))
    check("index spec", index != integral)
    check("invalid conversion rejected", z.And(z.Not(in_range), z.Or(index, shadow)))
    check("sentinel collision", z.And(j == minimum, shadow != z.fpEQ(x, -limit)))

    # tsn2p_jbig uses unsigned addition and a logical shift, not abs(j).
    bound = 1 << 51
    small = z.LShR(j + bound, 52) == 0
    check("shadow plus !jbig", z.And(shadow, small) != z.And(
        integral, z.Not(neg_zero), x >= -float(bound), x < float(bound)))
    n = z.BitVec("length", 32)
    length = z.ZeroExt(32, n)
    fits = z.And(index, z.ULT(j, length))
    spec = z.And(integral, x >= 0.0, x < z.fpUnsignedToFP(z.RNE(), n, z.Float64()))
    check("numeric key in uint32 length", fits != spec)

    check("mutant numeric shadow", index != shadow, mutant=True)
    check("mutant reject sentinel", z.And(shadow, j == minimum), mutant=True)
    check("mutant bitwise index", z.And(shadow, z.ULT(j, length)) != spec, mutant=True)
    check("mutant signed bound", z.And(index, j < length) != spec, mutant=True)


def reduced_sums():
    # The entry compares a binary64 value with a positive uint32 modulus
    # before truncation. Cover the whole envelope of possible initial values.
    f = z.Float64()
    x = z.FP("initial", f)
    allowed = z.And(x >= 0.0, x < z.FPVal(2**32 - 1, f))
    converted = z.fpToUBV(z.RTZ(), x, z.BitVecSort(32))
    roundtrip = z.fpEQ(x, z.fpUnsignedToFP(z.RNE(), converted, f))
    integral = z.fpEQ(x, z.fpRoundToIntegral(z.RTZ(), x))
    check("remainder entry conversion", z.And(allowed, roundtrip != integral))

    # Integer induction step. A quotient in {0, 1} and a remainder in [0,d)
    # uniquely specify the Euclidean division of a nonnegative dividend.
    q, step, d = z.Ints("accumulator step divisor")
    bounds = z.And(1 <= d, d < 2**32, 0 <= q, q < d, 0 <= step, step <= d)
    total = q + step
    result = z.If(total >= d, total - d, total)
    valid = z.And(0 <= total, total < 2**33, 0 <= result, result < d,
                  z.Or(total == result, total == d + result))
    check("one subtraction restores the bound", z.And(bounds, z.Not(valid)))

    # The reduction selects the original dividend when it is below d.
    # In particular, preserve -0. Equality with d must produce positive zero.
    zero, den = z.FPs("zero den", f)
    reduced = z.If(zero >= den, z.fpSub(z.RNE(), zero, den), zero)
    check("remainder signed zeros", z.And(den >= 1.0, den < 2**32,
          z.Or(z.And(z.fpIsZero(zero), reduced != zero),
               z.And(z.fpEQ(zero, den), reduced != z.fpPlusZero(f)))))

    check("mutant step exceeds divisor", z.And(1 <= d, d < 2**32,
          0 <= q, q < d, step == d + 1, result >= d), mutant=True)
    check("mutant unchecked remainder reset", z.And(1 <= d, d < 2**32,
          q == d, 0 <= step, step <= d, result >= d), mutant=True)
    check("mutant subtract only above divisor", z.And(bounds,
          z.If(total > d, total - d, total) >= d), mutant=True)


def checked_steps():
    # The first read can replace the small-range test, not the exact
    # shadow conversion in guards(). No bound on j before the read.
    j = z.BitVec("j", 64)
    length = z.ZeroExt(32, z.BitVec("length", 32))
    read = z.ULT(j, length)

    def number(i):
        return z.fpSignedToFP(z.RNE(), i, z.Float64())

    step = z.fpAdd(z.RNE(), number(j), z.FPVal(1, z.Float64()))
    exact = z.And(0 <= j, j < j + 1, j + 1 <= length, step == number(j + 1))
    check("checked unit step", z.And(read, z.Not(exact)))
    check("mutant increment before read", z.And(
        j == 2**53, j + 1 != j, step == number(j)), mutant=True)

    # Either outcome of the comparison can be taken. The two successor
    # intervals [lo, mid) and [mid + 1, hi) are both strict subsets.
    lo, hi = (z.ZeroExt(32, x) for x in z.BitVecs("lo hi", 32))
    total = lo + hi
    mid = total >> 1
    floor = z.And(2 * mid <= total, total < 2 * (mid + 1))
    shrinks = z.And(lo <= mid, mid < mid + 1, mid + 1 <= hi)
    check("shrinking interval", z.And(lo < hi, z.Not(z.And(total < 2**33, floor, shrinks))))
    check("mutant reuse first read bound", z.And(
        lo == 0, hi == 3, length == 2, mid < length, mid + 1 < hi,
        ((mid + 1 + hi) >> 1) >= length), mutant=True)


def ranges():
    # range(), rising() and M<h> in src/emit_c_fast.rs. Mathematical
    # integers assume lin() really describes the index, with no wrap.
    start, i, a, b, na, nb = z.Ints("start i a b na nb")
    limit = z.If(na - a < nb - b, na - a, nb - b)
    lengths = z.And(0 <= na, na < 2**32, 0 <= nb, nb < 2**32)
    entry = start >= -z.If(a < b, a, b)
    valid = z.And(0 <= i + a, i + a < na, 0 <= i + b, i + b < nb)
    check("two hoisted accesses", z.And(lengths, entry, i >= start, i < limit, z.Not(valid)))
    check("mutant descending back edge", z.And(
        lengths, entry, i == start - 1, i < limit, z.Not(valid)), mutant=True)

    # bounded(d): a completed indexed turn and a small step, or a fresh
    # independently small initializer. A direct outer header shadow is
    # already bounded. Its transfer need not follow any indexed turn.
    step, off, init = z.Ints("step off init")
    indexed = z.And(0 <= i + off, i + off < 2**32, -(2**40) <= off, off <= 2**40)
    reset = z.Bool("reset")
    next_i = z.If(reset, init, i + step)
    valid_step = z.And(indexed, -1024 <= step, step <= 1024)
    check("inner header after indexed step or reset", z.And(
        z.If(reset, z.Abs(init) <= 2**51, valid_step),
        z.Abs(next_i) > 2**51))
    check("mutant unchecked reset", z.And(
        valid_step, z.Abs(next_i) > 2**51), mutant=True)


def index_floor():
    # index_tails in src/emit_c_fast.rs. Write x = q*d + r and the
    # rounded quotient as q + (r + error)/d. Eliminate q entirely.
    x, d, r = z.Ints("x d r")
    error = z.Real("scaled_error")
    operands = z.And(0 <= x, x < 2**32, 1 <= d, d < 2**31, 0 <= r, r < d)
    rounding = z.And(z.Abs(error) * 2**53 <= x, z.Implies(r == 0, error == 0))
    changed = z.Or(r + error < 0, r + error >= d)
    check("exit floor preserves integer quotient", z.And(operands, rounding, changed))

    # Lower precision can actually cross the upper boundary. Both inputs
    # are exact binary32 numbers and the exact remainder is 6.
    f = z.Float32()
    rounded = z.fpDiv(z.RNE(), z.FPVal(33554436, f), z.FPVal(7, f))
    check("mutant binary32 exit quotient", z.And(
        operands, x == 33554436, d == 7, r == x % 7,
        error == 7 * z.fpToReal(rounded) - x, changed), mutant=True)


def nested():
    # Model one eligible middle loop with a root it can hoist. 'covers'
    # is the outcome of rebuilding the outer copy, after pruning children.
    outer_root, child_range, covers = z.Bools("outer_root child_range covers")
    first, second = z.Bools("first_B second_B")
    length = z.Int("length_B")
    a0, a1, b0, b1 = z.BitVecs("a0 a1 b0 b1", 16)
    assumptions = z.And(0 <= length, length <= 2,
                        z.Implies(outer_root, first == second),
                        z.Implies(z.Or(child_range, z.Not(outer_root)), z.Not(covers)))

    # Two groups, three probes each. A is the destination. An OOB read
    # yields undefined|0 and can replace the table on the ordinary path.
    replace = z.Bool("replace_on_miss")

    def walk(mode):
        dst0, dst1 = a0, a1
        total = 0
        cached = first
        outer_live = covers
        for group, table in enumerate((first, second)):
            # The next outer header also has to re-enter after a side exit.
            reload = z.Not(outer_live)
            outer_live = covers
            if mode == "stale group" and group:
                reload = False
            for i in (0, 1, 0):
                cached = z.If(reload, table, cached)
                dst0 += 1
                ordinary = z.If(table, z.If(i < length, (b0, b1)[i], 0), (dst0, dst1)[i])
                if mode == "ordinary":
                    hit = z.Or(z.Not(table), i < length)
                    key = ordinary
                else:
                    # If the outer copy absorbed m, an exit may leave only
                    # ordinary code until the next group.
                    active = z.Or(z.Not(covers), outer_live)
                    hit = z.And(active, z.Or(z.Not(cached), i < length))
                    outer_live = z.And(outer_live, hit)
                    if mode == "replay prefix":
                        dst0 += z.If(z.And(active, z.Not(hit)), z.BitVecVal(1, 16), z.BitVecVal(0, 16))
                    # A miss resumes before the read, using the live table.
                    value = z.If(cached, (b0, b1)[i], (dst0, dst1)[i])
                    key = z.If(hit, value, ordinary)
                total += z.ZeroExt(16, key)
                # Conditional inner store can affect the next probe.
                dst1 = z.If(key & 1 == 1, key, dst1)
                # A slow block can assign A before the next p<m>.
                table = z.If(z.And(table, i >= length, replace), False, table)
                reload = False if mode == "stale exit" else z.Not(hit)
        return dst0, dst1, total

    expected = walk("ordinary")
    for mode in ("fast", "stale group", "stale exit", "replay prefix"):
        mismatch = z.Or(*(x != y for x, y in zip(expected, walk(mode))))
        query = z.And(assumptions, mismatch)
        if mode == "fast":
            # Enumerate just the finite control choices before bit-blasting.
            # The four 16-bit cell values stay symbolic in every case.
            flags = (outer_root, child_range, covers, first, second, replace)
            paths = []
            for n in range(3):
                for values in product((False, True), repeat=len(flags)):
                    subst = list(zip(flags, map(z.BoolVal, values)))
                    path = z.substitute(query, (length, z.IntVal(n)), *subst)
                    paths.append(z.simplify(path))
            query = z.Or(*paths)
        check(f"bounded walk / {mode}", query, mutant=mode != "fast")


if __name__ == "__main__":
    print("Z3", z.get_version_string())
    guards()
    reduced_sums()
    checked_steps()
    ranges()
    index_floor()
    nested()
