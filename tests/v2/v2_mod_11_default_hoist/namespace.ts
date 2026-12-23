import * as ns from "./source.ts";
import saved from "./namespace.ts";

// Even a statically known member must first read its namespace value.
function read(): number {
    try { return saved.f(); }
    catch (e) {
        if (e instanceof ReferenceError) return -1;
        throw e;
    }
}
const early = read();
export default ns;
console.log("member", early, read());
