// The edge to first reaches a module already popped from the DFS stack.
// Each callback happens after the binding it reads, even within a pattern.
import { getX, getSnapshot, getA, getP } from "./first.ts";
export var initial = 1;
// The live alias already sees x while the default expression is still pending.
export let x = 2, y = getX(), pending = getSnapshot();
export { x as live };
export default x;
x = 9;
export const [a, b = getA()] = [3];
export const { p, q = getP() } = { p: 4, q: undefined };
