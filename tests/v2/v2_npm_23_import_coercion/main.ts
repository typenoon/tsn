// Argument evaluation precedes import(), conversion is part of the call,
// and only the selected module body is deferred.
function load(value: any) { return import(value); }

async function main() {
  let path = "./a.ts";
  const request = load({
    get then() { throw new Error("adopted the input"); },
    valueOf() { return "./b.ts"; },
    toString() { console.log("convert", path); return path; }
  });
  path = "./b.ts";
  console.log("returned");
  console.log("loaded", (await request).name);
  console.log("hook", (await load({
    [Symbol.toPrimitive](hint: string) { console.log("hint", hint); return path; }
  })).name);

  const marker = {};
  function fail(): any { throw marker; }
  try { await import(fail()).catch(() => console.log("unexpected rejection")); }
  catch (e) { console.log("argument", e === marker); }

  // The rejection is internal to import(), even if user code replaced Promise.reject.
  const reject = Promise.reject;
  Promise.reject = () => { throw new Error("called user reject"); };
  const rejected = load({ toString: fail });
  Promise.reject = reject;
  console.log("after conversion failure");
  await rejected.catch((e) => console.log("rejected", e === marker));
  await load(Symbol("path")).catch((e) => console.log("symbol", e instanceof TypeError));
  console.log("cached", await import("./a.ts") === await request, (await import("./b.ts")).name);
}
main();
