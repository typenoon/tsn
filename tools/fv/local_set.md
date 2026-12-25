# A private Set with one inline key

Both backends can keep the state of a fresh Set in two tagged words until
a second distinct key arrives. The optimization requires no source change.
It does not cover arbitrary collections, user constructors or generic calls.

## Why the receiver can disappear

The compiler checks final specialized LIR in [lir_set.rs](../../src/lir_set.rs).

1. The constructor and new target are the same pinned global Set. The
   argument list is empty. The runtime installs the constructor before user
   modules run, with an immutable own prototype property. Creating an
   empty Set runs no iterable, getter or user callback.
2. Every read must be the receiver of an already specialized one-argument
   `has` or `add`. These operations already require the relevant built-in
   methods to be intact under the compilation's pin or seal rules. A
   separate method load followed by argument evaluation does not qualify.
   No use may observe an `add` result, which would expose the receiver.
3. The checker counts each operand occurrence, including edge arguments,
   exceptional transfers and terminators. It compares their total with
   the number of qualifying receiver positions. For example, `s.add(s)`
   has two reads but only one receiver. Passing an alias through a block
   parameter, escaping into a closure or returning the Set also fails.
4. A slot belongs to one construction site in one synchronous activation.
   Reentry has its own frame. Reexecuting the construction resets both
   words. SSA dominance and the absence of aliases, including loop-carried
   arguments, exclude a later read of an earlier instance. Suspended
   functions do not qualify. At most eight sites per function use slots.

The function's cache fingerprint includes the enabling decision. Its
ordinary inputs include the body and call predictions. An annotation
cannot supply missing facts. The audit reports `LocalSet` as a conditional
allocation decision after LIR lowering.

## Representation and transition argument

In normal operation [the runtime](../../rt/tsn2_collfn.h) maintains these
states. HOLE is an internal sentinel outside the domain of JS keys.

| Table word | First-key word | Contents |
| --- | --- | --- |
| HOLE | HOLE | Empty |
| HOLE | Key | The single key, with negative zero normalized to positive zero |
| Tagged Set | HOLE | The ordinary table, containing at least two distinct keys |

Construction overwrites the slot with the empty state. A first insert
stores the canonical key. An equal insert is a no-op. Equality uses
SameValueZero, including NaN and both signs of zero. A second distinct
key creates one ordinary Set, inserts the original key with the existing
table primitive and adds the new key. No user operation is replayed.
Further inserts use the same table. A query reads membership in the state
above. The program can observe neither insertion order nor receiver identity
through the accepted operations. The two words are ordinary roots for the
conservative stack scanner. The runtime never hands out a pointer to them.
A last key or a promoted Set can remain rooted until reuse or frame exit.

With `TSN2_CLOSED_COUNT=1`, the runtime permits otherwise rejected prototype
writes for diagnostics. An optimized site then creates a real receiver at
construction and looks up the current method on every call. This keeps its
identity even when a getter saves it or a replacement method throws.
Default restrictions on changes to built-ins remain in effect.

## Reproducible checks

Run these commands from the repository root with a built compiler and
Python's `z3-solver` package available.

```sh
python3 tools/fv/verify_local_set.py
python3 tools/fv/check_local_set.py /path/to/tsn
```

The [model](verify_local_set.py) asks Z3 for a violation at construction,
on an arbitrary transition from a valid state and on an arbitrary query.
Together these prove the representation invariant by induction over
finite traces, assuming the constructor, equality classes and heap table
operations above. Two negative controls omit the original key and promote
on a duplicate. Both must produce a counterexample. The model covers
ordinary mode. It assumes correct analysis, runtime primitives, code
generation and GC. The [compiler check](check_local_set.py) separately
checks actual emission, diagnostics and warm cache reuse after edits.
[Runtime regression](../../tests/v2/v2_opt_165_local_set.ts) exercises
membership, promotion, recursion, loop reset, exceptions and escape.
