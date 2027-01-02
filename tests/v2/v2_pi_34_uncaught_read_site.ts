export {};
// the place of an uncaught error raised by a property read, under a native's callback
const o: any = { get boom(): any { return undefined; }, a: { b: null } };
function read(x: any): any {
  const first = x.a.b;
  return [first, x.boom.name];
}
console.log([1].map(() => { try { return read(o); } catch (e) { return (e as Error).message; } }));
[o].forEach((x) => { console.log(x.a.b === null); console.log(x.a.b.c.d); });
// tsn-node-source-map
