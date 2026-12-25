export {};
// A guarded native can miss. Get the target once, before evaluating the arguments.
let trace = "";
const own = {
    tag: "ok",
    get startsWith() {
        trace += "G";
        return function(this: any, s: string) { trace += "C"; return this.tag + s; };
    },
};
const boom = { get startsWith(): any { trace += "B"; throw "getter"; } };
function arg(fail: boolean) {
    trace += "A";
    return { toString() { trace += "T"; if (fail) throw "argument"; return "x"; } };
}
function call(o: any, fail: boolean) {
    trace = "";
    try {
        console.log(o.startsWith(`${arg(fail)}!`), trace);
    } catch (e) {
        console.log(typeof e === "string" ? e : (e as Error).name, trace);
    }
}
for (const o of [own, boom, "x!", null, undefined]) {
    call(o, false);
    call(o, true);
}

function replace(o: any) {
    return o.replace(/abc/g, (o.replace = () => "new", "x"));
}
const seen: RegExp[] = [];
function save(re: RegExp) { seen.push(re); return "old"; }
const receiver = { replace: save };
console.log(replace(receiver));
receiver.replace = save;
console.log(replace(receiver), seen.length, seen[0] !== seen[1]);

function read(o: any) {
    trace = "";
    return [o.slice((trace += "A", 0)), trace];
}
console.log(read({ get slice() { trace += "G"; return () => 1; } }).join(","));

// A guarded string native must not share a literal with a custom target,
// even when there are more arguments than the runtime's small call buffer.
function many(o: any) { return o.match(/a/, 1, 2, 3, 4, 5, 6, 7, 8); }
const custom = { match: save };
console.log(many(custom), many(custom), seen[2] !== seen[3]);
