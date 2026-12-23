// The ordinary split path converts the limit before the separator, even at zero.
const events: string[] = [];
const token = new Error("separator");
const sep = { toString() { events.push("string"); return ":"; } };
const bad = { toString() { events.push("throw"); throw token; } };
const zero = { valueOf() { events.push("limit"); return 0; } };
const throwingLimit = { valueOf() { events.push("stop"); throw new Error("limit"); } };

function split(s: string, separator: any, limit: any) {
  events.length = 0;
  try {
    console.log(JSON.stringify(s.split(separator, limit)), events.join(","));
  } catch (e) {
    console.log(e === token ? "same error" : (e as Error).name, events.join(","));
  }
}

split("a:b", bad, 0);
split("", sep, zero);
split("a:b", sep, 2 ** 32);
split("a:b", sep, 2);
split("a:b", bad, throwingLimit);
split("a:b", Symbol(":"), 0);
split("a:b", undefined, 0);
split("a:b", undefined, 1);
split("a:b", { [Symbol.toPrimitive](hint: string) { events.push(hint); return ":"; } }, NaN);
split("a:b", {
  [Symbol.split](s: string, limit: unknown) {
    events.push("custom");
    return [s, limit === throwingLimit];
  },
  toString: bad.toString
}, throwingLimit);
