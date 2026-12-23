// A and B have different first failing dependencies when walked from scratch.
// Once A has entered B and Y fails, importing B must not run X.
import cj from "cj";

async function main() {
  let first: unknown;
  try { await import("./a.ts"); }
  catch (e) { first = e; console.log("a failed"); }
  try { await import("./b.ts"); }
  catch (e) { console.log("same failure", e === first); }
  try { await import("./x.ts"); }
  catch (e) { console.log("independent", e !== first); }

  // This uncalled require must not change how an ES module remembers failure.
  console.log("loader", typeof cj.load);
  for (let i = 0; i < 2; i++) {
    try { await import("bad"); console.log("unexpected success"); }
    catch (e) { console.log("caught false", e === false); }
  }
}
main();
