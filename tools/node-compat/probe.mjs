// One observable operation per public Node builtin. Run each in a fresh program
// so a missing module or an unsupported operation cannot mask other results.
import { builtinModules } from 'node:module';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const probes = {
  assert: 'api.deepStrictEqual({ x: [1] }, { x: [1] }); out("equal")',
  'assert/strict': 'try { api.equal(1, "1") } catch (e: any) { out(e.code) }',
  async_hooks: 'const s = new api.AsyncLocalStorage(); out(s.run(42, () => s.getStore()))',
  buffer: 'out(api.Buffer.from("世界").toString("hex"))',
  child_process: 'out(api.execFileSync("printf", ["hello"], {encoding:"utf8"}))',
  cluster: 'api.default.setupPrimary({silent:true}); out([api.default.isPrimary, api.default.settings.silent])',
  console: 'api.log("hello %d", 42)',
  constants: 'out([api.O_RDONLY, api.O_RDWR])',
  crypto: 'out(api.createHash("sha256").update("abc").digest("hex"))',
  dgram: 'const s = api.createSocket("udp4"); s.close(); out("closed")',
  diagnostics_channel: 'const c = api.channel("probe"); c.subscribe(value => out(value)); c.publish(42)',
  dns: 'api.lookup("127.0.0.1", (err, ip, family) => out([err, ip, family]))',
  'dns/promises': 'out(await api.lookup("::1"))',
  domain: 'const d = api.create(); d.run(() => out("ran"))',
  events: 'const s = new api.EventEmitter(); s.once("tick", out); s.emit("tick", 42); s.emit("tick", 43)',
  fs: 'out(api.readFileSync("input.txt", "utf8"))',
  'fs/promises': 'out(await api.readFile("input.txt", "utf8"))',
  http: 'out([api.STATUS_CODES[404], api.METHODS.includes("GET")])',
  http2: 'out(api.getDefaultSettings().maxFrameSize)',
  https: 'out(new api.Agent({maxSockets: 3}).maxSockets)',
  inspector: 'out([api.url(), new api.Session().disconnect()])',
  'inspector/promises': 'try { await new api.Session().post("Runtime.enable") } catch (e: any) { out(e.code) }',
  module: 'out([api.isBuiltin("node:test"), api.isBuiltin("test"), api.isBuiltin("fs")])',
  net: 'out([api.isIP("::1"), api.isIP("192.0.2.1")])',
  os: 'out([api.arch(), api.platform(), api.endianness()])',
  path: 'out(api.extname("file.tar.gz"))',
  'path/posix': 'out(api.join("/a", "b", "../c"))',
  'path/win32': 'out(api.join("C:/a", "../c"))',
  perf_hooks: 'out(api.performance.now() >= 0)',
  process: 'out([api.platform, api.arch, api.cwd() === process.cwd()])',
  punycode: 'out(api.toASCII("mañana.example"))',
  querystring: 'out(api.parse("a=1&a=2&b=%20"))',
  readline: 'const r = api.createInterface({input:process.stdin, terminal:false}); r.close(); out("closed")',
  'readline/promises': 'const r = api.createInterface({input:process.stdin, terminal:false}); r.close(); out("closed")',
  repl: 'const write: (value: unknown) => string = api.writer; out(write(42))',
  stream: 'const s = new api.PassThrough(); s.end("data"); out(s.read().toString())',
  'stream/consumers': 'out(await api.text(Readable.from(["one", "two"])))',
  'stream/promises': 'const s = Readable.from(["a"]); s.resume(); await api.finished(s); out("end")',
  'stream/web': 'const s = new api.ReadableStream({ start(c) { c.enqueue(42); c.close() } }); out((await s.getReader().read()).value)',
  string_decoder: 'out(new api.StringDecoder("utf8").end(Buffer.from("中文")))',
  sys: 'out(api.format("%s=%d", "port", 24))',
  timers: 'api.setImmediate(() => out(42))',
  'timers/promises': 'out(await api.setTimeout(1, "done"))',
  tls: 'out(api.checkServerIdentity("example.org", {subjectaltname:"DNS:example.org"} as any) === undefined)',
  trace_events: 'const c = api.createTracing({categories:["node","v8"]}); out([c.enabled, c.categories])',
  tty: 'out(api.isatty(-1))',
  url: 'out(new api.URL("/path?x=1", "https://example.org").href)',
  util: 'out(api.parseArgs({args:["--n","7"],options:{n:{type:"string"}}}).values.n)',
  'util/types': 'out([api.isMap(new Map()), api.isSet(new Set())])',
  v8: 'out(api.getHeapStatistics().heap_size_limit > 0)',
  vm: 'out(api.isContext(api.createContext({})))',
  wasi: 'out(Object.keys(new api.WASI({version:"preview1"}).getImportObject()))',
  worker_threads: 'const c = new api.MessageChannel(); c.port1.close(); c.port2.close(); out("closed")',
  zlib: 'out(api.gunzipSync(api.gzipSync("abc")).toString())',
  sea: 'out(api.isSea())',
  sqlite: 'const db = new api.DatabaseSync(":memory:"); out(db.prepare("SELECT 42 AS n").get()); db.close()',
  test: 'const f = api.mock.fn(() => 42); out([f(), f.mock.callCount()])',
  'test/reporters': 'async function* events() { yield {type:"test:pass",data:{}} as any }\nasync function report() { for await (const chunk of api.dot(events())) out(chunk) } await report()',
};

const root = fileURLToPath(new URL('../../', import.meta.url));
const compiler = process.env.TSN ?
  (process.env.TSN.includes('/') ? resolve(process.env.TSN) : process.env.TSN) : join(root, 'target/release/tsn');
const env = { ...process.env, TSN_LIB: join(root, 'lib'), TSN_NO_TELEMETRY: '1', NODE_NO_WARNINGS: '1' };
const names = builtinModules.map(n => n.replace(/^node:/, '')).filter(n => !n.startsWith('_'));
const verify = process.argv[2] === '--check';
const requested = process.argv.slice(verify ? 3 : 2).map(n => n.replace(/^node:/, ''));
const unsupported = new Map([
  ['dgram', 'dgram.createSocket'], ['domain', 'domain.create'],
  ['vm', 'vm.createContext'],
]);
if (verify && (process.version !== 'v24.22.2' || process.platform !== 'linux' || process.arch !== 'x64'))
  throw Error('Run --check on Linux x64 Node v24.22.2');
for (const n of [...names, ...requested]) {
  if (!names.includes(n) || !Object.hasOwn(probes, n)) throw Error('Review probe for node:' + n);
}

function check(name) {
  const dir = mkdtempSync(join(root, '.node-probe-'));
  try {
    const source = 'import * as api from "node:' + name + '";\n' +
      (name.startsWith('stream/') && name !== 'stream/web' ? 'import { Readable } from "node:stream";\n' : '') +
      'function out(value: unknown) { console.log(JSON.stringify(value)); }\n' + probes[name] + '\n';
    writeFileSync(join(dir, 'probe.mts'), source);
    writeFileSync(join(dir, 'input.txt'), 'café 世界');
    const run = (bin, args) => spawnSync(bin, args, {cwd: dir, env, timeout: 90000, encoding: 'utf8'});
    const ref = run(process.execPath, ['probe.mts']);
    if (ref.status !== 0 || !ref.stdout.trim()) throw Error(name + ' Node reference failed: ' + (ref.error || ref.stderr));
    const build = run(compiler, ['build', 'probe.mts', '-o', 'probe']);
    if (build.error) throw build.error;
    const result = build.status === 0 ? run(join(dir, 'probe'), []) : build;
    const status = build.status !== 0 ? 'build' : result.status !== 0 ? 'runtime' :
      result.stdout !== ref.stdout ? 'different' : 'match';
    const detail = result.error?.message || result.signal || (result.status ? result.stderr : result.stdout);
    console.log([name, status, JSON.stringify(ref.stdout.trim()), JSON.stringify(detail.trim().slice(0, 300))].join('\t'));
    if (verify) {
      // Only accept the documented refusals. A crash or timeout is a regression.
      const expected = unsupported.has(name) ?
        status === 'runtime' && result.status === 1 && result.stderr.includes('ERR_TSN_UNSUPPORTED') &&
          result.stderr.includes(unsupported.get(name) + ' not supported yet') :
        name === 'sea' ? status === 'different' && ref.stdout === 'false\n' && result.stdout === 'true\n' :
        status === 'match';
      if (!expected) {
        console.error('Review changed behavior of node:' + name);
        process.exitCode = 1;
      }
    }
    return status;
  } finally {
    rmSync(dir, {recursive:true, force:true});
  }
}

const totals = {};
for (const n of requested.length ? requested : names) {
  const status = check(n);
  totals[status] = (totals[status] || 0) + 1;
}
console.error('Observed operations', totals);
