export {};
function dense(x: number) {
    const a = [x, x + 1];
    a["1"] += 1;
    return a.length + a[1] + a["0"];
}
function other(x: number) {
    const a = [x, x + 1];
    (a as any)["01"] = 21;
    (a as any)["-0"] = 34;
    a.length = 1;
    return [a.length, a[0], a[1], (a as any)["01"], (a as any)["-0"]];
}
function record(n: number) {
    const r = { length: n, "1": 37 };
    r.length++;
    return r.length + r["1"];
}
console.log(dense(14), other(14).join("|"), record(14));

// Keep the elements alive across nested calls, exceptions and re-entry.
function walk(n: number): string {
    let s = "";
    for (const item of [{k: "a" + n}, {k: "b" + n}, {k: "c" + n}]) {
        if (item.k === "b1") break;
        try {
            if (n === 2) throw new Error(item.k);
            s += item.k + (n > 0 ? walk(n - 1) : "");
        } catch (e) {
            s += (e as Error).message + walk(n - 1);
        }
    }
    return s;
}
console.log(walk(3));
function rows(n: number) {
    let out = "";
    for (let i = 0; i < n; i++) {
        const [one, two] = ["A" + i, "B" + i];
        out += two + one;
    }
    return out;
}
console.log(rows(8));
function* paused() {
    for (const k of ["one", "two"]) yield k;
}
const a = paused(), b = paused();
console.log(a.next().value, b.next().value, b.next().value, a.next().value);
