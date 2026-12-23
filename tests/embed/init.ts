declare function onStart(id: number): boolean;
const allowed = onStart(42);
if (!allowed) throw new Error("start refused");

export function hello(): number {
    return 17;
}

// Converting an exception to a message can itself throw.
export function badMessage(): void {
    throw { toString() { throw new Error("secondary"); } };
}

// No typed array constructor in the module. The host supplies the only view.
export function readByte(bytes: Uint8Array): number {
    return bytes[0];
}
