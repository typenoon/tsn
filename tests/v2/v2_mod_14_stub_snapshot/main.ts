import { update } from "./barrel.ts";
import saved, { live } from "./saved.ts";

// The declaration file describes the source. Only the live binding follows writes.
console.log(saved, live);
update();
console.log(saved, live);
