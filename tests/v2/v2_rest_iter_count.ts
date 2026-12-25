// tsn-env: TSN2_CLOSED_COUNT=1
// Count mode lets an unpredicted write to a built-in prototype proceed.
// A replacement iterator can retain the rest array after the call returns.
export {};
let saved: number[] = [];
function custom(this: number[]) {
    saved = this;
    let used = false;
    return {
        next() {
            if (used) return { done: true, value: 0 };
            used = true;
            return { done: false, value: 71 };
        },
    };
}
function rest(...args: number[]) {
    let v = 0;
    for (const n of args) v += n;
    return v;
}
const p: any = Object.getPrototypeOf([1]);
const k = Symbol.iterator;
const it = p[k];
p[k] = custom;
const v = Reflect.apply(rest, null, [40, 50]);
p[k] = it;
const other = Reflect.apply(rest, null, [11, 12]);
console.log(v, saved[1], other);
// The suite captures both the program output and the count-mode diagnostic.
//= 71 50 23
//= tsn: sealed write: Array.prototype.Symbol.iterator (set) x2
