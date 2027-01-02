export {};
// the place of an uncaught error raised by a method call, in a function that is in no loop
class Box { items: any = { list: [1, 2, 3] }; deep(): any { return this.items; } }
function inner(b: any, n: number): number {
  const a = b.deep().list.map((x: number) => x + n);
  try { b.deep().nothing(); } catch (e) { console.log((e as Error).message); }
  try { b.deep().nothing.more(); } catch (e) { console.log((e as Error).message); }
  return a.length + b.deep().missing(a);
}
console.log(inner(new Box(), 2));
// tsn-node-source-map
