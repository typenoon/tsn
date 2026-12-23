import { Box, update } from "./source.ts";
import * as outer from "./outer.ts";
import * as ns from "./join.ts";
import { x } from "./join.ts";
import saved from "./saved.ts";

// Only values.ts contributes runtime names. All reads select the snapshot.
function inspect(m: any) {
  console.log(Object.keys(m).join(","), m.Item === Box, m.x, ns.x, x, saved);
}
inspect(ns);
update();
inspect(ns);

// The erased path must not hide a second named re-export.
function inspectOuter(m: any) { console.log(Object.keys(m).join(","), m.Item === Box); }
inspectOuter(outer);
