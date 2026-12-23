// The C test mutates its input buffers after these calls. Only the subviews
// keep the copied backing stores alive across calls and allocation pressure.
type TsnHandle = number;

declare function verifyBytes(u: Uint8Array, c: Uint8ClampedArray, i: Int8Array): boolean;
declare function verifyWords(u: Uint16Array, i: Int16Array, w: Uint32Array, s: Int32Array): boolean;
declare function verifyFloats(f: Float32Array, d: Float64Array): boolean;
declare function echoHandle(id: TsnHandle, enabled: boolean): TsnHandle;
declare function failHost(): number;
declare function tryReentry(): boolean;

let u8: Uint8Array = new Uint8Array(0);
let clamped: Uint8ClampedArray = new Uint8ClampedArray(0);
let i8: Int8Array = new Int8Array(0);
let u16: Uint16Array = new Uint16Array(0);
let i16: Int16Array = new Int16Array(0);
let u32: Uint32Array = new Uint32Array(0);
let i32: Int32Array = new Int32Array(0);
let f32: Float32Array = new Float32Array(0);
let f64: Float64Array = new Float64Array(0);

export function saveBytes(u: Uint8Array, c: Uint8ClampedArray, i: Int8Array): void {
    u8 = u.subarray(1, 3);
    clamped = c.subarray(1, 3);
    i8 = i.subarray(1, 3);
    clamped[0] = 300;
    clamped[1] = -3;
}

export function saveWords(u: Uint16Array, i: Int16Array, w: Uint32Array, s: Int32Array): void {
    u16 = u.subarray(1, 3);
    i16 = i.subarray(1, 3);
    u32 = w.subarray(1).subarray(1, 3);
    i32 = s.subarray(1, 3);
}

export function saveFloats(f: Float32Array, d: Float64Array): void {
    f32 = f.subarray(1, 3);
    f64 = d.subarray(1, 3);
}

export function readViews(): boolean {
    return verifyBytes(u8, clamped, i8) && verifyWords(u16, i16, u32, i32)
        && verifyFloats(f32, f64);
}

export function wrongKind(): boolean {
    // Same element width, different kind. The cast must not bypass validation.
    return verifyBytes(u8, clamped, u8 as unknown as Int8Array);
}

export function viewLength(d: Float64Array): number {
    return d.length;
}

let scratch = new Uint8Array(0);
export function pressure(): number {
    let sum = 0;
    for (let i = 1; i <= 64; ++i) {
        scratch = new Uint8Array(65536);
        scratch[65535] = i;
        sum += scratch[65535];
    }
    return sum;
}

export function roundTrip(id: TsnHandle, enabled: boolean): TsnHandle {
    return echoHandle(id, enabled);
}

export function toHandle(n: number): TsnHandle {
    return n;
}

export function passHandle(n: number): TsnHandle {
    return echoHandle(n, true);
}

export function hostError(): number {
    return failHost() + 1;
}

export function scriptError(): void {
    throw new Error("edge exception");
}

export function reenter(): boolean {
    return tryReentry();
}

export function ping(n: number): number {
    return n + 1;
}
