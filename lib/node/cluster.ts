// Primary-process port of Node.js v24.22.2, lib/cluster.js and lib/internal/cluster/primary.js.
// Copyright Joyent, Inc. and other Node contributors. See THIRD_PARTY_NOTICES.md for the MIT terms.
// tsn uses its EventEmitter and nextTick queue. No cluster child bootstrap, IPC, debug forwarding
// or shared handles are available. Reject those operations before creating any worker state.
import { EventEmitter } from "./events.ts";
import process from "./process.ts";
import { codedError } from "./internal/errors.ts";

declare function __tsn2_unsupported(what: string): never;

if (Object.hasOwn(process.env, "NODE_UNIQUE_ID")) {
  __tsn2_unsupported("cluster worker bootstrap (IPC)");
}

export class Worker extends EventEmitter {
  constructor(options?: unknown) {
    super();
    __tsn2_unsupported("cluster.Worker (IPC)");
  }
}

export function fork(env?: unknown): never {
  return __tsn2_unsupported("cluster.fork (worker IPC)");
}

type Settings = Record<string, any>;

export const isWorker = false;
export const isMaster = true;
export const isPrimary = true;
export const workers: Record<string, Worker> = {};
export const settings: Settings = {};
export const SCHED_NONE = 1;
export const SCHED_RR = 2;

const policy = process.env.NODE_CLUSTER_SCHED_POLICY;
const platform: string = process.platform;
export const schedulingPolicy: number = policy === "rr" ? SCHED_RR :
  policy === "none" || platform === "win32" ? SCHED_NONE : SCHED_RR;

const intercom = new EventEmitter();
let initialized = false;

function setupSettingsNT(snapshot: Settings): void {
  cluster.emit("setup", snapshot);
}

export function setupPrimary(options?: Settings): void {
  const snapshot = {
    args: process.argv.slice(2),
    exec: process.argv[1],
    execArgv: process.execArgv,
    silent: false,
    ...cluster.settings,
    ...options,
  };
  // Preserve the caller's argv. A profiling request needs a per-process log path.
  const argv = snapshot.execArgv;
  if (Array.prototype.some.call(argv, (arg: string) => String.prototype.startsWith.call(arg, "--prof")) &&
      !Array.prototype.some.call(argv, (arg: string) => String.prototype.startsWith.call(arg, "--logfile="))) {
    snapshot.execArgv = [...argv, "--logfile=v8-%p.log"];
  }
  cluster.settings = snapshot;
  // Node consumes the public scheduling policy on the first setup only.
  if (!initialized) {
    initialized = true;
    const selected = cluster.schedulingPolicy;
    if (selected !== SCHED_NONE && selected !== SCHED_RR) {
      throw codedError("ERR_INTERNAL_ASSERTION", `Bad cluster.schedulingPolicy: ${selected}\n` +
        "This is caused by either a bug in Node.js or incorrect usage of Node.js internals.\n" +
        "Please open an issue with this stack trace at https://github.com/nodejs/node/issues\n");
    }
  }
  process.nextTick(setupSettingsNT, snapshot);
}

export const setupMaster = setupPrimary;

export function disconnect(callback?: () => void): void {
  if (Object.keys(cluster.workers).length !== 0) {
    __tsn2_unsupported("cluster.disconnect with workers (IPC)");
  }
  // Outstanding callbacks share the next private disconnect event, even when
  // several requests interleave with other nextTick callbacks.
  process.nextTick(() => intercom.emit("disconnect"));
  if (typeof callback === "function") intercom.once("disconnect", callback);
}

// The default export is the mutable emitter. Node's named exports initially
// reference its own properties and keep the original settings after setup.
const cluster = Object.assign(new EventEmitter(), {
  isWorker, isMaster, isPrimary, Worker, workers, settings, SCHED_NONE, SCHED_RR,
  schedulingPolicy, setupPrimary, setupMaster, fork, disconnect,
});
export const _events = cluster._events;
export const _eventsCount = cluster._eventsCount;
export const _maxListeners = cluster._maxListeners;
export default cluster;
