// tsn-env: TSN2_CLOSED_COUNT=1
// A getter installed through an alias can observe the receiver, even in a
// function whose ordinary built-in calls would otherwise be frame-local.
export {};
const proto: any = Set.prototype;
const original = proto.has;
const seen: Set<number>[] = [];
function patch(o: any) {
    Object.defineProperty(o, "has", {
        configurable: true,
        get(this: Set<number>) {
            seen.push(this);
            return original;
        },
    });
}
function local(n: number): boolean {
    if (n < 0) return local(-n);
    const s = new Set<number>();
    s.add(n);
    patch(proto);
    return s.has(n);
}
function shared(s: Set<number>, n: number): boolean {
    if (n < 0) return shared(s, -n);
    return s.has(n);
}
const other = new Set<number>();
const a = local(-3);
const b = shared(other, -3);
Object.defineProperty(proto, "has", { configurable: true, writable: true, value: original });
console.log(a, b, seen.length, seen[0]?.size, seen[1] === other);
//= true false 2 1 true
//= tsn: sealed write: Set.prototype.has (define) x2
