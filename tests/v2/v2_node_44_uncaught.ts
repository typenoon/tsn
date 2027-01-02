export {};
// process 'uncaughtException' / 'uncaughtExceptionMonitor' / 'unhandledRejection': listeners take the error and the
// program goes on (timers, later ticks); without 'unhandledRejection' a rejection reaches 'uncaughtException' with origin
// "unhandledRejection" (non-Error reasons wrapped in ERR_UNHANDLED_REJECTION); removing the listeners restores the default
const seen: string[] = [];
const onErr = (e: any, origin: string) => {
  seen.push(`uncaught ${origin} ${e instanceof Error ? e.message : String(e)}`);
};
process.prependListener("uncaughtException", onErr);
process.on("uncaughtExceptionMonitor", (e: any, origin: string) => seen.push(`monitor ${origin}`));
setTimeout(() => {
  throw new Error("from a timer");
}, 1);
setTimeout(() => {
  Promise.reject(new Error("rejected"));
}, 5);
setTimeout(() => {
  Promise.reject(42);
}, 10);
setTimeout(() => {
  const onRej = (r: any, p: any) => {
    seen.push(`unhandledRejection ${r} ${p instanceof Promise}`);
    process.off("unhandledRejection", onRej);
  };
  process.on("unhandledRejection", onRej);
  Promise.reject("handled by unhandledRejection");
}, 15);
setTimeout(() => {
  for (const s of seen) console.log(s);
  console.log(process.listenerCount("uncaughtException"));
  process.off("uncaughtException", onErr);
  process.on("exit", (c) => console.log("exit", c));
  Promise.reject(new Error("now fatal"));
}, 30);
// tsn-node-source-map
