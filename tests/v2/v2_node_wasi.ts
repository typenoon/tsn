import api, { WASI } from "node:wasi";

function attempt(f: () => unknown) {
  try { console.log("ok", f()); }
  catch (e: any) { console.log("threw", e.name, e.code, e.message); }
}

for (const opts of [undefined, null, {}, {version:"latest"}, {args:"wrong",version:"unstable"},
  {version:"preview1", stdin:-1}, {version:"preview1", env:1}, {version:"preview1", returnOnExit:null}]) {
  attempt(() => new WASI(opts as any));
}
const w = new WASI({version:"preview1", args:["foo","ß","é"], env:{a:"ü", b:undefined}});
const imports = w.getImportObject();
console.log(api.WASI === WASI, Object.keys(imports).join(), imports !== w.getImportObject(),
  (imports as any).wasi_snapshot_preview1 === w.wasiImport);

// A one-page command exporting memory and _start. It calls args_sizes_get(0,4),
// args_get(8,20), environ_sizes_get(32,36), environ_get(40,48), proc_exit(7)
// and then unreachable. The offsets and UTF-8 bytes are checked below.
const guest = new WebAssembly.Module(Buffer.from("AGFzbQEAAAABDgNgAn9/AX9gAX8AYAAAAr4BBRZ3YXNpX3NuYXBzaG90X3ByZXZpZXcxDmFyZ3Nfc2l6ZXNfZ2V0AAAWd2FzaV9zbmFwc2hvdF9wcmV2aWV3MQhhcmdzX2dldAAAFndhc2lfc25hcHNob3RfcHJldmlldzERZW52aXJvbl9zaXplc19nZXQAABZ3YXNpX3NuYXBzaG90X3ByZXZpZXcxC2Vudmlyb25fZ2V0AAAWd2FzaV9zbmFwc2hvdF9wcmV2aWV3MQlwcm9jX2V4aXQAAQMCAQIFAwEAAQcTAgZtZW1vcnkCAAZfc3RhcnQABQolASMAQQBBBBAAGkEIQRQQARpBIEEkEAIaQShBMBADGkEHEAQACw==", "base64"));
const instance = new WebAssembly.Instance(guest, imports as any);
console.log("exit", w.start(instance));
const memory = instance.exports.memory as WebAssembly.Memory;
console.log(Buffer.from(memory.buffer, 0, 56).toString("hex"));
attempt(() => w.start(instance));
attempt(() => w.initialize(instance));
memory.grow(1);
console.log("growth", w.wasiImport.args_sizes_get(65536, 65540), Buffer.from(memory.buffer,65536,8).toString("hex"));
console.log("range", w.wasiImport.args_get(0,131071), w.wasiImport.environ_sizes_get(131071,4));

const reactor = new WASI({version:"unstable"});
console.log(Object.keys(reactor.getImportObject()).join());
attempt(() => reactor.initialize({exports:{}}));
let calls = 0;
reactor.initialize({exports: {memory, _initialize() { calls++; }}});
console.log("initialized", calls);
attempt(() => reactor.initialize({exports:{memory}}));
// finalizeBindings is absent from the bundled Node 22 declarations.
const linked = new WASI({version:"preview1"}) as WASI & {
  finalizeBindings(instance: { exports: {} }, options: { memory: WebAssembly.Memory }): void;
};
linked.finalizeBindings({exports:{}}, {memory});
attempt(() => linked.finalizeBindings({exports:{}}, {memory}));
attempt(() => new WASI({version:"preview1"}).start({exports:{memory}}));
attempt(() => new WASI({version:"preview1"}).start({exports:{memory, _start() { throw new Error("from guest"); }}}));
