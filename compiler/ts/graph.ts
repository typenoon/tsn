import { componentRanks, EarlyReads, EvaluationOrder } from "./components.ts";
import { mayEmit } from "./emit-policy.ts";
import { readFileSync } from "node:fs";
import { moduleEdges, resolveEdges, type GraphFile } from "./module-graph.ts";
import { OsFs } from "./resolve.ts";
import { readSnapshot } from "./snapshot.ts";

const [, , input, nodeLib] = process.argv;
if (!input || !nodeLib || process.argv.length !== 4) {
  console.error("usage: graph <snapshot.bin> <lib/node directory>");
  process.exit(2);
}
const fs = new OsFs();
if (input === "--check-v2") {
  type LiveFile = GraphFile & { runtime: boolean; decorated: boolean };
  type Plan = { roots: number[]; skipStartup: boolean };
  const request: { files: LiveFile[]; deps: number[][]; plans?: Plan[] } = JSON.parse(readFileSync(0, "utf8"));
  const files = request.files;
  for (const file of files) {
    if (typeof file.runtime !== "boolean" || typeof file.decorated !== "boolean") process.exit(2);
    if (!mayEmit(file.runtime, file.decorated)) process.exit(1);
  }
  const edges = resolveEdges(files, fs, fs.real(nodeLib));
  const ranks = componentRanks(request.deps);
  for (const edge of edges) console.log(JSON.stringify(edge));
  console.log("TSN-GRAPH/2 " + edges.length);
  console.log("TSN-SCC/1" + (ranks.length ? " " + ranks.join(" ") : ""));
  if (request.plans !== undefined) {
    if (!Array.isArray(request.plans) || request.plans.length === 0) process.exit(2);
    const planner = new EvaluationOrder(request.deps);
    const reads = new EarlyReads(request.deps);
    for (const plan of request.plans) {
      const { order, events } = planner.schedule(plan.roots, plan.skipStartup, ranks);
      reads.add(order);
      console.log("TSN-ORDER/1" + (order.length ? " " + order.join(" ") : ""));
      console.log("TSN-EVENTS/1" + (events.length ? " " + events.join(" ") : ""));
    }
    console.log("TSN-EXPOSED/1 " + reads.bits());
  }
} else {
  const snapshot = readSnapshot(readFileSync(input));
  for (const edge of moduleEdges(snapshot, fs, fs.real(nodeLib))) {
    console.log(JSON.stringify(edge));
  }
}
