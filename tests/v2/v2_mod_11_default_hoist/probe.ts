import saved, { live, readBack } from "./main.ts";
export { default } from "./main.ts";

export function read() {
    try { return saved(); }
    catch (e) {
        if (e instanceof ReferenceError) return -1;
        throw e;
    }
}
export const early = read();
console.log(live());
export const reentered = readBack();
