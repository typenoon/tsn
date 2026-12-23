// Standalone node:test mocks, without registering or running a test suite.
import { mock } from "node:test";

const empty = mock.fn();
console.log("empty", empty(1, "two"), empty.mock.callCount(), empty.mock.calls[0].arguments.join(","));
function add(this: { base: number }, n: number) { return this.base + n; }
const f = mock.fn(add);
const obj = { base: 7, f };
console.log(f.name, f.length, obj.f(5), f.call(obj, 3));
const records = f.mock.calls;
const one = records[0];
console.log(Object.keys(one).join(","), Object.getPrototypeOf(one) === null);
console.log(one.this === obj, one.arguments[0], one.result, one.error, one.target, one.stack instanceof Error);
records.pop();
console.log("copy", records.length, f.mock.callCount(), f.mock.calls[0] === one);

const scale = (n: number) => n * 2;
const g = mock.fn(scale, (n: number) => n * 3, { times: 2 });
g.mock.mockImplementationOnce((n: number) => n * 4, 1);
console.log("times", g(2), g(3), g(4), g.mock.callCount());
g.mock.mockImplementation((n: number) => n + 3);
g.mock.mockImplementationOnce(() => 99);
g.mock.mockImplementationOnce(() => 100);
console.log("once", g(1), g(2));
g.mock.resetCalls();
console.log("reset", g.mock.callCount(), g(1), g(1), g(1));

const sentinel = new Error("broken");
g.mock.mockImplementationOnce(() => { throw sentinel; });
try { g(41); } catch (e) { console.log("same", e === sentinel); }
const last = g.mock.calls[g.mock.callCount() - 1];
console.log(last.error === sentinel, last.result, last.arguments[0], last.this === undefined, g(5));

class Point {
  x: number;
  constructor(x: number) { this.x = x; }
}
const C = mock.fn(Point);
const point = new C(17);
const ctor = C.mock.calls[0];
console.log("construct", point.x, point instanceof Point, ctor.target === Point, ctor.this === point, ctor.result === point);

for (const times of [0, 0.5, "1", null]) {
  try { mock.fn(scale, { times: times as any }); } catch (e: any) { console.log(e.name, e.code, e.message); }
}
try { g.mock.mockImplementationOnce(scale, 0); } catch (e: any) { console.log(e.name, e.code, e.message); }
try { g.mock.mockImplementation(3 as any); } catch (e: any) { console.log(e.name, e.code, e.message); }
g.mock.mockImplementation(() => 66);
mock.restoreAll();
console.log("restoreAll", g(1));
g.mock.mockImplementation(() => 88);
mock.reset();
console.log("reset tracker", g(1));
g.mock.mockImplementation(() => 77);
mock.restoreAll();
console.log("detached", g(1));
g.mock.restore();
console.log("restore", g(1));

const alt = (mock.fn as any)({ times: 1 });
console.log("defaults", empty.name, empty.length, alt.name, alt.length, alt(), alt.mock.callCount());
const thrower = (x: number) => x + 1;
const token = { id: 21 };
const once = mock.fn(thrower, () => { throw token; }, { times: 1 });
try { once(2); } catch (e) { console.log("same", e === token); }
console.log("once", once.mock.calls[0].error === token, once(9));
const queued = mock.fn((n: number) => n + 4, { times: 1 });
queued.mock.mockImplementationOnce(() => 2, 1);
queued.mock.restore();
queued.mock.resetCalls();
console.log("queue", queued(1), queued(2), queued(3));
const nested = mock.fn((n: number): number => n + 10);
nested.mock.mockImplementationOnce((n: number): number => nested(n + 1) + 1);
console.log("recursive", nested(5), nested.mock.calls.map(c => c.arguments[0]).join(","));
const asyncFn = mock.fn(async (n: number) => n + 1);
const result = asyncFn(13);
console.log("promise", asyncFn.mock.calls[0].result === result);
result.then(n => console.log("resolved", n));
mock.reset();
