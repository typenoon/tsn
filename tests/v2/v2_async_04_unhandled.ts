export {};
// an async function that throws without a handler: Node reports the rejection after the synchronous code and exits 1
async function load(name: string): Promise<string> {
  if (name.length > 3) throw new TypeError("name too long: " + name);
  return name;
}
load("ok").then((v) => console.log("loaded", v));
load("toolong");
console.log("sync end");
// tsn-node-source-map
