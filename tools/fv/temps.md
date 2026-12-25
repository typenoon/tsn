# Checking scalar replacement of numeric temporaries

**A read must see the last write to that slot of this particular object.**
Initialization counts as a write. Reusing the same local for a later object
is safe only when no read can reach the old object and every new slot is
initialized before use. A number already read from the old object may live
as long as needed.

Run `python3 tools/fv/verify_temps.py` with `z3-solver` (tested with 5.5.0).
The [model](verify_temps.py) checks 14 obligations by asking for a violation
(`unsat`), then requires eight distinguishing examples (`sat`). An unknown
answer, timeout or unexpected result fails the run. The induction below
composes these checks by hand.

## What makes a site eligible?

[Inlining](../../src/inline.rs) can put a producer and its consumer in the
same function. The [planner](../../src/mir_temps.rs) proposes a fresh
allocation and a replacement for each use in that function. The
[checker](../../src/mir_temps_check.rs) scans the original instructions,
terminators and handler arguments independently of the planner's use list.
The following restrictions explain the proof premises.

- The site creates a dense numeric array, a record of distinct numeric own
  fields excluding `__proto__`, or a fixed-length built-in `Float32Array`
  or `Float64Array`. The latter two require a known constructor binding and
  matching element kind on each access. An application type annotation alone
  cannot establish these facts.
- A slot access must use that exact definition as receiver and a constant
  key identifying an existing slot. Writes take numbers. Truthiness and
  nullish tests have fixed answers for a fresh object. None of these uses
  produces another reference to the object.
- The reference cannot be passed to a call, captured, stored elsewhere,
  returned, thrown or copied into a block parameter, even on an exception
  edge. A use in another block may refer directly to the dominating
  definition. The checker excludes suspension.

[LIR lowering](../../src/lir_opt.rs) gives each accepted definition a separate
range of binary64 locals within the calling frame. Every execution of the
definition writes the full range. The selection limits of eight slots per
object and 32 per function bound the local storage cost.

## Why is reuse safe across a loop?

Fix one allocation site in one activation. Number its executions from 1.
For each possible carrier of a reference (a value, a field, a closure cell,
a handler argument), record the generation it holds from this site, or 0
for anything else. Let `root` be the defining SSA name, and `epoch` the
latest generation, initially 0. Maintain

```text
names[k] = epoch  if k = root
names[k] = 0      otherwise
```

This holds at entry. A new execution changes only the root and advances the
generation. A numeric or boolean result contributes 0. A copy along a legal
edge has a non-root source and a non-root destination, so it copies 0.
For parallel copies, apply this reasoning to each destination with the
incoming values. Unrelated instructions leave the invariant intact. Either
successor of a branch can take any number of steps before the next use.

The solver checks these steps at arbitrary names and rules out any carrier
with a positive generation less than the current one. Thus a back edge can
lead to another execution of the site without keeping an alias of its
previous object. Well-formed SSA must still guarantee that a direct use
cannot run before its definition.

## Why does every read see the right number?

Watch an arbitrary in-bounds slot `j`. Local storage is indexed by the pair
`(activation, base + j)`. Begin with arbitrary old bits. After initializing
the first `i` slots, if `j < i` its local has the initializer's value. This
is vacuous at zero. Writing slot `i` establishes the next prefix, since a
write to a different index preserves the watched slot. At the full length
the assertion holds for every valid read. Typed arrays start at positive
zero, including when there is no explicit source assignment.

For the remaining lifetime, equate the local with the result of reading
slot `j` in the reference object. A write to any index preserves this
relation. The binary32 reference stores a narrow number and widens on
read. Its local stores the widened result of rounding **at each write**.
Other slots store binary64 values. The checks use round-to-nearest,
ties-to-even and distinguish signed zeros. SMT floating-point equality
here identifies all NaNs. A separate bit-vector check compares the typed
read's self-comparison and canonical NaN selection with decoding the
exponent and fraction of any binary64 input.

A write in another activation, including synchronous reentry, cannot
change this local. A different site in the same frame uses a disjoint
range. Applying these facts at each step preserves every active caller's
slots through an arbitrary finite nested call. Frame return discards the
locals. The reference cannot survive through a return value or an alias.

## What would break the argument?

The controls model short faulty traces. They do not assert that a particular
compiler build accepts these transformations.

| Missing condition | Distinguishing observation |
| --- | --- |
| Per-activation storage | A nested call puts 9 in shared scratch and the suspended caller loses 7. |
| Initialization on every path | A skipped zero fill exposes 7 from an earlier iteration. |
| No alias on an edge | A saved reference to generation 1 must still read 7 after generation 2 starts with 9. |
| No indirect writes | An alias changes the heap value to 9 while the local remains 7. |
| Correct slot selection | A store to index 1 overwrites index 0. |
| Binary32 conversion on every store | Store 16,777,217, read it, subtract 16,777,216 and store again. The result is +0. Delayed rounding gives 1. |
| Typed read normalization | Returning raw negative NaN bits bypasses canonicalization. |
| Sign-sensitive equality | A numeric equality test would accept +0 in place of −0. |

## Limits

The name, prefix and last-write steps have no bound on loop iterations,
branch depth, activation count or mathematical slot indices. Only the
counterexamples use short fixed traces. The numeric checks use finite IEEE
formats. The argument assumes fresh allocations, non-overflowing local
indices, complete operand and edge enumeration, sound numeric predictions
and correct inlining, binding resolution and slot layout. The selected
constructors and own accesses must have no other observable effects such
as user callbacks, conversions or exceptions. Calls that do not receive
the reference cannot obtain it by an unmodeled channel.

The model does not parse the Rust compiler or generated code. It does not
verify the runtime, preservation of arbitrary NaN payloads, resource
exhaustion, GC timing, or the absence of other allocations. Exercise the
implementation separately with fresh builds, once with the default
settings and once with `TSN_V2_NO_TEMP=1`. Use `TSN_V2_STATS=1` to check
the selected site count and compare results and thrown exceptions with
the same input under Node. Static counts alone cannot show whether a site
executed.

For a literal that escapes on only some paths, see [partial escape analysis](pea.md).
