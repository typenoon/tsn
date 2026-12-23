# Checking SCC ranks and DFS postorder spans

Run `python3 tools/fv/verify_scc.py` with `z3-solver` (tested with 5.5.0).
The [model](verify_scc.py) asks Z3 for counterexamples to 24 obligations.
Each must return `unsat`. Four examples must return `sat`. An unknown
result, a timeout or an unexpected answer fails the check.

## Rank certificate

Fix a directed graph and a total integer rank for its vertices. Assume

- Each edge `u → v` satisfies `rank(u) ≤ rank(v)`.
- Each occupied rank has one representative. For every vertex in that
  rank there is a directed walk to the representative and one back.
  Searches confined to that rank suffice.

Two vertices have equal ranks **if and only if** each can reach the
other. A walk is a finite list of vertices after its start. The empty
list stays at the start. The script generates base and step obligations
for structural induction on this list. It checks that ranks cannot
decrease along a walk and that concatenating walks preserves their
endpoints. Mutual reachability then forces equal ranks, so no strongly
connected component (SCC) can be split. For equal ranks, joining the
two walks via the shared representative gives reachability in either
direction, so distinct SCCs cannot be merged.

A vertex has a nonempty closed walk exactly when it has a self-loop
or a distinct vertex with the same rank. Take the first edge of such
a walk to get the witness. Conversely, use the self-loop or concatenate
the walks to another member and back. The outward walk to a distinct
vertex must be nonempty.

## Which later positions might be reached?

Assume a DFS postorder of the same graph. The additional DFS premise
is that each edge pointing to a larger position ends at an ancestor,
so there is a directed tree path back. Let `lo` and `hi` be the minimum
and maximum postorder positions of each rank.

For any walk from position `i` to position `j` with `i < j`, induction
on the walk yields an edge from position `p` to position `q` with
`p < j ≤ q`. The DFS premise makes the edge endpoints mutually reachable.
They are distinct and have the same rank. Thus **some nontrivial SCC
satisfies `lo < j ≤ hi`**. Marking closed spans also includes their first
positions. A singleton with a self-loop needs separate consideration
when marking all cycle members.

The target need not belong to the spanning SCC. If A visits B then C,
B imports A and C is a leaf, postorder is B, C, A. B reaches C through
A. The script checks this three-vertex example. The other three examples
show that dropping the edge order or either representative search can
admit incorrect partitions on just two vertices.

## Two ways to compute the same early-read set

Work in a single plan. Give each vertex its distinct integer position in
DFS postorder. For dynamic imports, vertices skipped because they ran at
startup are outside the plan. The startup closure has no outgoing edges,
so a walk between two retained vertices cannot pass through a skipped vertex.

* Rust marks the closed interval from the first to the last member of
  each component with at least two members.
* TypeScript marks the closed interval of each increasing edge.
* Both also mark each vertex with a self-edge.

Every increasing edge lies within a component by the DFS premise.
Conversely, take the first and last positions of a nontrivial component.
There is a walk from the first member to the last. For any position k
in the interval, cut immediately before k, except at the first position
where we cut immediately after it. The walk must cross this cut in the
increasing direction. Its crossing edge covers k, including when k is
the position of a sibling outside the component. The model checks both
implications and the induction on a walk crossing an arbitrary cut.

The TypeScript scan retains the greatest endpoint seen so far. The
current position is covered if it is at most that endpoint. Clear each
vertex's position after scanning its outgoing edges. This keeps self-edges
visible and prevents stale positions in the next plan. Only the union of
the resulting sets passes from one plan to another.

## Scope

The induction scheme and the applications of previously established
lemmas are written by hand. Z3 checks their individual proof obligations
without bounding graph size or walk length. The empty graph satisfies
the vertex statements vacuously. Only the four examples fix graph sizes.
The model assumes accurate edges, a rank for every vertex, the stated
certificate checks, DFS properties and span bounds. It does not check
graph extraction, the implementation
of traversal or certificate validation, or module execution semantics.
The span result gives a sufficient cover for forward reachability. It
does not establish which bindings are read at runtime.

## Checking the traversal premise on an actual build

`TSN_MODULE_GRAPH_CHECK` compares the Rust plans with iterative TypeScript
postorder over the same ordered adjacency and roots. Both follow one rule:
on first entry mark the vertex, visit each dependency in order, then
append the vertex. Thus a dependency that finishes later must already
be active on the current path. The path supplies the required return walk.
Equal ranks alone would allow unrelated siblings to swap places.

Startup is closed under outgoing edges. Every walk starting in it stays
inside it. Skipping those vertices during a dynamic import therefore
leaves the same sequence as deleting them after a full traversal.
A synchronous require keeps the full traversal.

`tools/test-module-graph.sh` checks the iterative implementation against
a recursive oracle on all directed graphs through four vertices with
fixed root schedules. For each prefix the oracle follows nonempty paths
from its members and checks whether they reach the current vertex.
It also checks other root and neighbor orders,
deep graphs and deliberately swapped startup and lazy answers. For a
separate end-to-end check, [125 ordered three-module graphs](module_order_cases.py)
log their side effects across startup and repeated dynamic imports.
Both Node and the linked executable must match the model's trace.
These are finite tests. The proof obligations above still assume accurate
inputs and the DFS property.

## Synchronous reentry

At a module body U, an already entered module X is still evaluating
exactly when X has a dependency path to U. A path can have length zero.
For example, if A imports B and B imports A, then B can finish its body
while A is still evaluating. At A's body a synchronous CommonJS request
for B must still fail.

Assume a fresh, synchronous DFS forest with the correct dependency
order. A component finishes immediately after its last body returns.
Let F(X) be that finish time for the component of X.

1. The first member R discovered in a component reaches all other
   members by paths inside it. All those vertices are undiscovered on
   entry to R, so they become descendants of R. Its exit time is F(X).
2. On each edge X → Y, F(Y) ≤ F(X). For distinct components, if the
   component of X is discovered first, DFS completes Y's component
   before leaving the first member of X's. If Y's is discovered first
   it must finish before X's can be discovered, since Y cannot reach X.
   The inequality extends along paths.
3. At U's body, F(U) is still in the future. If X reaches U, so is F(X).
   Conversely, if X has been entered and F(X) has yet to occur, its R
   is still on the DFS stack. U is R or a descendant of R. X thus reaches
   U through R.

If Y enters while X is active, the same argument gives F(Y) ≤ F(X).
This nesting lets the compiler keep only the observable members on a
stack and pop them together at their component's last body. The last
body can belong to an unobserved member. This argument assumes a fresh
walk without exceptions. Cache replay and exception unwinding require
separate checks.

### Checking event sequences

TypeScript groups first entries by component. At the first member's
return it emits the group's commits in reverse entry order. Rust checks
this sequence against a single pending stack. The independent small-graph
test searches for the last body reachable from each entered vertex.
It includes zero-length paths. Every member can reach its component's
last body. No member can reach a later body, by the edge inequality in
step 2. Z3 checks both claims using the rank certificate, the last-member
bounds and induction along a walk. The edge inequality and the identity
of the last member remain traversal premises.

For any fixed subset of observed members, selecting just their events
from a full trace gives the same trace as tracking only those members
throughout DFS. Keep positions in the original postorder. On entry, push
the member if selected. At a component's last body, the members to pop
are a prefix of the stack written top first, by nesting. For arbitrary
lists P and Q, Z3 checks by induction that selecting members of P followed
by Q yields the concatenation of the two selections. Thus the same pop
emits the selected commits in order and leaves the selected remainder.
Even an unobserved last member can trigger a pop. The Rust test checks
the entire sequence for every subset on three-vertex graphs with three
root schedules.

Run [check_module_reentry.py](check_module_reentry.py) with Node 24 on
PATH and a tsn compiler path, selecting `--backend forge` or `--backend c`.
It generates all 64 directed three-vertex graphs without self-edges in a
fixed dependency order, each at startup and under dynamic import. At
each body a CommonJS bridge tries to load each entered module. The test
checks all 992 calls and their order against reachability and Node,
with and without GC stress. This finite check exercises the emitted
code. It leaves asynchronous evaluation and arbitrary nesting open.
