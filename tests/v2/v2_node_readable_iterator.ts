// Readable async iteration. Check what other consumers can observe, without
// assuming how the network splits data or how long a microtask takes.
import { Readable } from "node:stream";

function fresh() {
  return new Readable({ objectMode: true, read() {} });
}
function turn() {
  return new Promise<void>(resolve => setImmediate(() => resolve()));
}

async function main() {
  const unopened = fresh();
  const cold: any = unopened[Symbol.asyncIterator]();
  console.log("cold", cold.stream === unopened, unopened.listenerCount("readable"));
  await cold.return();
  console.log("unused", unopened.destroyed);
  unopened.destroy();

  const buffered = fresh();
  buffered.push("a");
  buffered.push(Promise.resolve("b"));
  buffered.push("c");
  const iter: any = buffered.iterator({ destroyOnReturn: false });
  const events: string[] = [];
  const first = iter.next().then((r: any) => events.push("first=" + r.value));
  const second = iter.next().then((r: any) => events.push("second=" + r.value));
  const last = iter.return(Promise.resolve(42)).then((r: any) => events.push("last=" + r.value));
  console.log("queued", buffered.readableLength);
  queueMicrotask(() => events.push("tick"));
  await Promise.all([first, second, last]);
  console.log(events.join(","), buffered.destroyed, buffered.listenerCount("readable"), buffered.read());
  buffered.destroy();

  // A pending next must not read synchronously inside a readable listener.
  // A different listener can consume the chunk before the iterator resumes.
  const source = fresh();
  const waiting = source[Symbol.asyncIterator]();
  const pending = waiting.next();
  await turn();
  source.once("readable", () => console.log("listener", source.read()));
  source.push("x");
  await turn();
  source.push("y");
  source.push(null);
  console.log("iterator", (await pending).value, (await waiting.next()).done);

  // Premature close rejects only the active read. The queued one is done.
  const closed = fresh();
  closed.destroy();
  await turn();
  const reader = closed[Symbol.asyncIterator]();
  const one = reader.next().catch((e: any) => e.code);
  const two = reader.next();
  console.log("closed", await one, (await two).done);
}

const timer = setTimeout(() => { throw new Error("iterator stalled"); }, 5000);
main().then(() => clearTimeout(timer), e => {
  clearTimeout(timer);
  console.error(e);
  process.exitCode = 1;
});
