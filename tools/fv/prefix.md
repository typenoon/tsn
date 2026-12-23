# Checking early publication of a module image

Run `python3 tools/fv/verify_prefix.py` with `z3-solver` (tested with 5.5.0).
The [model](verify_prefix.py) asks Z3 for counterexamples to eight
obligations. Each must return `unsat`. One example of a valid late use
and eleven counterexamples with weaker assumptions must return `sat`.
An unknown result, a timeout or an unexpected answer fails the check.

## Excluding early access

Consider moving a group of module stores from the end of initializer
`k` to startup. Include every slot and initialization flag that can
differ between the two runs. Assume

- Initializers run synchronously in order. Every external step in the
  original run before publication comes from some root `init[i]` with
  `0 ≤ i ≤ k` by a finite chain of `FuncObj`, `MakeClosure`, `CallDirect`
  or `EvalMods` references. A root can act directly.
- Each function has a lower bound `lo` on its earliest root. Check
  `lo(init[i]) ≤ i` and `lo(v) ≤ lo(u)` for every reference `u → v`.
- Mark every external function that can read or write a moved slot,
  including accesses to temporal dead zone (TDZ) and evaluation flags.
  Only the initializer's private computation and publication are exempt.
  Other functions in the same module count as external.

If **every marked function has `lo(f) > k`**, no such access occurs in
the original prefix. Structural induction on the reference chain gives
`lo(f) ≤ i ≤ k` for any function that runs there. Strict inequality in
the check excludes callbacks during `k` itself. Writes matter even if
the initializer stores `undefined`. If an earlier callback writes `7`,
moving that reset to startup leaves `7` in the slot.

## The first observable difference

Initially the runs agree on public state, including control flow, the
shared heap, observable history, pending errors and external choices.
The private slots hold `old` in the original run and `new` in the eager
run. Assume that dispatch and the decision to attempt an access depend
only on public state. An ordinary step without an attempt uses only
public state and leaves private slots unchanged.

Induct on the length of the external prefix. Each run chooses its next
function independently. Equal public states give the same function and
the same decision to attempt an access. A first difference in public
state or a change to either private image would therefore require an
attempt in the original run. The graph check excludes it. This covers
a function object if calling it first requires fetching it through a
protected slot. A host registry that can dispatch it directly or a
method installed on a shared object can break the assumptions.

If the original initializer silently publishes **exactly `new`** once
at the boundary, the full states now agree. For several publication
points, account for every outstanding difference at each boundary.

## Computing the image is a separate obligation

For example, let the entry import A and then print `A.y`. A imports B
for side effects. B imports A's hoisted function `set` and calls it
before A's body runs. A contains

```js
export function set() { x = 7; }
var x;
export const y = x;
```

The declaration `var x;` leaves the earlier write intact, so `y` is
`7`. An evaluator assuming `undefined` before the first local store
would compute the wrong image even if nobody accesses `y` early.
The input `x` may have no store in the image at all. A local load of
a mutable slot before its first local store needs an independent value
proof or a fallback to runtime evaluation.

## Scope

The induction arguments are written by hand. Z3 checks individual
obligations for arbitrary finite paths and prefixes. The model assumes
complete references and use marking, private construction, preserved
object identity and a silent publisher. It excludes concurrency,
observable allocation effects and resource exhaustion. It does not
verify the compiler's MIR analysis, static evaluator or generated code.
