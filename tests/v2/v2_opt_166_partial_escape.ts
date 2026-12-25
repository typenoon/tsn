export {};

// A value on the bypass path and a mutated object on the other path
// meet just before the reads. The same alias can be published twice.
const held: any[] = [];
let ticks = 0;
function field(x: number) {
    ++ticks;
    return { value: x };
}
function inspect(n: number, publish: (v: any) => void) {
    const p = { x: field(n), y: field(n + 1) };
    const a = [field(n + 2), field(n + 3)];
    const alias = p;
    if (n & 1) { publish(alias); publish(a); }
    if (n & 2) { publish(a); publish(p); }
    return [p.x.value, alias.y.value, a[0].value, a[1].value, a.length, ticks].join("/");
}
function keep(v: any) {
    held.push(v);
    if (Array.isArray(v)) {
        v[0] = { value: v[0].value * 3 };
        v.push(v[1]);
    } else {
        v.y = { value: 7 - v.y.value };
    }
}
for (let i = 0; i < 8; ++i) {
    console.log(inspect(i, keep));
    const k = held.length;
    if ((i & 3) === 3) console.log(held[k - 4] === held[k - 1], held[k - 3] === held[k - 2]);
}
console.log(held[0] === held[3], held[0].y.value, held[1].length);

// Revisit a publication in a loop and then re-enter the definition.
// An exception can also carry the already published object to the caller.
let last: number[] | undefined;
function loop(n: number, fail: boolean) {
    let sum = 0;
    for (let i = 0; i < n; ++i) {
        const a = [i, i + 1];
        for (let j = 0; j < i; ++j) {
            if (j === 0) last = a;
            if (last !== a) throw new Error("identity");
            last[1]++;
        }
        if (fail && i === 3) throw a;
        sum += a[1];
    }
    return sum;
}
console.log(loop(7, false));
try { loop(6, true); } catch (e) { console.log(e === last, last?.[1]); }

// Two reads in a short return expression. After publication the first
// getter changes the second property, and the next invocation can throw.
function shortReturn(n: number, publish: (v: any) => void) {
    const p = { x: n, y: n + 2 };
    if (n !== 0) publish(p);
    return p.x * 17 + p.y;
}
function install(p: any) {
    const n = p.x;
    Object.defineProperty(p, "x", { get() {
        p.y += 100;
        if (n === 2) throw p;
        return n + 10;
    } });
}
for (let i = 0; i < 3; ++i) {
    try { console.log(shortReturn(i, install)); }
    catch (e: any) { console.log("getter", e.y); }
}
