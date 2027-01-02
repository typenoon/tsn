export {};
// the uncaught report of a failing property store: source excerpt and caret at the end of the target, as V8 places it
// (cases-reject/despecial_r01: the store had no location, so the report lacked the excerpt and the stack)
class Counter { n!: number; constructor() { Object.defineProperty(this, "n", { value: 0, writable: false }); } }
const c: any = new Counter();
console.log("before");
c.n += 2;
// tsn-node-source-map
