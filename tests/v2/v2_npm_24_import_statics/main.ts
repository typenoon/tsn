// Neither form of import() calls user replacements of Promise's static methods.
function trap(): never { throw 9; }
function load(path: string) { return import(path); }

// @ts-ignore Missing by design.
function missing() { return import("./absent.js"); }
async function fallback() {
  await 0;
  await 0;
  return "fallback";
}

async function main() {
  const resolve = Promise.resolve;
  Promise.resolve = trap;
  try {
    const direct = import("./lazy.ts");
    console.log("returned");
    const a = await direct;
    const b = await load("./lazy.ts");
    console.log(a.value, a === b);
  } catch (e) { console.log("unexpected resolve", e); }
  finally { Promise.resolve = resolve; }

  const reject = Promise.reject;
  Promise.reject = trap;
  try {
    try { await missing(); }
    catch (e: any) { console.log("file", e.code, typeof e.url === "string" && e.url.endsWith("/absent.js")); }
    // @ts-ignore Missing by design.
    try { await import("tsn-missing-package-80"); }
    catch (e: any) { console.log("package", e.code, e.url); }
    // @ts-ignore Missing by design.
    try { await import("node:tsn-no-such-builtin"); }
    catch (e: any) { console.log("builtin", e.code); }
  } finally { Promise.reject = reject; }
  // An immediate throw in the first import job lets the missing module
  // displace a fallback that already won with the original literal import.
  for (const direct of [true, false]) {
    const request = direct ? missing() : load("./absent.js");
    try { console.log(direct, await Promise.race([request, fallback()])); }
    catch (e: any) { console.log(direct, e.code); }
  }
  console.log("end");
}
main();
