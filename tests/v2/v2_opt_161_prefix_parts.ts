export {};
function test(o: any, part: any) { return o.startsWith(`${part}+`); }
function parts(s: string, a: string, b: string) { return s.startsWith(`${a}${b}`); }
function retained(o: string, a: string) {
    const t = `${a}+`;
    return [o.startsWith(t), t, o.startsWith(t, 1)];
}
const samples = ["", "a", "+", "a+", "é", "文", "😀", "\ud83d", "\ude00", "xy".repeat(127), "z".repeat(256)];
let hits = 0;
for (const a of samples) {
    for (const b of samples) {
        const s = a + b;
        const slice = ("start/" + s + "/end").slice(6, 6 + s.length);
        for (const t of [s, slice, "!" + s, s.slice(0, -1), a, b]) {
            if (parts(t, a, b) !== (t.slice(0, s.length) === s)) throw new Error("parts");
            if (test(t, a) !== (t.slice(0, a.length + 1) === a + "+")) throw new Error("tail");
            hits++;
        }
    }
}
console.log(hits, parts("😀", "\ud83d", "\ude00"));
console.log(retained("!a+", "a").join("|"));
const custom = { tag: "custom", startsWith(...args: string[]) { return this.tag + args.length + args[0]; } };
for (const x of [true, null, 3, -0, 1n, undefined, "a", "文"]) console.log(test(custom, x), test(String(x) + "+", x));
