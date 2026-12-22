// The small-graph oracle follows the recursive rule directly. Visit each
// module once and append it after its dependencies, in declaration order.
import { EarlyReads, EvaluationOrder } from "../components.ts";

function visit(deps: number[][], u: number, seen: boolean[], out: number[]): void {
  if (seen[u]) return;
  seen[u] = true;
  for (const v of deps[u]) visit(deps, v, seen, out);
  out.push(u);
}

function compare(planner: EvaluationOrder, deps: number[][], roots: number[],
                 skipStartup: boolean, startup: number[]): number[] {
  const seen = new Array<boolean>(deps.length).fill(false);
  const full: number[] = [];
  for (const root of roots) visit(deps, root, seen, full);
  // Dynamic imports remove startup modules from the completed walk.
  // A guarded require keeps the entire walk, even for an overlapping root.
  const expected: number[] = [];
  for (const v of full) {
    if (!skipStartup || startup.indexOf(v) === -1) expected.push(v);
  }
  const actual = planner.plan(roots, skipStartup);
  if (actual.length !== expected.length) {
    throw new Error("Wrong plan length " + JSON.stringify({ deps, roots, skipStartup, startup, expected, actual }));
  }
  for (let i = 0; i < expected.length; i++) {
    if (actual[i] !== expected[i]) {
      throw new Error("Wrong plan order " + JSON.stringify({ deps, roots, skipStartup, startup, expected, actual }));
    }
  }
  return expected;
}

function check(deps: number[][], initial: number[], later: number[]): void {
  const planner = new EvaluationOrder(deps);
  const startup = compare(planner, deps, initial, false, []);
  const reads = new EarlyReads(deps);
  const expected = new Array<number>(deps.length).fill(0);
  for (const order of [startup, compare(planner, deps, later, true, startup),
      compare(planner, deps, later, false, startup), compare(planner, deps, later, true, startup)]) {
    // At u, take the union of all paths starting in the prefix through u.
    // Start each search one edge out so that u needs a real path to count.
    const reached = new Array<boolean>(deps.length).fill(false);
    for (const u of order) {
      for (const v of deps[u]) visit(deps, v, reached, []);
      if (reached[u]) expected[u] = 1;
    }
    reads.add(order);
    const actual = reads.bits();
    if (actual !== expected.join("")) {
      throw new Error("Wrong early reads " + JSON.stringify({ deps, order, expected, actual }));
    }
  }
}

// All directed graphs through four vertices, including self-edges.
let checked = 0;
for (let n = 0; n <= 4; n++) {
  const initial = n === 0 ? [] : [0];
  const later: number[] = [];
  for (let i = n - 1; i >= 0; i--) later.push(i);
  const limit = 1 << (n * n);
  for (let mask = 0; mask < limit; mask++) {
    const deps: number[][] = [];
    for (let u = 0; u < n; u++) {
      const row: number[] = [];
      for (let v = 0; v < n; v++) {
        if ((mask & (1 << (u * n + v))) !== 0) row.push(v);
      }
      deps.push(row);
    }
    check(deps, initial, later);
    checked++;
  }
}
if (checked !== 66067) throw new Error("Incomplete graph enumeration");

// Same partition, different sibling order. Repeat within a cycle, then
// overlap two startup roots with a later dependency and leave one unreachable.
check([[2, 1, 2], [], []], [0], [0]);
check([[2, 1, 2], [0], [0]], [0], [1]);
check([[2, 2], [2], [], [4, 1], [3, 0], []], [1, 0, 1], [4, 3, 4]);
check([[1], [0]], [], [1]);
// A hoisted function can reach a later sibling outside its own cycle.
check([[1, 2], [0], []], [0], [1]);
// The startup vertex must not keep its position in a later one-node plan.
check([[], [0]], [0], [1]);

function reject(root: unknown, lazy: boolean): void {
  const planner = new EvaluationOrder([[]]);
  if (lazy) planner.plan([0], false);
  try {
    planner.plan([0, root as number], lazy);
  } catch {
    return;
  }
  throw new Error("Accepted invalid root " + String(root));
}
for (const root of [-1, 1, 0.5, 4294967296, NaN, Infinity, "0", false, null]) {
  reject(root, false);
  reject(root, true);
}

// Only the iterative implementation runs at this depth. A long startup
// prefix shared by many tiny imports should not require clearing the graph.
const depth = 100000;
const chain: number[][] = [];
for (let i = 0; i < depth - 1; i++) chain.push([i + 1]);
chain.push([]);
const planner = new EvaluationOrder(chain);
const reads = new EarlyReads(chain);
const startup = planner.plan([1], false);
reads.add(startup);
if (startup.length !== depth - 1) throw new Error("Incomplete chain");
for (let i = 0; i < startup.length; i++) {
  if (startup[i] !== depth - i - 1) throw new Error("Wrong order at depth " + i);
}
for (let i = 0; i < 4096; i++) {
  const one = planner.plan([0], true);
  reads.add(one);
  if (one.length !== 1 || one[0] !== 0) throw new Error("Incorrect repeated import");
}
if (reads.bits() !== "0".repeat(depth)) throw new Error("Spurious early reads on chain");
console.log("PASS evaluation order", checked, "graphs");
