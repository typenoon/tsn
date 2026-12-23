// Run with Node 24 and as a tsn executable. The oracle computes transitive
// closure directly, without picking an order for unrelated components.
import { componentRanks } from "../components.ts";

function check(deps: number[][]): void {
  const n = deps.length;
  const reach: boolean[][] = [];
  for (let u = 0; u < n; u++) {
    const row = new Array<boolean>(n).fill(false);
    row[u] = true;
    for (const v of deps[u]) row[v] = true;
    reach.push(row);
  }
  for (let k = 0; k < n; k++) {
    for (let u = 0; u < n; u++) {
      if (!reach[u][k]) continue;
      for (let v = 0; v < n; v++) {
        if (reach[k][v]) reach[u][v] = true;
      }
    }
  }

  const ranks = componentRanks(deps);
  if (ranks.length !== n) throw new Error("Wrong number of ranks");
  const used = new Array<boolean>(n).fill(false);
  let count = 0;
  for (let u = 0; u < n; u++) {
    const r = ranks[u];
    if (!Number.isInteger(r) || r < 0 || r >= n) throw new Error("Rank out of range");
    if (!used[r]) count++;
    used[r] = true;
    for (let v = 0; v < n; v++) {
      if ((r === ranks[v]) !== (reach[u][v] && reach[v][u]) ||
          (reach[u][v] && r > ranks[v])) {
        throw new Error("Incorrect component ranks " + JSON.stringify({ deps, ranks, u, v }));
      }
    }
  }
  for (let i = 0; i < count; i++) {
    if (!used[i]) throw new Error("Gap in component ranks");
  }
}

// All directed graphs through four vertices, including self-edges.
let checked = 0;
for (let n = 0; n <= 4; n++) {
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
    check(deps);
    checked++;
  }
}
if (checked !== 66067) throw new Error("Incomplete graph enumeration");
check([[0, 0, 1, 1], [0, 2, 2], [3, 3], [2, 4], [], []]);

function reject(input: unknown): void {
  try {
    componentRanks(input as number[][]);
  } catch {
    return;
  }
  throw new Error("Accepted invalid graph " + JSON.stringify(input));
}

reject(null);
reject({ length: 0 });
reject([null]);
reject([{ length: 0 }]);
reject(new Array(1));
reject([new Array(1)]);
reject([[-1]]);
reject([[1]]);
reject([[0.5]]);
reject([[NaN]]);
reject([[Infinity]]);
reject([["0"]]);
reject([[false]]);
reject([[null]]);

const depth = 100000;
const chain: number[][] = [];
for (let i = 0; i < depth - 1; i++) chain.push([i + 1]);
chain.push([]);
const linear = componentRanks(chain);
chain[depth - 1].push(0);
const cyclic = componentRanks(chain);
for (let i = 0; i < depth; i++) {
  if (linear[i] !== i || cyclic[i] !== 0) throw new Error("Wrong rank at depth " + i);
}
console.log("PASS component ranks", checked, "graphs, repeated edges, invalid inputs, chain and cycle of", depth);
