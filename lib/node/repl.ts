// Node v24.22.2 lib/repl.js. Tools may import the module without running a
// REPL. Native programs have no JavaScript parser or evaluator at run time.
import { inspect } from "./util.ts";

declare function __tsn2_unsupported(what: string): never;

export const REPL_MODE_SLOPPY = Symbol("repl-sloppy");
export const REPL_MODE_STRICT = Symbol("repl-strict");

export class Recoverable extends SyntaxError {
  err: Error;
  constructor(err: Error) {
    super();
    this.err = err;
  }
}

export function writer(value: unknown): string {
  return inspect(value, writer.options);
}
writer.options = { ...inspect.defaultOptions, showProxy: true, breakLength: 80 };

export function start(options?: unknown): never {
  __tsn2_unsupported("repl.start (interactive JavaScript evaluation)");
}
export function REPLServer(options?: unknown): never {
  __tsn2_unsupported("repl.REPLServer (interactive JavaScript evaluation)");
}
export function isValidSyntax(code: string): never {
  __tsn2_unsupported("repl.isValidSyntax (run-time JavaScript parsing)");
}

export default { start, writer, REPLServer, REPL_MODE_SLOPPY, REPL_MODE_STRICT, Recoverable, isValidSyntax };
