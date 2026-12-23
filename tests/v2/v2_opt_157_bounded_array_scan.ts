// A scan of a fresh array can borrow the caller's frame. All argument
// expressions still run once, in order, even when the scan exits early.
let visits = "";
function arg(n: number) {
    visits += n;
    return n;
}
function sum(...args: number[]) {
    let n = 0;
    for (let i = 0; i < args.length; i++) {
        const x = args[i];
        if (x === 3) break;
        n += x;
    }
    return n;
}
console.log(sum(), sum(arg(1), arg(2), arg(3), arg(4)), visits);

// The elements can themselves escape, and must survive allocating calls.
let last = { x: 0 };
function walk(x: number) {
    const values = [{ x }, { x: x + 1 }, { x: x + 2 }];
    for (let i = 0; i < values.length; i++) {
        last = values[i];
        if (x > 0) walk(x - 1);
    }
}
walk(3);
console.log(last.x);

// A length test alone is insufficient. Here a negative property key
// exposes the receiver to a prototype getter, which retains it.
let saved: number[] = [];
Object.defineProperty(Array.prototype, "-1", {
    configurable: true,
    get(this: number[]) { saved = this; return 100; }
});
function negative(x: number) {
    const a = [x, x + 1];
    let total = 0;
    for (let i = -1; i < a.length; i++) total += a[i];
    return total;
}
const n = negative(8);
delete (Array.prototype as any)["-1"];
console.log(n, saved[0], saved[1]);

// A write, a shifted index, and a return all need the ordinary array.
function mutate(x: number) {
    const a = [x, x + 1, x + 2];
    for (let i = 0; i < a.length; i++) a[i] = a[i + 1] ?? x;
    return a;
}
console.log(mutate(6).join());
