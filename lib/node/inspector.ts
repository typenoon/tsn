// Node 24 inspector when no debugger is active. The native runtime has no V8
// protocol backend. Keep the disconnected session usable for feature checks,
// and fail explicitly if the application actually requests a connection.
import { EventEmitter } from "./events.ts";
import { codedError } from "./internal/errors.ts";
import { validateFunction, validateObject, validateString } from "./internal/validators.ts";

declare function __tsn2_unsupported(what: string): never;

export function url(): string | undefined { return undefined; }
export function close(): void {}
export function waitForDebugger(): never {
  throw codedError("ERR_INSPECTOR_NOT_ACTIVE", "Inspector is not active");
}
export function open(port?: number, host?: string, wait?: boolean): never {
  __tsn2_unsupported("inspector.open");
}

export class Session extends EventEmitter {
  connect(): never {
    __tsn2_unsupported("inspector.Session.connect");
  }
  connectToMainThread(): never {
    throw codedError("ERR_INSPECTOR_NOT_WORKER", "Current thread is not a worker");
  }
  disconnect(): void {}
  post(method: string, params?: unknown, callback?: unknown): void {
    validateString(method, "method");
    if (!callback && typeof params === "function") {
      callback = params;
      params = null;
    }
    if (params) validateObject(params, "params");
    if (callback) validateFunction(callback, "callback");
    throw codedError("ERR_INSPECTOR_NOT_CONNECTED", "Session is not connected");
  }
}

export default { open, close, url, waitForDebugger, Session };
