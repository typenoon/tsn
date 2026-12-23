// A legacy constructor inherits Writable's prototype and initializes this
// without using an ES class. Exercise both the call and the factory forms.
import { Writable } from "node:stream";
import { Writable as Bare } from "stream";

const log: string[] = [];
function Sink(this: any) {
  const result = (Bare as any).call(this, {
    objectMode: true,
    highWaterMark: 3,
    write(this: any, chunk: { id: string }, _enc: string, done: () => void) {
      log.push(chunk.id + ":" + (this instanceof (Sink as any)));
      done();
    },
    final(done: () => void) {
      log.push("final");
      done();
    },
  });
  console.log("inherited", result === undefined, this instanceof Writable);
}
Sink.prototype = Object.create(Writable.prototype);
const sink: Writable = new (Sink as any)();
console.log(sink.writableObjectMode, sink.writableHighWaterMark, sink.write({ id: "first" }));
sink.on("finish", () => console.log(log.join(","), sink.writableFinished));
sink.end({ id: "last" });

const target = Object.create(Writable.prototype);
console.log("apply", (Writable as any).apply(target, [{ highWaterMark: 9 }]) === undefined, target.writableHighWaterMark);
const plain = {};
const fresh = (Writable as any).call(plain, { highWaterMark: 5 });
console.log("other", fresh instanceof Writable, fresh.writableHighWaterMark, Object.keys(plain).length);
const called = (Writable as any)({ highWaterMark: 7 });
console.log("factory", called instanceof Bare, called.writableHighWaterMark);
console.log("new", new Writable({ highWaterMark: 8 }).writableHighWaterMark);
