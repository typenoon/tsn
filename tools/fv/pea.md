# Partial escape of array and record literals

A branch can hand a local value to a callback, even when most calls
only read it. For example, consider this function.

```ts
function sum(n: number, save: boolean, keep: (p: number[]) => void) {
    const p = [n, n + 1];
    if (save) keep(p);
    return p[0] + p[1];
}
```

The [MIR pass](../../src/mir_pea.rs) keeps the two initial values. When
`save` is false the sum uses them directly. When `save` is true the
callback receives an ordinary array. It may keep it, change its contents
or throw. The return expression then uses normal JavaScript reads on
that array, including any effects of property access.

## Invariant and transfer rules

For each dynamic execution of a candidate definition, the original
program has one fresh object. Before any operation can observe that
object, the new program can represent it with its evaluated inputs and
an internal undefined marker. Otherwise the marker is replaced by the
unique corresponding object. Its contents can be arbitrary.

1. Literal inputs are already SSA values. They stay at their original
   evaluation points, with the original order, side effects and exceptions.
   Only dense array prefixes and distinct, ordinary, non-index record
   keys qualify. The pass excludes `__proto__`. Neither constructors nor
   dynamic definitions of properties qualify as initial slot values by
   virtue of their declared types.
2. A read may use an input only if the receiver is this definition and
   the key names an initialized own data slot. Array length also qualifies.
   Numeric array keys must be exact in-range integers. String indices
   must be canonical. Computed keys with conversions, missing properties,
   writes, calls, comparisons, captures, stores, throws and returns of
   the object all require a real object. The first such operation builds
   the literal from the original values and receives the same reference
   in every operand. Later operations reuse it.
3. Backward liveness stops at the definition. Forward propagation starts
   there with the virtual state. Each block that needs identity leaves
   in the real state. All other blocks propagate their incoming states.
   Union at a join and iteration to a fixed point account for loops.
   A path back to the definition starts a new lifetime, even when an
   older object is still reachable elsewhere.
4. An edge into a live block that may have a real object carries an
   extra argument. Each predecessor supplies its current marker or
   object. A mixed block checks this argument before reading or creating
   the object. A read rejoins using the original result as a block
   parameter. A real read retains its source and exception edge. Multiple
   exposures in one iteration cannot recreate the object.
5. For a short return expression with several reads and pure virtual or
   pure real incoming edges, we can direct edges to separate copies.
   The block has no parameters or successors. The copy has fresh local
   definitions and a renamed return operand. Each execution takes exactly
   one copy, preserving the order of arithmetic, conversions and throws.

These rules give an induction over executed instructions and edges.
It assumes well-formed SSA, ordinary literal allocation with no observable
allocation effect, and a fresh identity correspondence. Original inputs
can be references. Their referents remain shared and mutable. The pass
introduces no raw pointers, reusable global storage or changes to the GC.

## Scope and diagnostics

The current limits are eight initial slots, eight direct reads and four
possible first materializations per definition. At most four literals
among the first sixteen reachable candidates in a function are rewritten.
The pass skips module initializers, suspension, local exception handlers,
references carried directly in block arguments, and unreachable definitions.
A same-value source alias already folded by SSA is fine. A path through
an unknown operation must first create the object. Selection requires a
possible bypass and a possible virtual read. Correlated conditions can
make a syntactic bypass unreachable at runtime. A loop-carried array
whose only virtual reads are length checks can require a real object
on the very first iteration. The pass skips that pattern when a
length check on the cycle would need a mixed-state guard.

The pass runs after borrow checks and built-in patch discovery, before
the first prediction solve. In particular, prototype patches through
`Object.assign` still refer to the original literal during discovery.
The unit cache hashes the rewritten MIR and prediction facts. No annotation
can authorize the rewrite.

- `tsn audit --temps --all --format json entry.ts` reports `temp-guarded`
  with `PartialArray` or `PartialRecord`. Inlining can produce several
  reports for one source location.
- `TSN_V2_STATS=1` counts rewritten definitions before inlining.
  `TSN_V2_PEA_DUMP=1` prints their functions and value IDs. These are
  static counts. They do not measure allocations or GC activity.
- `TSN_V2_PEA=0` disables this pass. `TSN_V2_NO_TEMP=1` disables the
  broader family. A path that always exposes the object may pay extra
  branches or incur code size costs without saving any allocations.

## Reproduction and limits

Run `python3 tools/fv/verify_pea.py` with z3-solver.
`python3 tools/fv/verify_pea_flow.py` enumerates three-block graphs
and compares a separate execution walk to the abstract state masks,
including loop resets and repeated exposure.
`python3 tools/fv/check_pea.py /path/to/tsn` checks audit
decisions, prototype patch recognition, cold and warm cache behavior,
a change that forces immediate exposure, restoration, and unreachable
code when proofs are disabled. The Rust tests and
[Node differential fixture](../../tests/v2/v2_opt_166_partial_escape.ts)
exercise the implementation.

The [Z3 model](verify_pea.py) checks local heap and identity transitions
under the stated premises. It also requires witnesses for deliberately
incorrect transformations, including swapped incoming references, stale
lengths, repeated creation and lost exceptions. A timeout, unknown result
or unexpected answer fails the check. The model assumes correct slot
selection and control flow. It does not verify MIR recognition, SSA
construction, the generated machine code, runtime or GC.
