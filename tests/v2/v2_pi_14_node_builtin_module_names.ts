// Exercise the dynamic lookup (including the fallback table) independently of literal imports.
import { channel } from "node:diagnostics_channel";
import { isSea } from "node:sea";
import proc from "node:process";

const get = Object.getOwnPropertyDescriptor(proc, "getBuiltinModule")!.value;
function call(id: unknown): any {
  return Reflect.apply(get, proc, [id]);
}
const name = "diagnostics_channel";
const full = "node:" + name;
const slice = ("a".repeat(64) + full + "b".repeat(64)).slice(64, 64 + full.length);
const narrow = ("汉".repeat(64) + name + "语".repeat(80)).slice(64, 64 + name.length);
for (const s of [name, full, slice, narrow, ["node", name].join(":")]) {
  const d = call(s);
  console.log("linked", d.channel === channel, d === call(name));
}
console.log("prefix", call("node:sea").isSea === isSea);
for (const s of ["", "node:", "node:node:process", "PROCESS", "sea", "test/reporters", "node:process\0",
                 "pro\0cess", "node:proceųs", "p\ud800ocess", "nóde:process", full + "z", "z".repeat(3000)]) {
  console.log("unknown", call(s) === undefined);
}
for (const v of [undefined, null, 0, true, {}, Symbol("fs")]) {
  try {
    console.log("unexpected", typeof call(v));
  } catch (e: any) {
    console.log("invalid", e.code);
  }
}
let count = 0;
const supplied = () => { count++; return "process"; };
console.log("once", call(supplied()) === proc, count);
const replaceable: any = proc;
replaceable.getBuiltinModule = function(this: unknown, id: string) {
  console.log("replacement", this === proc, id);
  return 42;
};
console.log("result", proc.getBuiltinModule("node:diagnostics_channel"));
replaceable.getBuiltinModule = get;
console.log("restored", call(slice).channel === channel, call("node:process") === proc);

// A public built-in can be unavailable in the executable. It must not be mistaken for an unknown package.
for (const id of ["node:http2", "http2", "node:vm"]) {
  let known = false;
  try {
    known = call(id) !== undefined;
  } catch (err: any) {
    if (err.code !== "ERR_TSN_UNSUPPORTED" || !err.message.includes(id)) throw err;
    known = true;
  }
  console.log("known", id, known);
}
