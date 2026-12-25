# Temporary arrays across calls

The C backend can place a small, fresh array in the caller's frame when
every reader finishes synchronously. A later literal can use the same
space as soon as the earlier one is dead on all paths. The original
TypeScript can stay as it is.

```ts
/** @tsnBorrow row */
function span(row: readonly number[]) {
    return row[2] - row[0];
}
```

The optional JSDoc tag asks the compiler to check a named parameter of
the unspecialized body. It issues a warning if it cannot prove the
property. With `TSN_V2_STATS=1` the example reports that the input must
be a fresh dense array of length at least three. Shorter arrays might
run a prototype getter and expose the receiver. The compiler checks
each actual argument again when selecting storage.

Place the tag on its own JSDoc line immediately above a function or
method, or above a single variable initialized by an arrow or function
expression. Checks apply to compiled bodies. A declaration file alone
supplies no proof. Returning the array, capturing it, saving it, writing
to it or using an unbounded index fails this check. Some safe programs
also receive warnings. For example, the checker does not follow a
forwarded argument through another call. The tag has no effect on
optimization, even if a warning is ignored.

## How to inspect a build

Run `tsn audit --all --temps entry.ts` to see the storage decisions after
inlining. `BorrowArray` indicates direct readers. `GuardedArray` means the
method is checked at run time, with a heap copy for other callees.
Inlining or earlier scalar replacement can remove a candidate entirely.
Set `TSN_V2_BORROW=0` to disable these two optimizations while keeping
the diagnostics. Forge retains its existing allocation path.

## What makes a slot reusable

1. For a requested direct callee, count every read of the unique lowered
   parameter. Only length, constant indices and the source of the
   synchronous typed array copy primitive qualify. The largest index sets
   the required minimum length. Values read from the array may outlive
   it. No reader receives an alias to the fresh container through those
   values.
2. Count the caller's uses separately. Every reference to a candidate
   literal must occur in a proven argument position. Edge arguments,
   including handler arguments, count too. SSA values forwarded through a
   merge or captured by a closure fail this rule. The current limit is
   1 through 8 elements, 16 candidates and two additional frame slots
   per function.
3. For a dynamic two-argument `.set`, check the method body's source
   parameter and compare the resolved entry with that exact method at
   run time. A different target receives a new heap array. A throwing
   getter skips the copy and the call. A single call site in a loop can
   run multiple times on one literal, so the argument must have one
   static use and be dead at all successors of the call block.
4. Walk instructions backwards from the union of live sets at normal
   and exceptional successors. On each allocation, record conflicts
   with the other live candidates. Assign the same storage only to
   nonconflicting sites. Each execution initializes the slot afresh.
   Recursion gets its own frame. The conservative collector may retain
   element references until overwrite or return.

The planning pass lowers each requested reader body once per build.
The caller's unit fingerprint includes the relevant bounds and guarded
entry. Persisted units can therefore be reused after unrelated edits.
Changing a bound or losing a reader proof changes the caller's key.
The compiler recomputes these small summaries and the annotation checks
before looking up the units.

## Verification scope

`src/lir_borrow.rs` contains the use checker, interference analysis and
Rust regression tests. `tests/v2/v2_opt_164_borrow.ts` exercises recursion,
exceptions, method replacement and repeated identity. `verify_borrow.py`
uses Z3 to check local implications and find witnesses when premises are
removed. The model assumes correct use enumeration, control-flow edges,
method identity and runtime array semantics. It does not verify the
compiler or collector end to end.
