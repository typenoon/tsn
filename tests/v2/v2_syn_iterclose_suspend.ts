export {};
// Leaving a suspended default expression must close a still-live iterator.
// The close can replace a return completion but must preserve a throw.
const events: string[] = [];
function* source(fail: boolean) {
  try { yield undefined; yield 2; }
  finally { events.push("close"); if (fail) throw "close-error"; }
}
function* consume(fail: boolean): Generator<number, number, number> {
  const [x = yield 1] = source(fail);
  return x;
}
function* assign(fail: boolean): Generator<number, number, number> {
  let x: number;
  [x = yield 1] = source(fail);
  return x;
}
for (const start of [consume, assign]) {
  for (const fail of [false, true]) {
    for (const kind of ["next", "throw", "return"]) {
      const it = start(fail);
      events.push(String(it.next().value));
      try {
        const r = kind === "next" ? it.next(5) : kind === "return" ? it.return(6) : it.throw("original");
        events.push(String(r.value));
      } catch (e) { events.push(String(e)); }
      console.log(kind, fail, events.join(" "), it.next().done);
      events.length = 0;
    }
  }
}
async function asyncCase(fail: boolean, reject: boolean) {
  try {
    const [x = await (reject ? Promise.reject("original") : Promise.resolve(7))] = source(fail);
    events.push(String(x));
  } catch (e) { events.push(String(e)); }
  console.log("await", fail, reject, events.join(" "));
  events.length = 0;
}
for (const fail of [false, true]) {
  for (const reject of [false, true]) await asyncCase(fail, reject);
}
