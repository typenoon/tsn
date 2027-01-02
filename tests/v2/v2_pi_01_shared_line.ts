export {};
// several error locations on one line share that line's text (Node's uncaught-error report prints the line)
let f: (x: number) => number, g: (x: number) => number;
f = (x) => { if (x > 2) { const e = new TypeError("big " + x); throw e; } return x * 2; }; g = (y) => f(y) + f(y + 1); const k = g(0) + f(1);
function h(s: string) { try { g(5); } catch (e) { console.log(s, (e as Error).message); } }
h("caught:"); h("again:");
console.log(g(0), k);
console.log(g(1), g(2));
// tsn-node-source-map
