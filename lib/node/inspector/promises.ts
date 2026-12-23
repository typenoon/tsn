// Node v24.22.2 lib/inspector/promises.js. Keep the same session semantics
// as node:inspector, including the explicit refusal to connect without V8.
import { Session as CallbackSession, open, close, url, waitForDebugger } from "../inspector.ts";
import { promisify } from "../util.ts";

const post = promisify(CallbackSession.prototype.post);
export class Session extends CallbackSession {
  post(...args: unknown[]): Promise<unknown> {
    return post.apply(this, args);
  }
}
export { open, close, url, waitForDebugger };
export default { open, close, url, waitForDebugger, Session };
