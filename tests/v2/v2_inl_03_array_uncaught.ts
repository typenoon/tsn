// An uncaught TypeError raised inside a TS-written built-in (lib/js/array.ts): the report names the user's call site.
const xs = [1, 2, 3];
console.log(xs.map((x) => x + 1).join(","));
const cb: any = 5;
console.log(xs.filter(cb));
// tsn-node-source-map
