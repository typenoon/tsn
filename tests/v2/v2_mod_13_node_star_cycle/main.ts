import { EOL as a } from "./a.ts";
import { EOL as b } from "./b.ts";
import { EOL } from "node:os";

// A search cut short by an active ancestor must not cache that miss.
console.log(a === EOL, b === EOL);
