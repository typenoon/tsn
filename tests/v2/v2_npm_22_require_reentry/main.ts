import { value } from "cycle-es";
import bridge from "bridge";

// The same require that failed during evaluation must now succeed.
console.log("done", value, bridge.load().value);

async function main() {
  let first: unknown;
  for (let i = 0; i < 2; i++) {
    try { await import("cycle-es/fail"); console.log("unexpected success"); }
    catch (e: any) {
      if (i === 0) first = e;
      console.log("failed", i, e.code, e === first);
    }
  }
}
main();
