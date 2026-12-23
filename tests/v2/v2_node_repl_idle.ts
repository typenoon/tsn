// Node v24.22.2 lib/repl.js, without starting an interactive session.
import repl, { start, writer, REPLServer, REPL_MODE_SLOPPY, REPL_MODE_STRICT, Recoverable } from "node:repl";
import bare from "repl";
import { inspect } from "node:util";

console.log(bare === repl, repl.start === start, repl.REPLServer === REPLServer, repl.writer === writer);
console.log(REPL_MODE_SLOPPY === bare.REPL_MODE_SLOPPY, REPL_MODE_STRICT === bare.REPL_MODE_STRICT);
console.log(REPL_MODE_SLOPPY.description, REPL_MODE_STRICT.description, Symbol.keyFor(REPL_MODE_STRICT));
const err = new SyntaxError("incomplete");
const recoverable = new Recoverable(err);
console.log(recoverable instanceof bare.Recoverable, recoverable instanceof SyntaxError, recoverable.err === err);
console.log(recoverable.name, JSON.stringify(recoverable.message), Object.keys(recoverable));
console.log(writer.options.showProxy, writer.options.breakLength, writer.options === inspect.defaultOptions);
const write = writer as (value: unknown) => string;
console.log(write({ foo: ["one", 2] }));
writer.options.depth = 0;
console.log(write({ foo: ["one", 2] }), inspect.defaultOptions.depth);
