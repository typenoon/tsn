// Evaluation order is first, next, leaf, main. Both later dependencies
// can be reached through these hoisted functions while first initializes.
import "./first.ts";
import snapshot, { initial, x, y, a, b, p, q, pending, live } from "./next.ts";
import named, { before } from "./leaf.ts";

export function readVar() { return initial; }
export function readX(): number { return live; }
export function readSnapshot(): number { return snapshot; }
export function readA(): number { return a; }
export function readP(): number { return p; }
export function readDefault() { return named; }
export function callLeaf() { return before(); }

console.log("late", initial, x, y, a, b, p, q, readDefault(), callLeaf(), pending, readSnapshot(), live);
