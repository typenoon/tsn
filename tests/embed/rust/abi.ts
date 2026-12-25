type TsnHandle = number;

declare function emitPoints(label: string, xy: Float32Array, id: TsnHandle, active: boolean): number;
declare function recordTick(): void;

export function tryDraw(label: string, xy: Float32Array, id: TsnHandle, active: boolean): boolean {
    const count = emitPoints(label, xy.subarray(1, 3), id, active);
    recordTick();
    return count === 2;
}

export function asHandle(value: number): TsnHandle {
    return value;
}

export function resetFrame(): void {}

// Check that every other supported element type has the right pointer type.
export function lengths(u: Uint8Array, c: Uint8ClampedArray, i: Int8Array,
                        u16: Uint16Array, i16: Int16Array, u32: Uint32Array,
                        i32: Int32Array, d: Float64Array): number {
    return u.length + c.length + i.length + u16.length
        + i16.length + u32.length + i32.length + d.length;
}
