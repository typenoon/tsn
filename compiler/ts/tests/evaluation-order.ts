// The small-graph oracle follows the recursive rule directly. Visit each
// module once and append it after its dependencies, in declaration order.
import { componentRanks, EarlyReads, EvaluationOrder } from "../components.ts";

function visit(deps: number[][], u: number, seen: boolean[], out: number[]): void {
  if (seen[u]) return;
  seen[u] = true;
  for (const v of deps[u]) visit(deps, v, seen, out);
  out.push(u);
}

// Record entry before descending. On return, commit each entered module
// whose last reachable body just ran, most recent entry first. Searching
// the remaining bodies directly keeps this oracle independent of SCC ranks.
function simulate(deps: number[][], reach: boolean[][], order: number[], u: number,
                  entered: number[], events: string[], at: number): number {
  const member = order.indexOf(u);
  if (member === -1 || entered.indexOf(u) !== -1) return at;
  entered.push(u);
  events.push("+" + at + ":" + member);
  for (const v of deps[u]) at = simulate(deps, reach, order, v, entered, events, at);
  if (at !== member) throw new Error("Inconsistent recursive order");
  at++;
  for (let i = entered.length - 1; i >= 0; i--) {
    const x = entered[i];
    if (!reach[x][u]) continue;
    let j = at;
    while (j < order.length && !reach[x][order[j]]) j++;
    if (j === order.length) events.push("-" + at + ":" + order.indexOf(x));
  }
  return at;
}

function compare(planner: EvaluationOrder, deps: number[][], ranks: number[], reach: boolean[][], roots: number[],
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
  const { order: actual, events } = planner.schedule(roots, skipStartup, ranks);
  if (actual.length !== expected.length) {
    throw new Error("Wrong plan length " + JSON.stringify({ deps, roots, skipStartup, startup, expected, actual }));
  }
  for (let i = 0; i < expected.length; i++) {
    if (actual[i] !== expected[i]) {
      throw new Error("Wrong plan order " + JSON.stringify({ deps, roots, skipStartup, startup, expected, actual }));
    }
  }
  const entered: number[] = [];
  const trace: string[] = [];
  let at = 0;
  for (const root of roots) at = simulate(deps, reach, expected, root, entered, trace, at);
  if (at !== expected.length || trace.length !== 2 * at || events.length !== trace.length) {
    throw new Error("Wrong event count " + JSON.stringify({ deps, roots, skipStartup, startup, trace, events }));
  }
  for (let i = 0; i < trace.length; i++) {
    if (events[i] !== trace[i]) {
      throw new Error("Wrong event order " + JSON.stringify({ deps, roots, skipStartup, startup, trace, events }));
    }
  }
  return expected;
}

function check(deps: number[][], initial: number[], later: number[]): void {
  const planner = new EvaluationOrder(deps);
  const ranks = componentRanks(deps);
  const reach: boolean[][] = [];
  for (let u = 0; u < deps.length; u++) {
    const seen = new Array<boolean>(deps.length).fill(false);
    visit(deps, u, seen, []);
    reach.push(seen);
  }
  const startup = compare(planner, deps, ranks, reach, initial, false, []);
  const reads = new EarlyReads(deps);
  const expected = new Array<number>(deps.length).fill(0);
  for (const order of [startup, compare(planner, deps, ranks, reach, later, true, startup),
      compare(planner, deps, ranks, reach, later, false, startup),
      compare(planner, deps, ranks, reach, later, true, startup)]) {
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

// Commit a leaf before entering the next sibling at the same time. In the
// cycle, both siblings stay active and commit in reverse entry order.
check([[2, 1, 2], [], []], [0], [0]);
check([[2, 1, 2], [0], [0]], [0], [1]);
// Overlap repeated startup roots with a later load and leave one unreachable.
check([[2, 2], [2], [], [4, 1], [3, 0], []], [1, 0, 1], [4, 3, 4]);
check([[1], [0]], [], [1]);
// A hoisted function can reach a later sibling outside its own cycle.
check([[1, 2], [0], []], [0], [1]);
// The startup vertex must not keep its position in a later one-node plan.
check([[], [0]], [0], [1]);

function reject(root: unknown, lazy: boolean): void {
  const planner = new EvaluationOrder([[]]);
  if (lazy) planner.schedule([0], false, [0]);
  try {
    planner.schedule([0, root as number], lazy, [0]);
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
function checkDepth(deps: number[][], cycle: boolean): void {
  const planner = new EvaluationOrder(deps);
  const ranks = componentRanks(deps);
  const reads = new EarlyReads(deps);
  const root = cycle ? 0 : 1;
  const n = deps.length - root;
  const { order, events } = planner.schedule([root], false, ranks);
  reads.add(order);
  if (order.length !== n || events.length !== 2 * n) throw new Error("Incomplete chain");
  for (let i = 0; i < n; i++) {
    if (order[i] !== deps.length - i - 1) throw new Error("Wrong order at depth " + i);
    const end = cycle ? n : i + 1;
    if (events[i] !== "+0:" + (n - i - 1) || events[n + i] !== "-" + end + ":" + i) {
      throw new Error("Wrong events at depth " + i);
    }
  }
  if (!cycle) {
    for (let i = 0; i < 4096; i++) {
      const one = planner.schedule([0], true, ranks);
      reads.add(one.order);
      if (one.order.length !== 1 || one.order[0] !== 0 || one.events.length !== 2 ||
          one.events[0] !== "+0:0" || one.events[1] !== "-1:0") {
        throw new Error("Incorrect repeated import");
      }
    }
  }
  if (reads.bits() !== (cycle ? "1" : "0").repeat(deps.length)) throw new Error("Wrong early reads at depth");
}
checkDepth(chain, false);
chain[depth - 1].push(0);
checkDepth(chain, true);
console.log("PASS evaluation order", checked, "graphs");
console.log("PASS evaluation events", checked, "graphs");
