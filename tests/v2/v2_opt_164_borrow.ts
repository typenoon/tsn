export {};

// A fresh array can have several synchronous readers and survive a nested
// invocation. The last reader can be on the exceptional edge.
function read(values: number[], depth: number): number {
    if (depth < 0) throw new Error("again");
    if (depth > 0) return nested(depth - 1) + values[0] + values[2];
    return values[0] + values[2] + values.length;
}
function nested(depth: number): number {
    const row = [depth, depth + 1, depth + 2];
    try {
        return read(row, depth) + read(row, depth - 1);
    } catch {
        return read(row, 0);
    }
}
console.log(nested(5));

// A method may change between calls, even if they have the same spelling.
const kept: number[][] = [];
const other = { set(a: number[], off: number) { kept.push(a); a[0] += off; } };
const targets: any[] = [new Float32Array(5), new Uint8Array(5), other];
function write(o: any, n: number): void {
    if (n < 0) return write(o, -n);
    o.set([n, n + 1, n + 2], 1);
}
for (let i = 0; i !== 12; ++i) write(targets[i % 3], i);
console.log(targets[0].join(","), targets[1].join(","), JSON.stringify(kept));
function repeat(o: any, n: number) {
    const xs = [n, n + 1, n + 2];
    for (let j = 0; j !== 3; ++j) o.set(xs, 1);
}
repeat(other, 17);
console.log(kept[4] === kept[6], kept[4][0]);
