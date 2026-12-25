export {};
// Iterator acquisition may run user code and expose the array itself.
let starts = 0, closes = 0, reads = 0;
let saved: any;
function custom(this: number[]) {
    saved = this;
    starts++;
    return {
        next() { return { done: false, value: 71 }; },
        return() { closes++; return { done: true, value: 0 }; },
    };
}
function pick(a: number[]) {
    for (const x of a) return x;
    return -1;
}
const a = [5, 6, 7];
console.log(pick(a));
(a as any)[Symbol.iterator] = custom;
console.log(pick(a), saved === a);
(a as any)[Symbol.iterator] = Array.prototype.values;
console.log(pick(a));
Object.defineProperty(a, Symbol.iterator, { get() { reads++; return custom; }, configurable: true });
console.log(pick(a), starts, closes, reads);
Object.defineProperty(a, Symbol.iterator, { get() { reads++; throw new Error("raised"); }, configurable: true });
try { pick(a); } catch (ex) { console.log((ex as Error).message, reads); }
delete (a as any)[Symbol.iterator];
console.log(pick(a));

function direct(n: number) {
    for (const x of [n, n + 1]) return x;
    return -1;
}
function rest(...args: number[]) {
    for (const x of args) return x;
    return -1;
}
const original = Array.prototype[Symbol.iterator];
(Array.prototype as any)[Symbol.iterator] = custom;
const d = direct(40), exposed = saved;
const r = rest(50, 51);
(Array.prototype as any)[Symbol.iterator] = original;
console.log(d, exposed[1], r, saved[1], starts, closes, direct(60));
