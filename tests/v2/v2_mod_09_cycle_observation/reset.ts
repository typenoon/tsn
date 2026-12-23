import "./reset-first.ts";
export function set() { x = 7; }
// An explicit initializer overwrites the earlier write.
export var x: number | undefined = undefined;
