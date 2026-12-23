import Module from "node:module";
import { resolve, dirname } from "node:path";

// @types/node leaves this legacy array off the public Module declaration.
const paths = (Module as typeof Module & { globalPaths: string[] }).globalPaths;
const expected = (process.env.NODE_PATH || "").split(":").filter(Boolean);
const home = process.env.HOME;
if (home) expected.push(resolve(home, ".node_modules"), resolve(home, ".node_libraries"));
expected.push(resolve(dirname(dirname(process.execPath)), "lib/node"));
console.log(Array.isArray(paths), JSON.stringify(paths) === JSON.stringify(expected));
const old = process.env.NODE_PATH;
process.env.NODE_PATH = "/changed/after/startup";
console.log(JSON.stringify(paths) === JSON.stringify(expected));
if (old === undefined) delete process.env.NODE_PATH;
else process.env.NODE_PATH = old;
