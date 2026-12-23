import { builtinModules, createRequire, isBuiltin } from "node:module";
import util from "node:util";

const req = createRequire(import.meta.url);
const sys = req("sys");
console.log("alias", sys === util, req("node:sys") === sys, sys.format === util.format, sys.format("%s=%d", "port", 24));
for (const name of builtinModules) {
  const bare = name.replace(/^node:/, "");
  console.log(name, isBuiltin(name), isBuiltin(bare), isBuiltin("node:" + bare), isBuiltin("node:node:" + bare));
}
for (const name of ["sys", "inspector/promises", "trace_events", "node:test/reporters"]) {
  console.log(name, req.resolve(name), import.meta.resolve(name));
}
const names = builtinModules as string[];
console.log("frozen", Object.isFrozen(names));
try {
  names.push("not-a-real-builtin");
} catch (e: any) {
  console.log("mutation rejected", e.name);
}
console.log("mutation", isBuiltin("not-a-real-builtin"), isBuiltin("node:not-a-real-builtin"));
