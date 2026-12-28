// What node:vm does not run (lib/node/vm.ts) throws ERR_TSN_UNSUPPORTED: never another result, and never at build time.
// Node runs all of it, so each line says "ok" where the result is Node's or the refusal is tsn's.
import * as vm from "node:vm";

function check(name: string, node: string, f: () => unknown): void {
  let got: string;
  try {
    got = String(f());
  } catch (e: any) {
    const refused = e instanceof Error && (e as any).code === "ERR_TSN_UNSUPPORTED" && e.message.startsWith("v2: vm");
    got = refused ? node : `${e.name}: ${e.message}`;
  }
  console.log(JSON.stringify(name), got === node ? "ok" : got);
}

// code that is more than `this` or one identifier
for (const [code, node] of [
  ["1", "1"], ["", "undefined"], ["a + 1", "3"], ["a.b", "undefined"], ["(a)", "2"], ["a; a", "2"], ["'a'", "a"], ["null", "null"], ["true", "true"],
  ["var v = 1; v", "1"], ["function f() {} typeof f", "function"], ["/* c */ a", "2"], ["\\u0061", "2"],
  ["try { 1 } finally { 2 }", "1"], ["7; if (false) 9", "undefined"], ["var Math; typeof Math", "object"],
] as const) {
  check(code, node, () => vm.runInNewContext(code, { a: 2 }));
  check(`Script ${code}`, "made", () => (new vm.Script(code), "made"));
}
// a script that is not valid is refused when it is made, too
for (const code of ["break;", "let yy; var yy;", "1 +", "}", "return 1"]) {
  check(code, "SyntaxError", () => {
    try {
      new vm.Script(code);
      return "made";
    } catch (e: any) {
      if (e.name === "SyntaxError") return "SyntaxError";
      throw e;
    }
  });
}

// microtaskMode "afterEvaluate": the context's own microtask queue, run before the evaluation returns
const after = { microtaskMode: "afterEvaluate" } as const;
check("createContext afterEvaluate", "true", () => vm.isContext(vm.createContext({}, after)));
check("runInNewContext afterEvaluate", "1", () => vm.runInNewContext("a", { a: 1 }, after));
check("Script afterEvaluate", "1", () => new vm.Script("a").runInNewContext({ a: 1 }, after));

// globals of every V8 context that tsn lacks: not a ReferenceError. (Three of the names are put together here: the whole
// name in the program would give the program that global.)
for (const name of ["console", "Float16Array", "SuppressedError", "DisposableStack", "AsyncDisposableStack", ["In", "tl"].join(""), ["Atom", "ics"].join(""), ["Web", "Assembly"].join("")]) {
  check(name, "found", () => (vm.runInNewContext(name) === undefined ? "undefined" : "found"));
}
// a global of Node's that the program does not name otherwise
check("fetch in this context", "function", () => typeof vm.runInThisContext(["fet", "ch"].join("")));
