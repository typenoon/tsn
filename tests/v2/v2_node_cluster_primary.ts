// Node v24.22.2 primary-process setup snapshots and empty disconnect ordering.
import cluster from "node:cluster";
import bare from "cluster";
import { EventEmitter } from "node:events";
import process from "node:process";

const c = cluster as any;
console.log("primary", bare === cluster, cluster instanceof EventEmitter, cluster.isPrimary,
  cluster.isMaster, cluster.isWorker, typeof cluster.worker, Object.keys(cluster.workers!).length);
console.log("api", cluster.setupPrimary === cluster.setupMaster, typeof cluster.fork, typeof c.Worker,
  cluster.SCHED_NONE, cluster.SCHED_RR, cluster.schedulingPolicy);
const empty = cluster.settings;
const snapshots: any[] = [];
const sequence: string[] = [];
cluster.once("setup", () => sequence.push("once"));
cluster.on("setup", function (this: unknown, value: any) {
  const index = snapshots.indexOf(value);
  sequence.push("setup" + index + "/" + (this === cluster) + "/" + (value === cluster.settings));
});
cluster.on("disconnect", () => sequence.push("public disconnect"));
cluster.setupPrimary();
const first = cluster.settings;
snapshots.push(first);
console.log("defaults", Object.keys(empty).length, Object.keys(first).join(","),
  first.exec === process.argv[1], first.execArgv === process.execArgv,
  JSON.stringify(first.args) === JSON.stringify(process.argv.slice(2)), first.silent);
const flags = ["--prof"];
const options = { exec: "worker.js", args: ["one"], execArgv: flags, silent: true };
cluster.setupMaster(options);
snapshots.push(cluster.settings);
options.exec = "reassigned.js";
console.log("profile", cluster.settings.exec, cluster.settings.args === options.args,
  flags.length, cluster.settings.execArgv!.join(","), first.silent);
cluster.disconnect(() => sequence.push("disconnect1"));
process.nextTick(() => sequence.push("tick"));
cluster.disconnect(() => sequence.push("disconnect2"));
const explicit = ["--prof", "--logfile=own.log"];
cluster.setupPrimary({ execArgv: explicit, silent: false });
snapshots.push(cluster.settings);
console.log("merge", cluster.settings.exec, cluster.settings.args === options.args,
  cluster.settings.execArgv === explicit, cluster.settings.silent, snapshots[1].silent, sequence.length);
process.nextTick(() => console.log("order", sequence.join(" ")));
