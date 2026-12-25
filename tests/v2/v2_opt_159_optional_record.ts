export {};
let trace = "";
function note(n: number) {
    trace += n;
    if (n === 7) throw new Error("field");
    return "key:" + n;
}
function make(n: number) {
    if (n === 0) return null;
    if (n < 0) return undefined;
    return { key: note(n), value: n + 0.25, flag: n % 2 === 0, child: { id: n } };
}
function inspect(n: number): string {
    const row = make(n);
    if (!row) return "empty";
    const inner = n > 1 ? inspect(n - 1) : "-";
    const { key, value, flag, child } = row;
    child.id++;
    return key + "/" + value + "/" + flag + "/" + child.id + "/" + inner;
}
function scan(ns: number[]) {
    let result = "";
    for (const n of ns) {
        try {
            const row = make(n);
            if (!row) continue;
            const key = row.key;
            result += key + ":" + row.value + ";";
        } catch (e) {
            result += (e as Error).message;
        }
    }
    return result;
}
console.log(inspect(4), inspect(0), inspect(-1));
console.log(scan([2, 0, -1, 7, 3, 5, 0, 4]), trace);

// Absence must not expose stale locals. An unguarded read must still throw.
function unsafeRead(n: number) {
    const row = make(n);
    try { return row!.key; } catch (e) { return e instanceof TypeError; }
}
function keep(n: number) {
    const row = make(n);
    if (!row) return () => "empty";
    return () => row.key + (++row.child.id);
}
const first = keep(1), other = keep(2);
console.log(unsafeRead(0), unsafeRead(5), first(), other(), first(), trace);
function same(n: number) {
    const row = make(n);
    if (!row) return false;
    const alias = row;
    alias.key += "!";
    return row === alias && row.key === "key:" + n + "!";
}
console.log(same(4), same(0), trace);
