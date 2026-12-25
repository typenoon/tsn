export {};
type Item = { text: string };
type Read = () => Item;

// The captured object can be published even when its getter is frame-local.
// Re-enter the producer and allocate before using the outer capture.
const items: Item[] = [];
function visit(read: Read, depth: number): string {
    if (depth === 3) throw new Error("skip");
    const prefix = depth > 0 ? produce(depth - 1) : "";
    const item = read();
    items.push(item);
    item.text += "!";
    return prefix + item.text;
}
function produce(depth: number): string {
    const item = { text: "v" + depth };
    try {
        return visit(() => item, depth);
    } catch (e) {
        return (e as Error).message;
    }
}
for (const n of [2, 4, 1, 0]) console.log(produce(n));
console.log(items.map(x => x.text).join("|"));

// A captured cell, an escaping parameter, a thrown callback and a suspended
// consumer must all keep the usual lifetime and identity.
const saved: Read[] = [];
function retain(read: Read) {
    saved.push(read);
    return read();
}
function raise(read: Read, fail: boolean) {
    if (fail) throw read;
    return read();
}
function* pause(read: Read) {
    yield "ready";
    yield read().text;
}
function prepare(n: number) {
    const o = { text: String(n) };
    const seen = retain(() => o);
    seen.text += ".";
    let x = o;
    retain(() => x);
    x = { text: "after" + n };
    try { raise(() => o, n > 0); } catch (e) { saved.push(e as Read); }
    return pause(() => o);
}
const a = prepare(1), b = prepare(2);
console.log(a.next().value, b.next().value, b.next().value, a.next().value);
console.log(saved.map(f => f().text).join("|"), saved[0] === saved[2], saved[0]() === saved[2]());
