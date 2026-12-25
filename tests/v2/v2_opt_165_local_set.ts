export {};

// Each iteration starts empty. A repeated key, including NaN and -0,
// leaves a singleton. Promotion must preserve the first and all later keys.
function probe(xs: unknown[]): string {
    let result = "";
    for (let i = 0; i < xs.length; i++) {
        const s = new Set<unknown>();
        const a = xs[i];
        const b = xs[(i + 1) % xs.length];
        const c = xs[(i + 2) % xs.length];
        if (s.has(a)) throw new Error("old receiver");
        s.add(a);
        s.add(a);
        result += s.has(b) ? "+" : "-";
        s.add(b);
        s.add(c);
        if (!s.has(a) || !s.has(b) || !s.has(c)) throw new Error("lost key");
    }
    return result;
}
const obj = { n: 1 };
const sym = Symbol("q");
console.log(probe([NaN, NaN, -0, 0, null, undefined, obj, obj, { n: 1 },
                   sym, sym, Symbol("q"), 7n, 7, "共同", "x共同".slice(1)]));

function nested(n: number): number {
    const a = new Set<number>();
    const b = new Set<number>();
    a.add(n);
    b.add(n + 1);
    let sum = 0;
    try {
        if (n === 0) throw new Error("stop");
        sum = nested(n - 1);
    } catch {
        sum = 1;
    }
    if (!a.has(n) || !b.has(n + 1) || a.has(n + 1)) throw new Error("shared slot");
    return n + sum;
}
console.log(nested(8));

// These receivers need their object identities, including the result of add.
function retained(key: unknown): Set<unknown> {
    const s = new Set<unknown>();
    s.add(s);
    return s.add(key);
}
const saved = retained(obj);
console.log(saved.has(saved), saved.has(obj), saved.size, saved === retained(obj));
