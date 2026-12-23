// Exercise all input valuations in the same bit order as verify_edge_policy.py.
import { edgeSource } from "../../compiler/ts/edge-policy.ts";
import { builtinName } from "../../compiler/ts/npm.ts";
import { readFileSync } from "node:fs";

for (let n = 0; n < 64; n++) {
  console.log(n, edgeSource(
    (n & 1) !== 0, (n & 2) !== 0, (n & 4) !== 0,
    (n & 8) !== 0, (n & 16) !== 0, (n & 32) !== 0,
  ));
}
const specs: string[] = JSON.parse(readFileSync(process.argv[2], "utf8"));
for (const spec of specs) console.log(JSON.stringify([spec, builtinName(spec) ?? null]));
