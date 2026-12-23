import * as buffer from "node:buffer";
import * as conflict from "./conflict.mts";
import * as paths from "./paths.mjs";
import * as direct from "./direct.mts";
import * as nested from "./nested.mts";
import * as cycle from "./cycle.mts";
import * as types from "./types.mts";
import { unescapeBuffer, bytesPerElement } from "./join.mts";

// Node exports unescapeBuffer at runtime even though @types/node omits it.
function inspect(m: any) {
  console.log(Object.keys(m).join(","), m.unescapeBuffer("a+%42", true).toString());
}
inspect(direct);
inspect(nested);
inspect(cycle);
console.log(Object.keys(types).length);

// The explicit shadow wins, and node:buffer's internal helper cannot mask a star.
console.log(unescapeBuffer, bytesPerElement);
console.log(Object.keys(buffer).includes("bytesPerElement"), Object.keys(conflict).includes("unescapeBuffer"));
// Distinct builtin wrappers may alias the same implementation function.
console.log(Object.keys(paths).length);
