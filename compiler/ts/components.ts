/**
 * Postorder over validated, ordered dependencies. The first walk defines
 * startup. Each later walk is independent: import() skips startup, while
 * require(ESM) keeps it because the caller may itself run during startup.
 */
export class EvaluationOrder {
  private deps: number[][];
  private startup: boolean[];
  private seen: number[];
  private next: number[];
  private walk = 0;

  constructor(deps: number[][]) {
    this.deps = deps;
    this.startup = new Array<boolean>(deps.length).fill(false);
    this.seen = new Array<number>(deps.length).fill(0);
    this.next = new Array<number>(deps.length).fill(0);
  }

  plan(roots: number[], skipStartup: boolean, trace?: number[]): number[] {
    const { deps, seen, startup, next } = this;
    if (!Array.isArray(roots) || typeof skipStartup !== "boolean" || (this.walk === 0 && skipStartup)) {
      throw new Error("Invalid evaluation plan");
    }
    for (const root of roots) {
      if (!Number.isInteger(root) || root < 0 || root >= deps.length) {
        throw new Error("Invalid evaluation root");
      }
    }
    // A walk number avoids clearing a graph-sized array on every lazy load.
    // The startup closure has no outgoing edge, so skipping it on entry is
    // equivalent to removing its vertices from the completed postorder.
    const walk = ++this.walk;
    const stack: number[] = [];
    const order: number[] = [];
    for (const root of roots) {
      if (seen[root] === walk || (skipStartup && startup[root])) continue;
      seen[root] = walk;
      next[root] = 0;
      stack.push(root);
      if (trace) trace.push(root);
      while (stack.length > 0) {
        const u = stack[stack.length - 1];
        const j = next[u];
        if (j === deps[u].length) {
          stack.pop();
          order.push(u);
          if (trace) trace.push(-1);
          if (walk === 1) startup[u] = true;
        } else {
          next[u] = j + 1;
          const v = deps[u][j];
          if (seen[v] === walk || (skipStartup && startup[v])) continue;
          seen[v] = walk;
          next[v] = 0;
          stack.push(v);
          if (trace) trace.push(v);
        }
      }
    }
    return order;
  }

  // An entry records a vertex. A -1 marks the next body in postorder.
  // The first entry in a component reaches all of its other members, so
  // its body finishes last. Keep separate lists even when other components
  // run between two members. Only allocate for this walk.
  schedule(roots: number[], skipStartup: boolean, ranks: number[]): { order: number[]; events: string[] } {
    const trace: number[] = [];
    const order = this.plan(roots, skipStartup, trace);
    const positions = new Map<number, number>();
    for (let i = 0; i < order.length; i++) positions.set(order[i], i);
    const groups = new Map<number, number[]>();
    const events: string[] = [];
    let at = 0;
    for (const u of trace) {
      if (u >= 0) {
        const member = positions.get(u)!;
        const rank = ranks[u];
        let group = groups.get(rank);
        if (!group) {
          group = [];
          groups.set(rank, group);
        }
        group.push(member);
        events.push("+" + at + ":" + member);
      } else {
        const group = groups.get(ranks[order[at]])!;
        at++;
        if (group[0] === at - 1) {
          for (let j = group.length - 1; j >= 0; j--) events.push("-" + at + ":" + group[j]);
        }
      }
    }
    return { order, events };
  }
}

/**
 * Collect modules reachable by a nonempty path from a module at or before
 * their own position in a plan. In DFS postorder an edge i -> j with i < j
 * leads to an ancestor. Its subtree includes every position in [i, j], so
 * i can reach all of them through j. A self-edge covers just i.
 *
 * Conversely, on a nonempty path from a position <= k to k, the first edge
 * arriving at or beyond k spans k. Skipped startup modules have no edges
 * back into the plan. Only the resulting bits carry over between plans.
 */
export class EarlyReads {
  private deps: number[][];
  private positions: number[];
  private exposed: number[];

  constructor(deps: number[][]) {
    this.deps = deps;
    this.positions = new Array<number>(deps.length).fill(-1);
    this.exposed = new Array<number>(deps.length).fill(0);
  }

  add(order: number[]): void {
    const { deps, positions, exposed } = this;
    for (let i = 0; i < order.length; i++) positions[order[i]] = i;
    let end = -1;
    for (let i = 0; i < order.length; i++) {
      const u = order[i];
      for (const v of deps[u]) {
        if (positions[v] > end) end = positions[v];
      }
      if (i <= end) exposed[u] = 1;
      // Earlier targets cannot cover a later position. Reset only this
      // plan's entries, leaving absent targets at -1 even on a tiny import.
      positions[u] = -1;
    }
  }

  bits(): string {
    return this.exposed.join("");
  }
}

/**
 * Dense topological ranks of the strongly connected components. Each edge
 * points from an importer to a dependency, so ranks never decrease along it.
 * Both passes of Kosaraju's algorithm use explicit stacks for deep graphs.
 */
export function componentRanks(deps: number[][]): number[] {
  if (!Array.isArray(deps)) throw new Error("Expected an array of module dependencies");
  const n = deps.length;
  const importers: number[][] = [];
  for (let i = 0; i < n; i++) importers.push([]);
  for (let u = 0; u < n; u++) {
    const row = deps[u];
    if (!Array.isArray(row)) throw new Error("Expected a dependency list for module " + u);
    for (let j = 0; j < row.length; j++) {
      const v = row[j];
      if (!Number.isInteger(v) || v < 0 || v >= n) {
        throw new Error("Invalid dependency index for module " + u);
      }
      importers[v].push(u);
    }
  }

  const roots: number[] = [];
  for (let u = 0; u < n; u++) roots.push(u);
  const order = new EvaluationOrder(deps).plan(roots, false);

  // In decreasing finish order, each reverse search reaches precisely one
  // unranked component. Any importer outside it already has a smaller rank.
  const stack: number[] = [];
  const ranks = new Array<number>(n).fill(-1);
  let rank = 0;
  for (let i = order.length - 1; i >= 0; i--) {
    const root = order[i];
    if (ranks[root] !== -1) continue;
    ranks[root] = rank;
    stack.push(root);
    while (stack.length > 0) {
      const u = stack.pop()!;
      for (const v of importers[u]) {
        if (ranks[v] !== -1) continue;
        ranks[v] = rank;
        stack.push(v);
      }
    }
    rank++;
  }
  return ranks;
}
