type TsnHandle = number;
let previous: Float32Array | undefined;

// Even when both inputs point at the same host memory, each copy is
// independent. Keep one modified copy alive until the next call.
export function update(a: Float32Array, b: Float32Array, i: TsnHandle, delta: number, add: boolean): number {
    const old = previous;
    previous = a;
    a[i] += add ? delta : -delta;
    return (old ? old[i] : 0) + a[i] * 10 + b[i];
}

// The same entry can also receive an ordinary array from TypeScript.
export function sum(a: Uint32Array): number {
    let total = 0;
    for (let i = 0; i < a.length; ++i) total += a[i];
    return total;
}

export function fromScript(): number {
    const methods = { sum };
    return methods.sum([1.5, 2.25] as any);
}

export function args(a: Uint8Array, n: number): boolean {
    return arguments.length === 2 && arguments[0] === a && arguments[1] === n;
}
