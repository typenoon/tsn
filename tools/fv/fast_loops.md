# Checking fast-loop integer guards and nested exits

Run both checks from the repository root with Python 3. The solver needs the `z3-solver` package (tested with 5.5.0). The native check needs Linux x86-64, GCC with UBSan, Node 24, a matching tsn build and its type roots.

```sh
python3 tools/fv/verify_fast_loops.py
STAGE0=target/release/tsn bash tools/fv/check_fast_loops.sh
```

The solver asks for an input that violates each property. The sixteen checks should return `unsat`. The fifteen deliberately incorrect variants should return `sat` with witnesses. A timeout, an unexpected result, or an unknown answer fails the check. The models are handwritten. Recheck their assumptions when the helpers or the loop selection rules change.

## Scope of the checks

- **Seven binary64 properties.** [The guards](../../rt/tsn2_opt.h) convert with masked SSE2 truncation toward zero. We model invalid conversions explicitly as the signed minimum and the round trip as nearest, ties to even. This covers all 64-bit inputs, including NaN payloads, and assumes the default floating-point environment. The integer shadow preserves the distinction between +0 and −0. A numeric array index accepts either zero. The solver also checks the shadow's small range and the unsigned comparison with a uint32 length. The portable fallback has different bounds and is outside this model.
- **Three checks for a running remainder.** The entry range makes the unsigned 32-bit cast safe and the round trip tests integrality. Each copied back edge carries the same remainder of `q + step` with integer inputs `0 ≤ q < d`, `0 ≤ step ≤ d` and a positive uint32 divisor `d`. The sum is below 2³³, so binary64 addition and the optional subtraction are exact. The integer model checks the quotient and the restored range. A separate binary64 check covers both signs of zero and a sum equal to the divisor. These checks assume the emitter verifies the view kind and bounds, checks each re-entry and uses only proven steps. Negative controls allow an excessive step, an unchecked reset and a strict comparison.
- **Two integer implications.** Given a nondecreasing counter, two invariant array lengths and linear indices without wraparound, the entry floor and shared upper bound imply both accesses are valid. A completed indexed iteration with an offset of magnitude at most 2⁴⁰ and step of magnitude at most 1,024 stays within the modeled bound of ±2⁵¹. Reinitialization needs its own bound, which can come directly from a checked outer header shadow without an intervening array access. These checks assume that [loop analysis](../../src/emit_c_fast.rs) identified the roots, offsets and transitions correctly.
- **One bounded comparison.** Compare a fast and ordinary walk over two groups of three probes. The model covers a table aliasing the destination, another table of length zero to two, changing the table on a miss, an increment before the read and a conditional write afterwards. We enumerate six boolean choices and three lengths while leaving four 16-bit cells symbolic. An outer copy can absorb the middle loop only with an invariant root and no tighter child range. This abstracts selected transitions, without modeling arbitrary nesting, the complete control-flow graph or code generation.

The negative controls distinguish a few easy-to-miss cases. A numeric round trip alone loses the sign of zero. Rejecting every conversion that produces the hardware sentinel also rejects the valid number −2⁶³. In the bounded walk, reusing a stale table or replaying an increment after an exit changes the observable result.

## What does one checked turn establish?

**Counter.** For any int64 shadow `j` and uint32 length `n`, a successful unsigned test `(uint64_t)j < n` implies `0 ≤ j < j + 1 ≤ n`. The increment is exact in both int64 and binary64. A read before arithmetic can supply this bound on every turn. Entry still needs a bit-exact round trip, including rejection of −0. Before the read, even an exact input such as 2⁵³ can lose the increment in binary64.

**Search.** For uint32 bounds `lo < hi`, the sum is below 2³³, so both the sum and its half are exact in binary64. With `mid = (lo + hi) >> 1`, we have `lo ≤ mid < mid + 1 ≤ hi`. Either choice of `[lo, mid)` or `[mid + 1, hi)` keeps both bounds in range and strictly reduces the width. The array length is independent. With length 2, the first read in `[0, 3)` at index 1 fits, but the next read in `[2, 3)` at index 2 fails.

These are arithmetic checks. They assume the compiler uses the guarded values and takes the stated steps on every back edge.

## When can an exit use integer division?

For an exact uint32 index `x` and a positive int32 constant `d`, the optimized exit may replace `Math.floor(x / d)` with the unsigned quotient. Other users still get the original floating-point quotient. The exit needs an exact integer copy including the sign of zero. An array index check alone would admit negative zero.

Write `x = q*d + r` with integer remainder `0 ≤ r < d`. Write the rounded quotient as `q + (r + e)/d`. The entire floor check is

```text
0 ≤ r + e < d
```

The model assumes binary64 round-to-nearest. Every nonzero quotient here is normal, so the scaled rounding error satisfies `|e| ≤ x / 2⁵³`. If the remainder is zero, the integer quotient fits exactly and `e = 0`. Z3 checks the inequality for every admissible remainder and error. The negative control uses actual binary32 division. Rounding 33,554,436 / 7 to binary32 gives 4,793,491, one above the integer quotient.

This lemma assumes the operands meet the bounds. The compiler checks the index on entry to the exit block and requires a positive constant divisor. The native fixture checks that the integer exit is present and exercises negative zero and a failed second store.

## Native checks

[shadow_guard.c](shadow_guard.c) decodes sign, exponent and fraction independently and calls the actual helpers on 16,384 boundary patterns and one million deterministic bit patterns. UBSan applies to that guard test. The script then runs seven TypeScript inputs with fast loops on and off in independent IR caches, checks for fast-loop labels in generated C, and compares each program's stdout with Node. The C builds use `-ffp-contract=off` and runtime verification.

For `v2_opt_tagged_counter.ts` and `v2_fast_interval.ts`, [trace_fast_loops.py](trace_fast_loops.py) also instruments a temporary copy of the emitted C. It looks for one matching shadow, update and guarded load sequence per fixture. Each traced run must complete a fast load and later take the same unsigned bounds exit without re-entering the loop, while still matching Node. This samples two emitted paths. It does not verify general control flow or side-exit recovery.

## Which value reaches a store on a loop exit?

**For every incoming edge, the optimized and ordinary stores must read the same source.**

An inner loop can exit directly to an outer header. Say the inner loop saved an exact integer copy of `v0`. The exit assigns `v0 ← v37`. The ordinary store reads the new `v0`, so using the saved copy would store the wrong number when the old value was 11 and `v37` was 22.

The compiler checks this property during emission without a solver. [EdgeCopies](../../src/emit_c.rs) pairs destinations with sources once, in parallel. Each source refers to the state *before* any writes. A swap therefore takes one lookup per destination. [The fast loop](../../src/emit_c_fast.rs) can reuse an exact, unchanged live-in at a shared exit only if all incoming copies preserve its source. Otherwise it reads the current value.

[The independent checker](verify_exit_stores.py) reads generated C. It gives each source an arbitrary one-bit label. Let `A` be the labels before the copies and `B` the labels afterwards. For each fast store and incoming edge Z3 checks

```text
label(fast operand) = B[ordinary operand]
```

A saved integer reads its label from `A`. A current variable reads from `B`. One bit suffices because any two different sources can be assigned different labels. A mismatch shows which two sources diverge. Replay the TypeScript fixture to establish that the edge is reachable with different values.

```sh
work=$(mktemp -d)
TSN_V2_CACHE="$work/cache" TSN_V2_FAST=1 TSN_OUT="$work/exit.c" \
  target/release/tsn build tests/v2/v2_ta_receiver_tail.ts
python3 tools/fv/verify_exit_stores.py "$work/exit.c"
```

The regression should exercise both reassigned parameters and valid snapshots. The checker accepts the emitter's simple branch and parallel copy forms. Unsupported shapes or zero matching edges fail the check. It assumes the entry guard established an exact, unchanged snapshot and the numeric conversion and array view are valid. It checks value provenance on successful stores. Bounds, exception behavior, reachability and the rest of the generated program need separate checks.
