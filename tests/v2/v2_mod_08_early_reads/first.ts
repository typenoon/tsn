import { readVar, readX, readSnapshot, readA, readP, readDefault, callLeaf } from "./main.ts";

export function observe(read: () => number): number {
  try {
    return read();
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
    return -1;
  }
}
console.log("early", readVar(), observe(readX), observe(readDefault), observe(callLeaf));
export function getX(): number { return observe(readX); }
export function getSnapshot(): number { return observe(readSnapshot); }
export function getA(): number { return observe(readA); }
export function getP(): number { return observe(readP); }
