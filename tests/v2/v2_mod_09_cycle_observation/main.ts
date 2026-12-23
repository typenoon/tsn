// Each pair forms its own cycle. The first two run a hoisted setter before
// the declaring module runs. The last two read a const before and after init.
import { x as reset } from "./reset.ts";
import { x as live, y as saved } from "./capture.ts";
import { limit } from "./limit.ts";
import "./late.ts";
import { readLate } from "./late-reader.ts";

console.log("reset", reset);
console.log("capture", live, saved);
console.log("after", limit, readLate());
