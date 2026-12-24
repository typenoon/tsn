// An exported function can also be called as a method or escape through a global.
export function first(a: Uint32Array): number {
    return a[0] + arguments.length;
}

const obj = { first };
console.log(first(new Uint32Array([4294967295])));
console.log(obj.first([0.5] as any));
(globalThis as any).readFirst = first;
console.log((globalThis as any).readFirst(new Float32Array([2.25]), 0));
