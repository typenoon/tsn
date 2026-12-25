#!/usr/bin/env python3
"""The flat prefix rule in lir_cat.rs, per UTF-16 code unit.

Show both directions of the mismatch test for every possible mismatch
position. Length checks are independent of the units and are performed
before either read. The driver models mathematical indices under the
C helper's bounds. Conversion and method selection are separate premises.
"""
import z3 as z


def check(name, *facts, want=z.unsat):
    s = z.Solver()
    s.set(timeout=5000)
    s.add(*facts)
    actual = s.check()
    if actual != want:
        raise ValueError(f"{name}: expected {want}, got {actual}")
    print(actual, name)


a, b, n, i = z.Ints("a b n i")
valid = z.And(a >= 0, b >= 0, a < 256, b < 256, n >= 0, n < 2**32)
fits = a + b <= n
check("length sum fits uint32_t", valid, a + b >= 2**32)
check("length guard", valid, fits != z.And(a <= n, b <= n - a))
check("first read", valid, fits, 0 <= i, i < a, i >= n)
check("second read", valid, fits, 0 <= i, i < b, a + i >= n)
unit = z.BitVecSort(16)
s, x, y = [z.Array(k, z.IntSort(), unit) for k in ("s", "x", "y")]
whole = z.And(i >= 0, i < a + b, s[i] != z.If(i < a, x[i], y[i - a]))
first = z.And(i >= 0, i < a, s[i] != x[i])
second = z.And(i >= a, i - a < b, s[i] != y[i - a])
check("mismatch iff a part differs", valid, fits, whole != z.Or(first, second))
check("second coordinate", valid, fits, 0 <= i, i < b,
      z.substitute(second, (i, a + i)) != (s[a + i] != y[i]))
check("counterexample if second comparison starts at zero", valid, fits,
      a == 1, b == 1, n == 2, s[0] == x[0], s[1] == y[0], s[0] != y[0],
      want=z.sat)
check("counterexample without length guard", valid, a == n, b > 0,
      s[a] == y[0], want=z.sat)
