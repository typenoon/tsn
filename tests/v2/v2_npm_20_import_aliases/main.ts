// A type-only spelling must not displace a run-time spelling of the same file.
type Unused = "././dep.ts";
type Dep = typeof import("./dep.ts");
const load = (path: string): Promise<Dep> => import(path);

async function main() {
  const first = await import((("./dep.ts" as const) satisfies string)!);
  const url = new URL("./dep.ts", import.meta.url);
  for (const path of ["./dep.ts", "././dep.ts", "./other/../dep.ts", url.href, url.pathname]) {
    const next = await load(path);
    next.token.visits++;
    console.log(next === first, next.token === first.token, first.token.visits);
  }
  // Directory markers and URL components must not be collapsed into a local file.
  for (const path of [
    "./dep.ts/", "./dep.ts/.", "./dep.ts/x/..",
    "./missing.ts?/../dep.ts", "./missing.ts#/../dep.ts",
    "./missing\\inner/../dep.ts", "./%2e%2e/../dep.ts",
  ]) {
    try {
      await load(path);
      console.log("unexpected success");
    } catch {
      console.log("rejected");
    }
  }
}
main();
