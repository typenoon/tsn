# Guarded temporary lifetimes

Run `python3 tools/fv/verify_guarded.py` with z3-solver. The script checks
local implications and requires distinguishing examples for broken rules.
The control-flow argument below connects the local checks. The solver
does not verify Rust, generated C, the runtime, or a complete program.

## A guarded optional result

Fix one activation and one accepted literal in [MIR](../../src/mir_optional.rs).
Its only outgoing reference is the last instruction of a block jumping
directly to a merge. At this position every other incoming edge supplies
null or undefined. The transformed function sends boxed true for the
literal and preserves both absent values. Each literal evaluation stores
all field values in private boxed locals before the jump. No field
expression moves, so an exception during field evaluation still leaves
before the result becomes visible.

At each visit to the merge either the original value is absent and the
locals are unobservable, or the locals contain all fields of the current
generation. This holds on entry and every back edge by the incoming-edge
check. No old value is read between initializing the locals and the jump.
There is just one permitted guard on the merge argument. Cut its present
edge and traverse from both entry and the merge, including exceptional
successors. No read or destructuring coercion may be reachable. Hence
each one requires the most recent visit to have taken the present edge.
A later definition must return through the same merge to reach any read.
SSA dominance applies also to the one allowed coercion result. The checker
rejects any other reference transfer, including handler arguments.

The guard has the same truth or nullish result on both representations.
On the present path the coercion accepts either value. Each replaced read
selects a distinct, existing own data property of the original literal.
Values are copied, including references. The referent is never copied.
Calls and recursion get separate frames. This relies on SSA validity,
complete operand enumeration, built-in coercion semantics, boxing,
GC root scanning and the usual [lowering assumptions](temps.md).
The frame may retain an earlier field during an absent iteration.

## Dense arrays

A full numeric literal has a stable own length because accepted writes
target existing indices only. Exact decimal spellings of those indices
name the same properties. The planner and checker exclude length writes,
out-of-bounds slots and noncanonical strings.

The separate [C iteration pass](../../src/lir_iter.rs) inspects final LIR
after the iterator frame budget and pair folding. It accepts a dense
literal immediately followed by its sole use, a frame iterator. Each use
of that iterator is a step, value read, next-or-undefined or close.
The counts include exceptional edges. No earlier iterator can remain
observable after a new execution of the pair. Resumable functions are
excluded. The parent array stays private even when an element escapes.
GC must scan the frame and keep all element values live.

With an ordinary array iterator, copying the same sequence of references
to the frame preserves length, cursor state and element reads. Holes
would allow a prototype getter to receive the array and are excluded.
The method lookup must be free of user code. On an unexpected miss the
runtime first copies the dense sequence to a fresh heap array. Since no
other reference exists, this is the first identity any user code can see.
The generic iterator protocol then owns that reference. This reasoning
assumes the existing intrinsic step and close semantics. It does not
cover changes to the iterator prototype's own next or return methods.
