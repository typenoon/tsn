declare function seeString(s: string): void;
declare function seeFrame(id: string, data: Uint16Array, title: string, label: string): boolean;

export function echo(value: string): number {
    seeString(value);
    return value.length;
}

// This export can also receive a plain array from a TypeScript caller.
export function mixedLength(value: string): number {
    let n = 0;
    while (n < value.length) ++n;
    return n;
}

export function fromScript(): number {
    const methods = { mixedLength };
    return methods.mixedLength([1, 2, 3] as unknown as string);
}

export function broken(): void {
    // Invalid as scalar values. Include a valid pair beside lone surrogates.
    seeString(String.fromCharCode(0xd800, 0x41, 0xdc00, 0xd83d, 0xde00));
}

export function badCast(): void {
    seeString(42 as unknown as string);
}

let id = "";
let data: Uint16Array = new Uint16Array(0);
let title = "";
export function save(key: string, pixels: Uint16Array, text: string): void {
    id = key.slice(2, -2);
    data = pixels.subarray(1, 3);
    title = text.slice(2, -2);
}

export function replay(): boolean {
    // Flattening the final rope may trigger GC after processing both
    // earlier slices and the typed array subview.
    return seeFrame(id, data, title, title + ":" + id);
}
