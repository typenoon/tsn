export {};
// IteratorBindingInitialization and IteratorDestructuringAssignmentEvaluation.
// The callbacks deliberately throw distinct values. Trace order and identity,
// including both sides of nested IteratorClose, are compared with Node.
const events: string[] = [];
const original = new Error("consumer");
function fail(): never { events.push("fail"); throw original; }
function run(label: string, f: () => void) {
  try { f(); } catch (e) { events.push(e === original ? "original" : e instanceof TypeError ? "TypeError" : String(e)); }
  console.log(label, events.join(" "));
  events.length = 0;
}
function stream(mode: string, value: any = undefined, tag = ""): any {
  return {
    [Symbol.iterator]() {
      events.push(tag + "open");
      let i = 0;
      return {
        next() {
          events.push(tag + "next");
          if (mode === "next") throw "step";
          if (mode === "primitive") return 3;
          const index = i++;
          return {
            get done() {
              events.push(tag + "done");
              if (mode === "done") throw "done";
              return mode === "empty" || index >= 2;
            },
            get value() {
              events.push(tag + "value");
              if (mode === "value") throw "value";
              return index === 0 ? value : 2;
            },
          };
        },
        get return() {
          events.push(tag + "get-return");
          if (mode === "getter") throw "getter";
          if (mode === "missing") return null;
          if (mode === "invalid") return 7;
          return function () {
            events.push(tag + "return");
            if (mode === "throw") throw "close";
            if (mode === "bad") return false;
            return { done: true };
          };
        },
      };
    },
  };
}
function* rows() { try { yield undefined; yield 2; } finally { events.push("finally"); } }
run("generator", () => { const [x = fail()] = rows(); events.push(String(x)); });
run("assignment", () => { let x: number; [x = fail()] = rows(); events.push(String(x)); });
function parameter([x = fail()]: Iterable<number | undefined>) { events.push(String(x)); }
run("parameter", () => parameter(rows()));
run("nested", () => { const [[x = fail()]] = stream("throw", stream("throw", undefined, "i"), "o"); events.push(String(x)); });
run("nested-step", () => { const [[x]] = stream("throw", stream("value", undefined, "i"), "o"); events.push(String(x)); });
run("nested-normal", () => { const [[x]] = stream("throw", stream("getter", 3, "i"), "o"); events.push(String(x)); });
run("null", () => { const [{ x }] = stream("throw", null); events.push(String(x)); });
run("setter", () => { const o = { set x(v: number) { fail(); } }; [o.x] = stream("throw", 7); });
run("target", () => { const o: number[] = []; [o[fail()]] = stream("throw"); });
run("rest-target", () => { const o: number[][] = []; [...o[fail()]] = stream("throw"); });
run("rest-store", () => { const o = { set x(v: number[]) { fail(); } }; [...o.x] = stream("throw"); });
run("outer-loop", () => { for (const [x = fail()] of stream("throw", rows())) events.push(String(x)); });
for (const mode of ["ok", "missing", "throw", "getter", "invalid", "bad", "empty", "next", "primitive", "done", "value"]) {
  run(mode + "-default", () => { const [x = fail()] = stream(mode); events.push(String(x)); });
  run(mode + "-normal", () => { const [x = 0] = stream(mode); events.push(String(x)); });
  run(mode + "-skip", () => { const [,] = stream(mode); });
  run(mode + "-assign-skip", () => { [,] = stream(mode); });
}
run("empty-pattern", () => { const [] = stream("ok"); });
run("elision", () => { const [, x] = stream("ok"); events.push(String(x)); });
run("pair", () => { for (const [, v] of new Map([["a", 9]])) events.push(String(v)); });
run("pair-fallback", () => { for (const [, v] of [stream("ok")]) events.push(String(v)); });
