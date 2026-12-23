// Adapted from the API behaviour of Node v24.22.2. No elapsed-time assertions.
import util, { debounce, throttle } from "node:util";
import bare from "util";
const longWait = 60000; // All long timers are flushed or cancelled in the same turn.
function error(e: any) { return [e.name, e.code, e.message, e.cause].join("/"); }

async function run() {
  console.log("exports", util === bare, debounce === util.debounce, throttle === bare.throttle);
  const hits: number[] = [];
  function record(this: any, i: number) {
    hits.push(i);
    // At a window boundary the next call may or may not have queued yet.
    return typeof this.pendingCount + ":" + i;
  }
  const d = util.debounce(record, longWait);
  console.log("debounce", d.name, d.length, Object.keys(d).join(","), d.pending, d.unref().ref() === d);
  const a = d(1), b = d(2);
  console.log("pair", a !== b, b === d.pending, d.pendingCount, d.flush(), d.pendingCount);
  console.log(await a, await b, hits.join(","));
  const lead = debounce(record, longWait, {leading:true, rejectOnCancel:true});
  const first = lead(3), second = lead(4).catch(error), last = lead(5);
  lead.flush();
  console.log("edges", await first, await second, await last, hits.join(","));
  const cancelled = d(6).catch(error);
  d.cancel("reset");
  console.log("cancel", await cancelled, d.pending, d.pendingCount);
  const automatic = debounce(record, 0);
  const z = automatic(7);
  console.log("timer", await automatic(8), await z, hits.join(","));
  const t = bare.throttle(record, 1, longWait, { maxPending: 1 });
  console.log("throttle", t.name, t.length, Object.keys(t).join(","), t.hasImmediateCapacity());
  const ok = t(9), queued = t(10), dropped = t(11).catch(error);
  const failed = queued.catch(error);
  console.log("busy", t.unref().ref() === t, t.activeCount, t.pendingCount, t.pending === queued, t.hasImmediateCapacity());
  t.cancel("pause");
  console.log("resume", await ok, await failed, await dropped, t.hasImmediateCapacity(), await t(12));
  for (const strict of [false, true]) {
    const next = throttle(record, 1, 1, { strict });
    const results = await Promise.all([next(13), next(14), next(15)]);
    console.log("timer", strict, results.join(","), next.pendingCount, next.activeCount);
  }
  const gate = (Promise as any).withResolvers();
  const serial = throttle((x: number) => x === 1 ? gate.promise : x * 2, 1, 0, {concurrency:1});
  const head = serial(1), tail = serial(2);
  console.log("serial", serial.activeCount, serial.pendingCount, serial.hasImmediateCapacity());
  gate.resolve(42);
  console.log(await head, await tail, serial.pending, serial.activeCount);
  const controller = new AbortController();
  const opts = {signal: controller.signal};
  const limited = throttle(record, 1, longWait, opts);
  const delayed = debounce(record, longWait, opts);
  const started = limited(16);
  const pending = limited(17).catch(error), delayedCall = delayed(18).catch(error);
  controller.abort("end");
  console.log("abort", await started, await pending, await delayedCall, await delayed(19).catch(error), await limited(20).catch(error));
  console.log("hits", hits.join(","));
  const faulty = throttle(() => { throw new Error("sync"); }, 1, 0);
  console.log("thrown", await faulty().catch(error), faulty.activeCount);
  const drop = throttle((x: number) => x, 1, longWait, {overflow:"drop", strict:true});
  const accepted = drop(1);
  drop(2); // An ignored drop must not cause an unhandled rejection.
  const ignored = drop(3).catch(error);
  console.log("drop", drop.pendingCount, drop.hasImmediateCapacity());
  drop.cancel();
  console.log(await accepted, await ignored, drop.hasImmediateCapacity());
  let again: Promise<number> | undefined;
  const repeat = debounce((i: number) => {
    if (i === 1) again = repeat(2);
    return i;
  }, longWait);
  const initial = repeat(1);
  repeat.flush();
  console.log("reentry", repeat.pendingCount, again === repeat.pending);
  repeat.flush();
  console.log(await initial, await again);
  const invalid = util as any;
  for (const make of [
    () => debounce(record, 0, opts), () => throttle(record, 1, 0, opts),
    () => invalid.debounce(null, 2), () => debounce(record, -1), () => invalid.debounce(record, 0, {leading: 1}),
    () => invalid.throttle(record, 1, 0, {overflow:"skip"}), () => throttle(record, 1, 0, {maxPending:-1}),
  ]) {
    try { make(); } catch (e) { console.log(error(e)); }
  }
  console.log("done");
}
run().catch((e) => { throw e; });
