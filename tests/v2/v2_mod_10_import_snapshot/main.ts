import { update } from "./source.ts";
import snapshot from "./snapshot.ts";
import shadow from "./shadow.ts";
import live from "./live.ts";
import * as saved from "./snapshot.ts";
import * as current from "./live.ts";
import * as forwarded from "./forward.ts";

// The default expression captures 1. The export alias follows x to 2.
console.log("before", snapshot, live);
update();
console.log("after", snapshot, live);
console.log("namespace", saved.default, current.default);
console.log("forwarded", forwarded.snapshot, forwarded.live);
console.log("shadow", shadow);
