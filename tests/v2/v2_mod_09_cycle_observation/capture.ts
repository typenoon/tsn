import "./capture-first.ts";
export function set() { x = 7; }
// A declaration without an initializer preserves the earlier write.
export var x: number | undefined;
export const y = x;
