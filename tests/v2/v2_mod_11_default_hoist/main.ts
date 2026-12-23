import back, { early, read, reentered } from "./probe.ts";
import { f } from "./source.ts";
import "./namespace.ts";

// The function is hoisted. Its default export expression is not.
export { f as live };
export default f;
console.log(early, read());

// A cyclic importer can call back into this module before the assignment.
export function readBack(): number {
    try { return back(); }
    catch (e) {
        if (e instanceof ReferenceError) return -1;
        throw e;
    }
}
console.log("back", reentered, readBack());
