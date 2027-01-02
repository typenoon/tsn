# Porting Node APIs

Use the [inventory](../tools/node-compat/gaps.tsv) to find candidates and a differential test to establish behavior. The reference for the inventory is **Node v24.22.2 on Linux x86-64**. Node and TypeScript are development tools here. Programs compiled by tsn do not need them installed.

## Migrating a Bun project

Run any bundler plugins or custom source transforms in your build step. tsn accepts
JavaScript entry points (`.js`, `.mjs`, `.cjs`) and has no Bun plugin hook. For
example, after your transform emits an ES module, compare the same input on Node
and in the native build.

```sh
node dist/main.mjs
tsn build dist/main.mjs -o app
./app
```

Keep TypeScript as the entry point when you need its signatures for
[`--staticlib`](embedding.md). For an executable, ordinary TypeScript projects
using standard decorators can also go straight to tsn. A custom transform such
as one injecting dependency metadata still runs before tsn.

Move any remaining Bun globals behind an adapter. Test that adapter with the
same requests and data as the original program.

| Bun API | Starting point |
| --- | --- |
| `Bun.file` | Read files with `node:fs/promises` or stream them with `node:fs`. |
| `Bun.serve` | Use `node:http` and adapt the request and response objects. |
| `Bun.sleep` | Use `setTimeout` from `node:timers/promises`. |
| `Bun.CryptoHasher` | Check the required algorithm with `node:crypto` and use `createHash`. |
| `Bun.randomUUIDv5`, `Bun.escapeHTML`, `Bun.XML` | Choose compatible libraries. Check namespace and name handling, escaping rules and parser options respectively. |

## Check behavior by module

The compiler recognizes all 58 public builtins in the reference release. Some have only a few working operations. For example, `node:cluster` can configure the primary process, but cannot start workers. Use the [operation probes](../tools/node-compat/probe.mjs) to check one call per module in isolation. Each probe runs a separate TypeScript program on Node, builds an executable with tsn, then compares its exit status and standard output.

```sh
export TSN="$PWD/target/release/tsn"
node tools/node-compat/probe.mjs node:cluster node:wasi node:http2
node tools/node-compat/probe.mjs --check
```

The report distinguishes a build failure, a runtime error, a different result and a match. The check expects three explicit refusals for `dgram.createSocket`, `domain.create` and `vm.createContext`. It also checks that `sea.isSea()` returns true for the executable and false for the ordinary Node process. These are individual examples. Use the broader differential suite below for edge cases.

## Find a gap

```sh
npm ci --prefix tools/node-compat --ignore-scripts
node tools/node-compat/audit.mjs --list | grep -E 'fs/|fs\.ts|worker_threads'
node tools/node-compat/audit.mjs --check
```

The scanner parses TypeScript source without executing it. Each row represents one of three different observations.

| Row | What it means | What to check next |
| --- | --- | --- |
| module | A Node builtin outside the compiler registry or without an implementation file | Check aliases and platform constraints, then add a module and register it if needed. |
| export | A Node ESM name absent from the source module's value exports | Check re-exports, the default object and the bundled type declarations. |
| guard | A call to an unsupported helper or a direct unsupported throw | Inspect the branch. It may affect one option, a lazy module, or the whole API. |

The scanner excludes underscore-prefixed names and default exports. It counts aliases syntactically and recognizes forwarding helpers by name. It cannot infer runtime reachability, find every missing method or inspect native behavior. A guard may be shared or conditional. These counts cannot be combined into a coverage percentage. The checked-in snapshot omits line numbers so moving code has no effect. `--list` reports current lines and works on other hosts.

The [registry generator](../tools/node-compat/registry.mjs) reads `builtinModules` and `isBuiltin` from the pinned Node executable. Running the audit with `--write` updates the compiler's public names, the runtime's ordered list and the inventory together. The [registry test](../tests/v2/v2_node_builtin_registry.ts) compares both spellings and checks the frozen array. The runtime list also includes Node's private underscore aliases. Four public modules require the `node:` prefix, so a bare package called `test` still resolves through the package loader.

For each builtin, the audit also compares the implementation's exported values and aliases with the pinned Node ESM namespace. It records the extra names in `PRIVATE_EXPORTS` in [nodelib.rs](../src/nodelib.rs). This keeps helpers such as `buffer.bytesPerElement` available inside the library without forwarding them through a public `export *`. The comparison includes underscore names. Run `--write` after reviewing any change to this table.

A runtime star can expose implemented names missing from the type declarations, such as `node:querystring`'s `unescapeBuffer`. When several stars meet, [ResolveExport](https://tc39.es/ecma262/multipage/ecmascript-language-scripts-and-modules.html#sec-resolveexport) compares the defining module and binding name. A conflict excludes the key from the namespace and propagates through further stars. Node 24.22.2 can show a key again through another path in a nested conflict, and in a cycle its result can depend on import order. tsn follows the binding rule in those cases.

## Port and verify

1. Reproduce the user-visible operation on Node and tsn. Start with gaps that block a real program. Check Node's [library](https://github.com/nodejs/node/tree/v24.22.2/lib) and [tests](https://github.com/nodejs/node/tree/v24.22.2/test/parallel) at the same tag.
2. Port JavaScript behavior to TypeScript in `lib/node`. Reuse validators, existing stream implementations, and native operations. Preserve callbacks, result identity, error codes, cancellation and ownership. Record the upstream path, version and applicable [notices](../THIRD_PARTY_NOTICES.md). Check separately licensed dependencies individually.
3. If an API requires missing OS or VM facilities, isolate the smallest native operation. Keep unsupported branches visible until their semantics are implemented. For example, Worker needs isolated execution and message transfer. A successful import alone does not establish support.
4. Adapt upstream cases in `tests/v2`. Replace Node's private harness with public calls. Include failures, cleanup and edge cases. Add the test name to [test.sh](../tools/node-compat/test.sh). For a real application, also record the exact package version and command tested.
5. Compare stdout and require successful exits with timeouts. Review the inventory diff alongside the tests. The Linux x86-64 job of the manually dispatched CI workflow checks the snapshot and runs both backends.

```sh
# From the repository root with tsn built with Forge and its runtime libraries
bash tools/node-compat/test.sh
# Or run just one case with an installed compiler
TSN="$(command -v tsn)" bash tools/node-compat/test.sh v2_node_fs_vectors
node tools/node-compat/audit.mjs --write
git diff -- src/nodelib.rs lib/node/module.ts tools/node-compat/gaps.tsv
node tools/node-compat/audit.mjs --check
```

## Selected ports

The following TypeScript implementations adapt Node's JavaScript and use tsn's existing native operations. The linked tests show the supported calls.

| Module | Original implementation | Supported behavior and limits |
| --- | --- | --- |
| `events.listenerCount` | [Listener count dispatch](https://github.com/nodejs/node/blob/v24.22.2/lib/events.js) | [Static and named exports](../tests/v2/v2_node_events_listener_count.ts) share a function. It delegates to the emitter or counts listeners on a local `EventTarget`, including `AbortSignal`. Counting a target walks the listeners for that event. |
| `punycode` | [Punycode.js 2.1.0 in Node](https://github.com/nodejs/node/blob/v24.22.2/lib/punycode.js) | [Encoding and decoding](../tests/v2/v2_node_punycode.ts) include UCS-2 helpers, domain labels and email addresses. For URL hostnames use `url.domainToASCII`. |
| `sys` | [Legacy alias](https://github.com/nodejs/node/blob/v24.22.2/lib/sys.js) | [Shares the util object](../tests/v2/v2_node_sys.ts) and its available exports. tsn omits the deprecation warnings for sys and punycode. |
| `cluster` | [Primary process](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/cluster/primary.js) | [Setup, events and disconnect](../tests/v2/v2_node_cluster_primary.ts) work in a primary process with no workers. Forking, shared handles and worker bootstrap are unavailable. |
| `http2` settings | [Settings API](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/http2/core.js) and [validation](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/http2/util.js) | [Read defaults, pack and unpack settings](../tests/v2/v2_node_http2_settings.ts) using buffers and typed arrays. HTTP/2 sessions, streams and servers remain unavailable. |
| `inspector/promises` | [Session wrapper](https://github.com/nodejs/node/blob/v24.22.2/lib/inspector/promises.js) | [Disconnected sessions](../tests/v2/v2_node_inspector_promises.ts) reject invalid commands through a Promise. The native debugger is unavailable. |
| `trace_events` | [Tracing controller](https://github.com/nodejs/node/blob/v24.22.2/lib/trace_events.js) | [Category validation and disabled state](../tests/v2/v2_node_trace_events.ts) work. Enabling tracing throws `ERR_TSN_UNSUPPORTED`. |
| `test` | [Function mocks](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/test_runner/mock/mock.js) | [Standalone mock.fn](../tests/v2/v2_node_mock.ts) records calls, results and exceptions and supports temporary implementations. Test registration, mock timers and method replacement are unavailable. |
| `test/reporters` | [Dot and LCOV reporters](https://github.com/nodejs/node/tree/v24.22.2/lib/internal/test_runner/reporter) | [dot and lcov](../tests/v2/v2_node_reporters.ts) consume events supplied by the caller. Use an async function for `for await`. The built-in test runner and other reporters are unavailable. |
| `wasi` | [WASI host wrapper](https://github.com/nodejs/node/blob/v24.22.2/lib/wasi.js) | [A compiled WebAssembly guest](../tests/v2/v2_node_wasi.ts) reads arguments and environment and returns an exit code. The host provides only the two argument calls, the two environment calls and returning `proc_exit`. No directory preopens, custom descriptors or filesystem imports. |
| `util` | [debounce](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/util/debounce.js) and [throttle](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/util/throttle.js) | [Timing tests](../tests/v2/v2_node_util_timing.ts) cover cancellation, queuing and errors. The port uses tsn timers and a Promise rejection handler, which can add a microtask. |

### Other APIs

| Surface | Node v24.22.2 sources | Differential tests |
| --- | --- | --- |
| Disconnected inspector sessions | [lib/inspector.js](https://github.com/nodejs/node/blob/v24.22.2/lib/inspector.js) | [The idle session test](../tests/v2/v2_node_inspector_idle.ts) checks the inactive URL, closing, disconnected commands, validation and main-thread errors. Opening an inspector or connecting a session throws `ERR_TSN_UNSUPPORTED`. |
| `module.globalPaths` | [CommonJS loader](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/modules/cjs/loader.js) | [Startup paths](../tests/v2/v2_node_module_global_paths.ts) checks the POSIX search list derived from `NODE_PATH`, `HOME` and the executable prefix. The array is informational. Changing it cannot extend the compiled module graph. |
| CommonJS resolver functions | [lib/internal/modules/helpers.js](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/modules/helpers.js) | [The detached resolution test](../tests/v2/v2_compat_76_resolver_value/) checks the originating directory, function identity within a module, builtins, shadowed names and missing files. Runtime resolution requires the target files to remain available. |
| child_process.spawn with an IPC channel | [lib/internal/child_process.js](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/child_process.js), [serialization.js](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/child_process/serialization.js) | [JSON messages](../tests/v2/v2_node_child_ipc.ts), [channel lifecycle](../tests/v2/v2_node_child_ipc_lifecycle.ts), and [pending writes](../tests/v2/v2_node_child_ipc_pending.ts) cover large UTF-8 messages, backpressure, late listeners and disconnects. [Advanced IPC](../tests/v2/v2_node_child_ipc_advanced.ts) and [inherited channels](../tests/v2/v2_node_child_ipc_self.ts) cover Unix socket pairs in both directions. The advanced codec uses V8 wire version 15 on little-endian hosts and supports cyclic objects, arrays, maps, sets, dates, regular expressions, errors, BigInt, ArrayBuffer, Buffer and typed views. Limits include nesting to 256 levels and a total decoded array length of 1,048,576 plus the message size in bytes. Handle transfer, shared and resizable buffers, Float16Array and fork remain unsupported. |
| performance.eventLoopUtilization and perf_hooks.eventLoopUtilization | [lib/internal/perf/event_loop_utilization.js](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/perf/event_loop_utilization.js), [test/parallel/test-perf-hooks-eventlooputilization.js](https://github.com/nodejs/node/blob/v24.22.2/test/parallel/test-perf-hooks-eventlooputilization.js) | [snapshots](../tests/v2/v2_node_elu.ts) checks aliases, getters, deltas and elapsed time. [Global access](../tests/v2/v2_node_elu_global.ts) covers startup, blocking and beforeExit. [Runtime waits](../tests/v2/rt/loop_03_elu.c) covers timer sleep, fd polling and ready events. |
| fs.readv, fs.readvSync, FileHandle.readv and writev | lib/fs.js, lib/internal/fs/promises.js, test/parallel/test-fs-readv.js | [vectors](../tests/v2/v2_node_fs_vectors.ts) covers Unicode split across views, positional and sequential reads, short reads, EOF, invalid arguments and closed handles |
| fs.watch with AbortSignal | lib/fs.js, test/parallel/test-fs-watch-abort-signal.js | [watch](../tests/v2/v2_node_fs_watch_signal.ts) checks abort before and after registration and manual close |
| stream.isDestroyed and util.isArray | lib/internal/streams/utils.js, lib/util.js | [predicates](../tests/v2/v2_node_stream_util_predicates.ts) checks stream state, non-streams, arrays and typed arrays |
| util.parseEnv | [lib/util.js](https://github.com/nodejs/node/blob/v24.22.2/lib/util.js), [src/node_dotenv.cc](https://github.com/nodejs/node/blob/v24.22.2/src/node_dotenv.cc), [lib/internal/errors.js](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/errors.js), [test/parallel/test-util-parse-env.js](https://github.com/nodejs/node/blob/v24.22.2/test/parallel/test-util-parse-env.js), [test/fixtures/dotenv/valid.env](https://github.com/nodejs/node/blob/v24.22.2/test/fixtures/dotenv/valid.env) | [dotenv](../tests/v2/v2_node_util_parse_env/main.ts) checks exports, the upstream fixture, malformed lines, duplicate keys, property order, prototypes and argument errors |
| DNS error constants | [Shared values](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/dns/utils.js#L336-L361), [promise exports](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/dns/promises.js#L382-L416), [upstream assertions](https://github.com/nodejs/node/blob/v24.22.2/test/parallel/test-dns-promises-exists.js) | [DNS constants](../tests/v2/v2_node_dns_constants.ts) compares all 24 values across named imports, default exports and `dns.promises`, and checks object identity. |
| `process.ref` and `process.unref` | [Protocol dispatch](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/process/per_thread.js#L531-L543), [upstream tests](https://github.com/nodejs/node/blob/v24.22.2/test/parallel/test-process-ref-unref.js) | [Reference hooks](../tests/v2/v2_node_process_ref.ts) checks symbol precedence, fallback methods, receivers and thrown errors. |
| `bytes` from `node:stream/consumers` | [Implementation](https://github.com/nodejs/node/blob/v24.22.2/lib/stream/consumers.js#L58-L60), [upstream tests](https://github.com/nodejs/node/blob/v24.22.2/test/parallel/test-stream-consumers.js) | [Byte streams](../tests/v2/v2_node_stream_bytes.ts) checks a plain `Uint8Array` result, mixed byte and UTF-8 chunks, empty streams and rejection identity. |
| `fs.mkdtempDisposableSync` and `fs.promises.mkdtempDisposable` | [Sync implementation](https://github.com/nodejs/node/blob/v24.22.2/lib/fs.js#L3155-L3175), [Promise implementation](https://github.com/nodejs/node/blob/v24.22.2/lib/internal/fs/promises.js#L1916-L1947), [sync tests](https://github.com/nodejs/node/blob/v24.22.2/test/parallel/test-fs-mkdtempDisposableSync.js), [Promise tests](https://github.com/nodejs/node/blob/v24.22.2/test/parallel/test-fs-promises-mkdtempDisposable.js) | [Temporary directories](../tests/v2/v2_node_fs_disposable.ts) checks disposal symbols, repeated cleanup, directory changes, symlinks, invalid arguments and permission failures when running as a non-root user. |

Multiple read buffers use a temporary byte buffer and one native read, so peak temporary memory scales with their combined size. The vector I/O callback and Promise variants use synchronous file operations with deferred delivery. The watcher test targets Linux. The predicate test accesses isDestroyed through the default object because some bundled Node declarations omit it. The comparison checks stdout, including error codes printed by the fixtures. It does not check warning text on stderr or thread-pool scheduling.

### Whole-file I/O

In native executables the callback, Promise and FileHandle forms of `readFile`, `writeFile` and `appendFile` share a queue. Up to four workers per process open paths and transfer bytes. Only the event loop calls JavaScript and creates JS results. Each active request keeps its callback and async context alive until completion, including when a timer supplies the other end of a named pipe. Workers are started on demand and remain available until process exit. Idle workers do not hold the event loop open.

- Writes copy the input at submission. Reads buffer the result before delivery. Large copies, encoding and decoding can still cost time on the JS thread. Use streams for incremental consumption.
- A file descriptor supplied by the caller is duplicated and shares the file offset. The caller retains ownership. Serialize operations that depend on the offset. An in-flight FileHandle operation delays completion of `close()`.
- Cancellation is checked between chunks and while waiting on a FIFO opened by path. It cannot undo bytes already written or interrupt every OS call. A shared blocking descriptor can still block a worker, for example if another reader consumes the available bytes.
- Embedded hosts without descriptor polling retain synchronous I/O with deferred notification. Other file operations can still block. [The progress tests](../tools/fv/check_fs_progress.py) exercise native executables on Linux.

### Scope and type declarations

The DNS test compares exported constants without making network requests. It does not establish support for c-ares resolution. The process helpers delegate to the target object's hooks. Effects on event-loop liveness depend on the target's implementation.

For a directory returned by `mkdtempDisposableSync`, call `dir.remove()` or `dir[Symbol.dispose]()`. For the Promise API, use `await dir.remove()` or `await dir[Symbol.asyncDispose]()`. The fixture does not exercise automatic cleanup with `using` or `await using`. The Promise API wraps synchronous filesystem operations. Use UTF-8 paths, including file URLs or byte prefixes that round-trip through UTF-8. ASCII and Latin-1 output require an ASCII prefix. tsn rejects `encoding: "buffer"` before creating a directory, so the error can differ from Node's if creation would also fail.

For typed imports of `bytes`, the disposable directory APIs, the LCOV factory and `WASI.finalizeBindings`, use project-local Node 24 declarations such as `@types/node@24.19.4`. The bundled `@types/node@22.20.8` lacks these declarations or has different signatures. The tests use import-level suppressions and type assertions for those APIs while still calling the real exports.

## TypeScript CommonJS entry points

In a `.cts` file, literal `require` calls can load builtins and local paths ending in `.json`. For example, this program reads an embedded configuration and uses the Node path library.

```ts
const path: typeof import("node:path") = require("node:path")
const config: { root: string } = require("./config.json")
console.log(path.join(config.root, "index.html"))
```

The [catalog service](../tools/node-compat/cts-service/main.cts) loads `node:http`, `node:util` and a JSON product list. Its [test](../tools/node-compat/cts-service/test.mjs) copies the sources to a temporary directory, builds the executable, runs the Node reference and deletes that copy. The native server then runs in an empty directory. Both servers must return two 200 responses and one 404 with matching headers and UTF-8 bodies.

```sh
node tools/node-compat/cts-service/test.mjs
node tools/node-compat/cts-service/test.mjs --backend c
```

For an explicit `tsconfig.json` with `"types": ["node"]`, install the Node declarations in the project. Standalone source entries can use the bundled declarations.

The [loader tests](../tools/test-cts-json.sh) check local shadowing, missing files, fallback resolution and type-only imports. The [cache tests](../tools/test-cts-json-identity.sh) check that both drivers observe symlink changes, even when two JSON files have identical contents. Rebuild to ship changed JSON. This support does not extend to arbitrary computed paths or the full CommonJS wrapper in TypeScript. ES module imports of JSON still require `with { type: "json" }`.

## JavaScript entry points

`tsn check server.js` and `tsn build server.js -o server` select the specified JavaScript entry. The driver also accepts `.cjs` and `.mjs`. It enables `allowJs` for these entries and inherits the project's `checkJs` setting. [The driver regression](../tools/test-js-entry.sh) places a TypeScript file beside a JavaScript entry to verify which program actually runs.

In CommonJS, `const resolve = require.resolve` keeps the calling module's directory even after the function is passed to another file. Resolution returns a path or a builtin name. It does not execute JavaScript from disk. The [alias test](../tests/v2/v2_compat_77_resolver_binding/) covers reassignment through a second reference to the same loader. Modules that only call `require.resolve` directly with string literals keep compile-time resolution. Calls with options and `resolve.paths` remain outside this support.

When a known builtin's implementation file is missing, `tsn check` reports its direct literal require even inside an unused function. Native builds [throw an error](../tools/test-cjs-builtins.sh) with code `ERR_TSN_UNSUPPORTED` only when that call runs. This lets a package load without invoking an optional feature. Static ES module imports still require an implementation.

Both `repl` and `node:repl` now load through CommonJS and ES imports. For example, `tsn check --format json nest.ts` passes with `@nestjs/core@11.2.12` when the entry imports `NestFactory` and prints `typeof NestFactory.create`. This checks the package's lazy REPL import without opening a session.

The [Node 24.22.2 REPL module](https://github.com/nodejs/node/blob/v24.22.2/lib/repl.js) provides mode symbols, `Recoverable` and a `writer` that uses `util.inspect`. The [non-interactive test](../tests/v2/v2_node_repl_idle.ts) compares those features with Node. The writer has the same formatting limits as tsn's `util.inspect`.
Native programs [throw `ERR_TSN_UNSUPPORTED`](../tools/test-cjs-builtins.sh) when `start`, `REPLServer` or `isValidSyntax` runs because tsn lacks a runtime JavaScript parser and evaluator. A successful `tsn check` can still include these calls. The bundled Node types reject direct construction of `REPLServer` in TypeScript. To find references to unsupported functions such as `start`, use `TSN_V2_COLLECT=1 tsn check app.ts`. This report also counts property reads and does not determine whether the program executes the calls.

TypeScript static imports and re-exports from packages without an `exports` map can resolve a JavaScript file or a directory entry when using bundler resolution or compiling to CommonJS. For example, `@nestjs/core/nest-factory` loads a file and `@nestjs/common/decorators` loads an index. [Subpath tests](../tools/test-package-subpaths.sh) cover declaration files, nested packages and precedence. Native ESM and dynamic imports still require exact paths, and an `exports` map still controls which paths are public.

The [domain conversion tests](../tests/v2/v2_node_url_domain.ts) cover `url.domainToASCII` and `url.domainToUnicode`, including internationalized labels, invalid input and IP addresses. These functions use the IDNA tables in the network library. The separate `URL` constructor still has limits on non-ASCII hostnames.

Some CommonJS HTTP clients use an older constructor pattern. [Writable.call](../tests/v2/v2_node_writable_call.ts) now initializes an object that inherits from `Writable.prototype`. This lets axios 1.22.0 make a request through its default Node transport, which loads `follow-redirects`.

[Package export errors](../tests/v2/v2_npm_18_require_exports/) occur at the CommonJS call site. For example, a library can catch `ERR_PACKAGE_PATH_NOT_EXPORTED` when an optional entry is absent from the export map, then load another literal specifier. A null target blocks subsequent conditions. If a selected target names a missing file, the call throws `MODULE_NOT_FOUND`. [Feature probes](../tests/v2/v2_compat_78_loader_probe/) such as `typeof require.someExtension` inspect the wrapper function.

### Module cache

A dependency can inspect [`require.main`](../tools/test-cjs-main.sh). With a CommonJS entry it points to the original entry record, including during startup. With an ES module entry it is `undefined`. This lets Pino detect its startup context in a CommonJS service using decorators. A transport that launches a worker still requires worker support.

A direct `require.cache[key]` read can return the module record of a compiled CommonJS file, including its current exports during a circular load. An unloaded file has no entry. The [cache tests](../tools/test-cjs-cache.sh) exercise identity, keys with conversion side effects, replacement of exports, and failed initialization.

The compiler cannot expose an enumerable, mutable loader table. `tsn check` reports unsupported direct uses such as `Object.values(require.cache)` or deleting an entry. Native builds throw `ERR_TSN_UNSUPPORTED` if execution reaches those operations. Reads are also restricted when the wrapper passes `require` as a value, when using `createRequire`, and for JSON and ES module records. Do not rely on complete `module.parent` or `module.children` relationships.

### NestJS 11 workspaces

For a project that defines aliases only in its build configuration, select that configuration explicitly. Run these commands from the application directory, where the configuration selects the application entry.

```sh
tsn check tsconfig.build.json
tsn build tsconfig.build.json -o service
./service
```

- Use `experimentalDecorators` and `emitDecoratorMetadata` for constructor injection. A [linked workspace package](../tests/v2/v2_legacy_workspace/) can point its `main` and `types` at TypeScript sources outside `node_modules`. The compiler emits those sources in memory.
- [Path aliases](../tests/v2/v2_legacy_paths/) follow the project's `baseUrl`. Include mapped sources in the project's `rootDir`. The generated JavaScript uses the module format selected by TypeScript, even when a shared package has a different default format.
- Keep generated files under `outDir`. A regular sibling `.js` with exactly the emitted text can coexist with the source. Conflicting files still produce a diagnostic.

We compared small NestJS 11.2.12 applications with Node 24 on Linux x86-64. The Express example logged through Pino and returned an HTTP response to axios. The TypeORM examples injected a repository, saved a record, read it back and counted rows with `pg-mem` and `sql.js`. Both examples used in-memory databases.

**Moving the executable.** Copy assets that a library reads at runtime. For Swagger UI, point `customSwaggerUiPath` at a deployed copy of `swagger-ui-dist`. For JSON alone, pass `{ ui: false, raw: ["json"] }` to `SwaggerModule.setup`.

For `sql.js`, specify its module at build time and ship the same bytes. In your TypeORM configuration set `type: "sqljs"` and `sqlJsConfig: { locateFile: () => process.env.SQLJS_WASM_PATH! }`. The variable name is chosen by the application. This example assumes a workspace with dependencies at the root.

```sh
mkdir -p deploy
cp node_modules/sql.js/dist/sql-wasm.wasm deploy/
TSN_V2_WASM="$PWD/deploy/sql-wasm.wasm" tsn build apps/api/src/main.ts -o deploy/service
cd deploy
SQLJS_WASM_PATH="$PWD/sql-wasm.wasm" ./service
```

**Adapter and transport limits.** Fastify 5.12.8 inspects `require.cache` and its router generates functions from strings during registration. Use the Express adapter for this workload. Pino 10.4.0 can write to stdout or to `pino.destination({ dest: "service.log", sync: true })`. Synchronous file writes block the event loop. The `pino/file` worker transport requires `worker_threads.Worker`.

### Testing a Next.js entry

The [with-cookies-next example at v16.5.1](https://github.com/vercel/next.js/tree/v16.5.1/examples/with-cookies-next) exposed the entry selection and loader cases above, as well as [a derived constructor that calls super inside an arrow](../tests/v2/v2_syn_32_arrow_super/). We ran `NEXT_PRIVATE_STANDALONE=1 node node_modules/next/dist/bin/next build --webpack` on Node 24.22.2 and tested `tsn build server.js -o native` in the generated standalone directory with a separate tsconfig enabling `skipLibCheck`.

The generated server compiles with Forge. Startup stops when Next.js tries to intercept `Module.prototype.require`, before it can serve requests. Separately, `tsn check` reports that the development cache helper enumerates cached modules. A separate static HTTP entry can exercise individual handlers and rendered page content without testing framework routing, client hydration or the standalone loader.
