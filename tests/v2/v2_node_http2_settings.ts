// Ported behavior of the Node.js v24.22.2 data-only HTTP/2 settings helpers.
import h2, { getDefaultSettings, getPackedSettings, getUnpackedSettings } from "node:http2";
import { Buffer } from "node:buffer";

// The public declarations reflect only the documented signatures.
const pack: any = getPackedSettings;
const unpack: any = getUnpackedSettings;

function show(label: string, value: any) {
  console.log(label, JSON.stringify(value));
}
function failure(e: any) {
  return [e.name, e.code, e.message, Object.keys(e), e.actual, e.min, e.max];
}
function packed(label: string, value: any) {
  try {
    const b = pack(value);
    show(label, b === undefined ? "rejected" : [Buffer.isBuffer(b), b.toString("hex"), unpack(b)]);
  } catch (e) { show(label, failure(e)); }
}
function unpacked(label: string, value: any, options?: any) {
  try { show(label, unpack(value, options)); }
  catch (e) { show(label, failure(e)); }
}

const settings = getDefaultSettings();
show("functions", [getDefaultSettings.length, pack.length, unpack.length, h2.getPackedSettings === pack]);
show("defaults", [Object.getPrototypeOf(settings) === null, settings]);
packed("default bytes", settings);
settings.headerTableSize = 99;
show("fresh", getDefaultSettings().headerTableSize);
show("empty", [pack().length, Object.getPrototypeOf(unpack(Buffer.alloc(0))) === Object.prototype]);
packed("fields", { enableConnectProtocol: true, maxHeaderListSize: 1, headerTableSize: 32, enablePush: false });
packed("max", { maxFrameSize: 16777215, initialWindowSize: 2147483647, maxConcurrentStreams: 4294967295 });
packed("zero", { headerTableSize: 0, initialWindowSize: 0, maxConcurrentStreams: 0, maxHeaderListSize: 0 });
packed("fraction", { maxFrameSize: 16384.9, headerTableSize: NaN, unknown: 123 });
packed("alias", { maxHeaderSize: 42, maxHeaderListSize: 42 });
packed("custom", { customSettings: { 0x1234: 0xabcdef01, 42: 500, 7: 2 } });
packed("indices", { customSettings: { 1: 1, 2: 4, 3: 16666, 4: 7, 5: 4, 6: 1, 7: 4, 8: 1, 9: 1, 10: 22 } });
packed("duplicate", { customSettings: { 1: 5, 8: 1 }, enablePush: false, enableConnectProtocol: false });
packed("type", { customSettings: { 9: "ignore" } });
packed("limit", { customSettings: { 9: 2 } });
for (const value of [null, 1, "x", [], { enablePush: 0 }, { enableConnectProtocol: "x" },
  { headerTableSize: -1 }, { maxConcurrentStreams: 4294967296 }, { maxFrameSize: 16383 },
  { maxFrameSize: 16777216 }, { maxHeaderListSize: "16" }, { maxHeaderSize: -1 },
  { initialWindowSize: 2147483648 }, { initialWindowSize: null }, { customSettings: null },
  { customSettings: [] }, { customSettings: { 0: 1 } }, { customSettings: { 65536: 1 } },
  { customSettings: { foo: 2 } }, { customSettings: { 10: 0 } }, { customSettings: { 10: -1 } },
  { customSettings: { 10: 4294967296 } },
  { customSettings: { 10: 1, 11: 2, 12: 3, 13: 4, 14: 5, 15: 6, 16: 7, 17: 8, 18: 9, 19: 10, 20: 11 } }])
  packed("invalid", value);
for (const value of [null, {}, "data", [], new DataView(new ArrayBuffer(6)), Buffer.alloc(1), new Uint16Array(3)])
  unpacked("invalid bytes", value);
unpacked("subarray", Uint8Array.from([1, 0, 6, 1, 2, 3, 4, 2]).subarray(1, 7));
unpacked("wide", new Uint16Array([0, 5, 0, 65535, 0, 1]));
unpacked("signed", new Int8Array([0, 1, -1, -1, -1, -1]));
unpacked("duplicate wire", Buffer.from("000100000044000100000055000200000002000800000003", "hex"));
unpacked("unknown", Buffer.from("ffff00000022000000000001ffff00000003", "hex"));
const badFrame = Buffer.from("000500000011", "hex");
unpacked("unchecked", badFrame);
unpacked("unchecked null", badFrame, null);
unpacked("checked", badFrame, { validate: true });
unpacked("window", Buffer.from("0004ffffffff", "hex"), { validate: true });
