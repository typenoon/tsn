export {};
import { AsyncLocalStorage, AsyncResource } from "node:async_hooks";
import { EventEmitter } from "node:events";
import { spawn } from "node:child_process";
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";
import * as net from "node:net";
import { setTimeout as sleep } from "node:timers/promises";

const als = new AsyncLocalStorage<string>();
const other = new (AsyncLocalStorage as any)({ defaultValue: 7, name: "other" });
const log = (what: string): void => console.log(what, als.getStore(), other.getStore());
log("outside");
console.log((als as any).name === "", other.name);
console.log(als.run("a", (x: number, y: number) => { log("in a"); return x + y; }, 1, 2));
try { als.run("t", () => { throw new Error("out"); }); } catch (e) { log("caught " + (e as Error).message); }

// A top-level immediate can run before or after a short timer. Require
// context propagation across every boundary in a causal order. Start main
// from its original context only once the chain has actually completed.
let timersDone!: () => void;
const timers = new Promise<void>((resolve) => { timersDone = resolve; });
als.run("b", () => {
  other.run(1, () => {
    als.run("c", () => log("nested"));
    log("after nested");
    als.exit(() => log("exit"));
    setImmediate(() => {
      log("immediate");
      setTimeout(() => {
        log("timeout");
        const iv = setInterval(() => {
          log("interval");
          clearInterval(iv);
          timersDone();
        }, 1);
      }, 1);
    });
    process.nextTick(() => log("tick"));
    queueMicrotask(() => log("microtask"));
    Promise.resolve().then(() => log("then"));
  });
});

async function job(name: string): Promise<string> {
  await null;
  log(name + " 1");
  await sleep(10);
  log(name + " 2");
  for await (const x of gen()) log(name + " gen " + x);
  return als.getStore() + "!";
}
async function* gen(): AsyncGenerator<number> {
  yield 1;
  await sleep(1);
  log("inside gen");
  yield 2;
}

// the context of then() counts, not of resolve()
let release: (v: string) => void = () => {};
const gate = new Promise<string>((r) => { release = r; });
als.run("waiter", () => { gate.then((v) => log("gate " + v)); });
als.run("resolver", () => release("open"));
// a thenable's then runs in the context that resolved with it
als.run("thenable", () => { Promise.resolve({ then(f: (v: string) => void) { log("in then"); f("v"); } } as any).then((v) => log("got " + v)); });

// emitters do not carry a context; resources do
const em = new EventEmitter();
als.run("listener", () => em.on("x", () => log("event")));
als.run("emitter", () => em.emit("x"));
const res = als.run("resource", () => new AsyncResource("R"));
als.run("else", () => { console.log(res.runInAsyncScope((a: number) => { log("scope"); return a; }, null, 5)); log("after scope"); });
const bound: any = als.run("bound", () => AsyncResource.bind((a: string) => { log("bound " + a); return a.length; }));
console.log(bound("xyz"));
const snap = als.run("snap", () => AsyncLocalStorage.snapshot());
als.run("no", () => snap(() => log("snapshot")));
class R2 extends AsyncResource { constructor() { super("R2"); } }
console.log(Object.keys(new R2()), als.run("same", () => als.run("same", () => als.getStore())));

const main = async (): Promise<void> => {
  console.log(await Promise.all([als.run("j1", job, "j1"), als.run("j2", job, "j2")]));
  log("main");
  als.enterWith("entered");
  await null;
  log("entered");
  await als.run("io", async () => {
    await fsp.readFile("/proc/self/stat");
    log("fsp");
    await new Promise<void>((r) => fs.readFile("/proc/self/stat", () => { log("fs"); r(); }));
    await new Promise<void>((r) => {
      const c = spawn("/bin/echo", ["hi"]);
      c.stdout.on("data", (d: Buffer) => log("data " + String(d).trim()));
      c.on("exit", () => log("child exit"));
      c.on("close", () => { log("child close"); r(); });
    });
    await new Promise<void>((r) => {
      const server = net.createServer((s) => { log("connection"); s.end("bye"); });
      server.listen(0, "127.0.0.1", () => {
        log("listening");
        const s = als.run("client", () => net.connect((server.address() as net.AddressInfo).port, "127.0.0.1"));
        s.on("data", (d: Buffer) => log("socket " + String(d)));
        s.on("close", () => { log("socket close"); server.close(() => { log("server close"); r(); }); });
      });
    });
    als.disable();
    log("disabled");
  });
  log("after io");
  try { (als as any).run("x", 5); } catch (e) { console.log((e as Error).name); }
  log("end");
  for (const bad of [null, 5, []]) try { new (AsyncLocalStorage as any)(bad); console.log("ok"); } catch (e) { console.log((e as any).code); }
};
timers.then(() => { setTimeout(main, 1); });
for (const f of [undefined, null, true, "s", 5, {}]) try { Reflect.apply(f as any, null, []); } catch (e) { console.log(String(e)); }
console.log(Reflect.apply(Math.max, null, { length: 2, 0: 3, 1: 9 } as any));
try { Reflect.apply(Math.max, null, 5 as any); } catch (e) { console.log(String(e)); }
