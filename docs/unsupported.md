# Deliberately unsupported

tsn targets ordinary TypeScript programs and common npm libraries, byte-identical to Node. It does not try to support every corner of JavaScript.
The constructs below are closed-world design decisions rather than a backlog: where tsn cannot reproduce Node's behavior statically, it either refuses at compile time with a stable `TSN1xxx` code or throws a deterministic runtime unsupported error (`code: "ERR_TSN_UNSUPPORTED"`, `rt/tsn2_exc.h`) so library feature probes can take their fallback paths.

| Construct | Policy |
|---|---|
| Modifying built-in prototypes or globals invisibly at runtime | Built-in prototypes, constructors and built-in globals (except `process` and `console`) are sealed at runtime (`rt/tsn2_closed.h`). Top-level visible patches (`Array.prototype.x = …`, `Object.defineProperty(X.prototype, …)`) and a small standard whitelist are allowed; `TSN_V2_OPT=-seal` disables runtime sealing. |
| Changing an object's prototype at runtime (`Object.setPrototypeOf`, `__proto__`) | Supported on tsn's slow path by transitioning to a hidden class with the new prototype ([design-v2-ir.md](design-v2-ir.md) §1.5). Kept as `TSN1002` in the diagnostic catalog for stability. |
| `eval`, `new Function`, `Function(...)` with a string not known at compile time | No JavaScript engine is embedded. `eval` is refused at compile time (`TSN1003`); `new Function` / `Function(...)` with runtime strings evaluates its arguments and throws an `Error` (`code: "ERR_TSN_UNSUPPORTED"`) so library feature probes (`try { new Function(...) } catch`) take their pure-JS fallback path ([known-differences.md](known-differences.md)). |
| `node:vm` code not known at compile time | Contexts work (`vm.createContext`, `vm.isContext`, `vm.constants.DONT_CONTEXTIFY`). Code runs when it is a string literal in a call that resolves, in its own file, to `runInContext`, `runInNewContext`, `runInThisContext`, `Script` or `createScript` of an imported or required `node:vm` (aliases included): the compiler compiles it with the program (`src/vmscripts.rs`). Code that is only `this` or one identifier runs whatever its text (`lib/node/internal/vm_scripts.ts`: jsdom reads each global of a new window with `vm.runInContext(globalName, window)`). Everything else throws `ERR_TSN_UNSUPPORTED` when its `Script` is made, never at build time: any other code; a literal Node would answer with a `SyntaxError`; and a literal tsn cannot run as Node does (`eval`, `with`, `import()`, sloppy-only syntax, a sloppy function declaration inside a block, `arguments` that alias parameters, a read of a `let` above its declaration). A global that Node has there and the program does not (`console`, `Float16Array`; in this context any the program does not name) is refused when the script reads it, not a `ReferenceError`. So are `microtaskMode: "afterEvaluate"` and `vm.compileFunction` ([known-differences.md](known-differences.md)). |
| `with` | Refused (`TSN1004`); not allowed in strict mode or ES modules. |
| Sloppy-mode mapped `arguments`, `arguments.callee` | Strict-mode `arguments` semantics only (`TSN1005`), except own `arguments`/`caller` descriptor reflection on sloppy CommonJS functions where required by packages. |
| `import()` / `require()` of a module path unknown at compile time | Closed-world compilation (`TSN1006`): every module in the program must be resolvable at build time. Constant and small finite-branch specifiers are resolved statically. |
| Replacing members of built-in modules (`fs.readFileSync = …`) | Built-in module exports are compiled statically (`TSN1007`). |
| Dynamic runtime WebAssembly | Bundled `.wasm` modules known at build time are compiled ahead of time to C (`src/wasm.rs`); arbitrary runtime `.wasm` bytes whose module is not known at build time remain unsupported (`TSN1008`) and throw at runtime so optional WASM packages fall back cleanly. |
| V8-specific internals (`%Debug` intrinsics, `v8` heap internals, exact V8 stack formatting strings) | V8 implementation details, not language semantics (`TSN1009`). Uncaught errors and `Error.prototype.stack` carry TypeScript source locations (`rt/tsn2_stack.h`). |

# Diagnostic codes

Every compile-time diagnostic carries a stable code. `TS<n>` codes are TypeScript's own type errors (tsn refuses to compile a program
that does not type-check unless `"noCheck": true` or `TSN_NO_TYPECHECK=1` is set). `TSN<n>` codes are tsn's: `TSN1xxx` are the deliberate design decisions of the table above, `TSN2xxx` are
constructs tsn does not support *yet* (backlog: the program is valid, tsn cannot compile it byte-identically to Node), `TSN3xxx` are
project/input errors, `TSN9xxx` are compiler bugs. `tsn explain <code>` prints one entry; `tsn check --format json` gives the same data
machine-readably ([docs/llms.txt](llms.txt)). Each entry below lists **What** is refused, **Why**, **Rewrite** (the general fix), and a minimal
before/after. Codes are never renumbered; new ones are appended.

## TSN1001 — modifying a built-in prototype
**What:** assigning to or replacing members of a built-in prototype (`Array.prototype.x = …`, `String.prototype.trim = …`).
**Why:** built-in methods are compiled statically; patching them would make every call site dynamic.
**Rewrite:** use a helper function, or a subclass / wrapper you own.
Before: `Array.prototype.last = function () { return this[this.length - 1]; };  xs.last();`
After:  `function last<T>(xs: T[]): T | undefined { return xs[xs.length - 1]; }  last(xs);`

## TSN1002 — changing an object's prototype at runtime
**What:** `Object.setPrototypeOf`, assigning `__proto__`, `Object.create(p)` with a prototype chosen at runtime.
**Why:** object layout and method dispatch are decided from types at compile time.
**Rewrite:** use a class hierarchy (`class B extends A`) or composition (keep the "parent" in a field).
Before: `const o = Object.create(base); o.x = 1;`
After:  `class O extends Base { x = 1; }  const o = new O();`

## TSN1003 — eval / new Function
**What:** `eval(s)`, `new Function(s)`, `Function(s)` where the code is not known at compile time.
**Why:** no JavaScript engine is embedded in the compiled program.
**Rewrite:** write the code as a normal function; for data, use `JSON.parse`; for small expression languages, a parser.
Before: `const f = new Function("a", "b", "return a + b");`
After:  `const f = (a: number, b: number) => a + b;`

## TSN1004 — `with` statement
**What:** the `with` statement.
**Why:** not allowed in strict mode / ES modules, which is all tsn compiles.
**Rewrite:** name the object explicitly.
Before: `with (Math) { y = sin(x); }`
After:  `y = Math.sin(x);`

## TSN1005 — sloppy-mode `arguments`
**What:** `arguments` aliasing parameters, `arguments.callee`.
**Why:** tsn implements strict-mode semantics only.
**Rewrite:** use rest parameters and named functions.
Before: `function f() { return arguments.length; }`
After:  `function f(...args: unknown[]) { return args.length; }`

## TSN1006 — import() / require() of an unknown module
**What:** a dynamic `import()` / `require()` whose path cannot be resolved at compile time.
**Why:** whole-program compilation: every module must be known when compiling.
**Rewrite:** import statically, or choose between a fixed set of static imports.
Before: `const m = await import(`./plugins/${name}.js`);`
After:  `import * as a from "./plugins/a.js"; import * as b from "./plugins/b.js"; const m = name === "a" ? a : b;`

## TSN1007 — replacing members of a built-in module
**What:** `fs.readFileSync = …`, or viewing a built-in module object as another object type (`fs as { readFileSync: … }`).
**Why:** built-in module functions are called statically. The `as` view compiles to throw `TsnUnsupportedError` where it runs.
**Rewrite:** inject the dependency: pass the function you want to replace as a parameter.
Before: `(fs as any).readFileSync = fake;`
After:  `function load(read: (p: string) => string = (p) => fs.readFileSync(p, "utf8")) { … }`

## TSN1008 — WebAssembly modules unknown at build time
**What:** the application loads WebAssembly bytes that were unavailable to the compiler.
**Why:** tsn compiles known modules ahead of time. A runtime request for unknown bytes throws a WebAssembly compile error.
**Rewrite:** for an external module, use `TSN_V2_WASM="$PWD/path/to/file.wasm" tsn build src/main.ts`. Separate multiple paths with `:`. If the library reads the file at runtime, ship the same bytes and configure its loader to find them. A library that generates fresh modules at runtime needs a fallback.

## TSN1009 — V8-specific details
**What:** reading `Error.prototype.stack` text, `%Debug` intrinsics, `v8` heap internals.
**Why:** V8 implementation details, not language semantics; the text cannot be reproduced byte for byte.
**Rewrite:** print `e.message` (and `e.name`); uncaught errors still print a TS-located stack.
Before: `console.log(e.stack);`
After:  `console.log(`${e.name}: ${e.message}`);`

## TSN1010 — Node's CommonJS wrapper names (`__dirname`, `__filename`)
**What:** a TypeScript file that reads `__dirname` or `__filename`.
**Why:** Node defines both in the CommonJS wrapper function it puts around a CommonJS file; tsn runs every file as an ES module (there is no wrapping function), so the name is undefined at run time. `@types/node` declares them globally, so the type checker alone accepts them.
**Rewrite:** derive the path from the module URL: `path.dirname(fileURLToPath(import.meta.url))`, or `import.meta.dirname` / `import.meta.filename`.
Before: `const here = __dirname;`
After:  `import path from "node:path"; import { fileURLToPath } from "node:url"; const here = path.dirname(fileURLToPath(import.meta.url));`

## TSN2001 — extending a built-in class
**What:** `class X extends Uint8Array / Promise / Array / Map …` in a form tsn does not support yet.
**Why:** built-in objects have fixed native layouts; a subclass would need the layout and every built-in method to be generic over it.
**Rewrite:** wrap the built-in in a field and forward the methods you need.
Before: `class Bytes extends Uint8Array { extra = 1; }`
After:  `class Bytes { data: Uint8Array; extra = 1; constructor(n: number) { this.data = new Uint8Array(n); } }`

## TSN2002 — class feature not supported yet
**What:** a class member or form (accessor, private member, static block, decorator, class expression, constructor form, …) tsn cannot compile yet.
Project TypeScript supports standard class and member decorators, including `context.addInitializer`, with the default settings or `target: "ESNext"`. The compiler checks the original TypeScript, then lowers decorators in memory with the embedded tsrs compiler. No separate `tsc` command is needed.
Set `experimentalDecorators: true` for the legacy TypeScript protocol, including parameter decorators. Set `emitDecoratorMetadata: true` for legacy runtime type information and load the metadata implementation before decorated classes.
Standard decorator metadata uses `Symbol.metadata`. Define it before the class if the application needs metadata and the runtime does not provide it.
**Why:** the native backend requires decorators to be lowered before it compiles class bodies. Decorator syntax left in JavaScript or in a runtime dependency under `node_modules` is rejected even with type checking disabled.
**Rewrite:** compile such dependencies to JavaScript with decorators lowered. Keep conflicting JavaScript output in a separate directory. A generated path must not shadow another file.
Before: `const C = class { static { init(); } };`
After:  `class C {}  init();`

## TSN2003 — a class used as a value
**What:** a constructor stored in a variable, passed as an argument, or `new` applied to a variable, in a form not supported yet.
**Why:** a class value needs a runtime representation of its constructor and static side.
**Rewrite:** pass a factory function instead of the class.
Before: `function make(C: new () => Base) { return new C(); }`
After:  `function make(create: () => Base) { return create(); }  make(() => new Impl());`

## TSN2010 — operation on a dynamic value
**What:** an operation on a value of type `any` / `unknown` (or a union tsn stores dynamically) that tsn does not support on dynamic values yet.
**Why:** dynamic values carry their type at runtime; only some operations are implemented on them.
**Rewrite:** narrow the value first (`typeof`, `instanceof`, a type guard) or give it a precise type.
Before: `function f(x: unknown) { return x.length; }`
After:  `function f(x: string | unknown[]) { return x.length; }`

## TSN2011 — conversion between two representations
**What:** a value has to change representation (e.g. a struct to a dictionary, an array of one element type to another) in a way tsn cannot do yet.
**Why:** tsn picks a native layout per type; converting between layouts must copy and must keep identity and order semantics exactly.
**Rewrite:** give both sides the same type, or build the target value explicitly (`{ ...src }`, `xs.map(…)`).
Before: `const d: Record<string, number> = point;`
After:  `const d: Record<string, number> = { x: point.x, y: point.y };`

## TSN2012 — object stored by value used by identity
**What:** a small object tsn stores by value is compared with `===`, used as a `Map` / `Set` key, or given to `unknown`, and could not be moved to by-pointer storage.
**Why:** by-value objects have no identity.
**Rewrite:** compare a field (an id) instead of the object, or key the map by that field.
Before: `seen.has(point)`
After:  `seen.has(`${point.x},${point.y}`)`

## TSN2013 — field order or enumeration that cannot match Node
**What:** an object's fields are enumerated (`Object.keys`, spread into a dictionary, `JSON.stringify`) but objects of that type are created with different field orders.
**Why:** Node enumerates in insertion order; a struct has one fixed order.
**Rewrite:** create objects of the type with the same field order everywhere (or use a `Map`).
Before: `const a = { x: 1, y: 2 }; const b: P = { y: 2, x: 1 }; JSON.stringify(b);`
After:  `const b: P = { x: 1, y: 2 };`

## TSN2014 — object or dictionary shape not supported
**What:** an object literal, discriminated union, open object, index signature or optional field in a form tsn cannot lay out yet.
**Why:** objects become structs or typed dictionaries chosen from their types; some shapes have no single layout.
**Rewrite:** add a discriminant field, give the literal an explicit type, or use `Map` for open-ended keys.
Before: `const o: { [k: string]: number } | { name: string } = …;`
After:  `const o: { kind: "dict"; m: Map<string, number> } | { kind: "named"; name: string } = …;`

## TSN2015 — union / intersection type not representable
**What:** a union, intersection or literal type tsn cannot give a representation yet.
**Why:** each value needs one native layout; some unions mix layouts tsn cannot tag yet.
**Rewrite:** use a discriminated union, or split the code per type.
Before: `let v: number | string[] | Map<string, number>;`
After:  `let v: { k: "n"; n: number } | { k: "a"; a: string[] } | { k: "m"; m: Map<string, number> };`

## TSN2016 — generic code not supported
**What:** a use of a type parameter or a generic instantiation tsn cannot specialize yet.
**Why:** generics are specialized per instantiation at compile time.
**Rewrite:** give the call explicit type arguments, or write the specific type.
Before: `wrap(x)  // T inferred from a value tsn cannot see statically`
After:  `wrap<number>(x)`

## TSN2017 — function value or callback form not supported
**What:** a closure, `this` binding, `call` / `apply` / `bind`, overload, arity mismatch or rest/default parameter form tsn cannot compile yet.
**Why:** function values have fixed C signatures; some forms need adapters tsn does not generate yet.
**Rewrite:** use an arrow function with the exact parameters the callee expects.
Before: `xs.forEach(obj.method.bind(obj));`
After:  `xs.forEach((x) => obj.method(x));`

## TSN2018 — type with no representation
**What:** a type (call/construct signature, recursive or mapped/conditional type, declared-only type) tsn cannot give a native representation.
**Why:** every value needs a layout decided at compile time.
**Rewrite:** spell out the resulting object type, or use a class.
Before: `type R = { [K in keyof T]: Box<T[K]> };  let r: R;`
After:  `interface R { a: Box<number>; b: Box<string>; }`

## TSN2020 — generators and iterators
**What:** a generator / `yield` form, iterator protocol use, or `for…of` over a custom iterable that tsn cannot compile yet.
**Why:** generators become state machines; some forms (yield inside complex expressions, delegation, return values) are not done yet.
**Rewrite:** collect into an array, or move the `yield` into its own statement.
Before: `const v = f(yield x);`
After:  `const y = yield x; const v = f(y);`

## TSN2021 — async / await / Promise form
**What:** an `await` position, Promise combinator or Promise use tsn cannot compile yet.
**Why:** async functions become state machines; `await` inside some expressions needs splitting tsn does not do yet.
**Rewrite:** move the `await` into its own statement.
Before: `a ||= await load();`
After:  `if (!a) a = await load();`

## TSN2022 — destructuring form
**What:** a destructuring pattern (nested, default values, rest, of dynamic values) tsn cannot compile yet.
**Rewrite:** destructure in steps, or read the fields explicitly.
**Why:** destructuring is lowered to field reads on the value's representation; some combinations are not done yet.
Before: `const { a: { b = 1 } = {} } = o;`
After:  `const a = o.a ?? {}; const b = a.b ?? 1;`

## TSN2023 — spread / rest form
**What:** `...x` in a call, array or object literal, or a rest element, in a form tsn cannot compile yet.
**Why:** spreads are lowered per representation (arrays, iterables, structs); some combinations are not done yet.
**Rewrite:** build the array/object explicitly (`concat`, `Object.assign`, a loop), or pass the arguments by name.
Before: `f(...args)`
After:  `f(args[0], args[1])`

## TSN2024 — operator or expression form
**What:** an operator (`??=`, `||=`, `delete`, `in`, `typeof`, `instanceof`, comma, assignment used as a value, `++` on unusual targets, …) in a form tsn cannot compile yet.
**Why:** operators are lowered per operand representation; some combinations are not done yet.
**Rewrite:** split the expression into simple statements.
Before: `while ((m = re.exec(s)) !== null) …`
After:  `for (;;) { m = re.exec(s); if (m === null) break; … }`

## TSN2025 — statement form
**What:** a statement form (labels, `for…in`, `switch` form, `try`/`finally` form, `var` hoisting across blocks, …) tsn cannot compile yet.
**Why:** statements are lowered to C control flow; some forms are not done yet.
**Rewrite:** use `for…of Object.keys(o)` instead of `for…in`, `let`/`const` instead of `var`, plain loops instead of labels.
Before: `for (const k in o) …`
After:  `for (const k of Object.keys(o)) …`

## TSN2026 — number / integer semantics
**What:** a numeric operation, conversion or formatting tsn cannot reproduce exactly yet.
**Why:** numbers are doubles (with integer fast paths); results must match Node bit for bit.
**Rewrite:** use plain `number` arithmetic, `Math.trunc` / `| 0` explicitly, or `toFixed` with a constant argument.
Before: `n.toString(radix)  // radix not constant`
After:  `n.toString(16)`

## TSN2030 — built-in API form not supported
**What:** an `Array` / `String` / `Object` / `Map` / `Set` / `Math` / `Number` method, overload or argument form tsn does not implement yet.
**Why:** built-ins are implemented natively one method (and form) at a time.
**Rewrite:** use another overload or a simple loop.
Before: `xs.flat(depth)`
After:  `xs.flat()`

## TSN2031 — binary data
**What:** a `Buffer`, typed array, `ArrayBuffer`, `DataView`, `TextEncoder` / `TextDecoder` form tsn does not implement yet.
**Why:** binary data is implemented natively per method and argument form.
**Rewrite:** use `Uint8Array` with the supported methods, or convert with `Buffer.from(…)` first.
Before: `buf.write(str, offset, length, "latin1")`
After:  `Buffer.from(str, "latin1").copy(buf, offset)`

## TSN2032 — BigInt
**What:** a `BigInt` operation or conversion tsn does not implement yet.
**Rewrite:** convert at the boundary with `BigInt(…)` / `Number(…)` and keep arithmetic in one type.
**Why:** bigints are implemented natively per operation.
Before: `BigInt.asUintN(bits, x)  // bits not constant`
After:  `BigInt.asUintN(64, x)`

## TSN2033 — JSON
**What:** a `JSON.parse` / `JSON.stringify` form (reviver, replacer, value type) tsn cannot compile yet.
**Why:** JSON is decoded/encoded straight from/to the value's native representation chosen from its type.
**Rewrite:** give the parsed value an explicit type; replace a replacer function by building the object first.
Before: `JSON.stringify(v, (k, x) => typeof x === "bigint" ? x.toString() : x)`
After:  `JSON.stringify({ ...v, n: v.n.toString() })`

## TSN2034 — RegExp
**What:** a regular expression feature or method form tsn does not implement yet.
**Why:** regexes are compiled by tsn's own engine, matching V8's semantics feature by feature.
**Rewrite:** simplify the pattern (avoid the unsupported feature), or use string methods.
Before: `/(?<=\$)\d+/`
After:  `/\$(\d+)/  // and use match[1]`

## TSN2035 — Date / Intl / locale
**What:** a `Date`, `Intl` or locale-dependent form tsn does not implement yet.
**Why:** date and locale behavior must match Node's ICU data byte for byte.
**Rewrite:** use ISO strings / timestamps, or the supported `Intl` constructors and options.
Before: `d.toLocaleString("de-DE", { era: "long" })`
After:  `d.toISOString()`

## TSN2036 — reflection and property descriptors
**What:** `Reflect`, `Object.defineProperty`, getters/setters on plain objects, `Proxy`, `Object.getOwnPropertyNames` in a form tsn cannot compile.
**Why:** objects are fixed structs; descriptors and interception need dynamic objects.
**Rewrite:** use a class with methods or accessors, or a `Map`.
Before: `Object.defineProperty(o, "x", { get() { return 1; } });`
After:  `class O { get x() { return 1; } }`

## TSN2037 — Symbol and well-known symbols
**What:** a `Symbol` use (well-known symbols, symbol-keyed members, `Symbol.for`) tsn cannot compile yet.
**Why:** symbol-keyed members need dynamic property tables.
**Rewrite:** use string keys, or implement the iterator protocol on a class.
Before: `o[Symbol.toStringTag]`
After:  `o.constructor.name`

## TSN2038 — errors and exceptions
**What:** an `Error` subclass form, `throw` of an unusual value, or an error property tsn cannot compile yet.
**Why:** errors are native objects with a fixed set of fields.
**Rewrite:** subclass `Error` plainly (`class E extends Error { constructor(m: string) { super(m); this.name = "E"; } }`) and throw `Error` instances.
Before: `throw { code: 1 };`
After:  `throw Object.assign(new Error("failed"), { code: 1 });`

## TSN2040 — Node built-in module API
**What:** a function, overload or option of a Node built-in module (`fs`, `path`, `process`, `child_process`, `net`, `http`, `events`, streams, …) tsn does not implement yet.
**Why:** Node's built-in modules are reimplemented natively (lib/node), one API at a time.
**Rewrite:** use a supported overload (often the synchronous or promise form), or check lib/node for what exists.
Before: `fs.watch(dir, { recursive: true }, cb)`
After:  `// poll: setInterval(() => fs.statSync(file), 500)`

## TSN2041 — Web / global API
**What:** `fetch`, `URL`, `AbortController`, timers, `structuredClone`, `console` or another global in a form tsn does not implement yet.
**Why:** globals are reimplemented natively, one API and option at a time.
**Rewrite:** use the basic form of the API.
Before: `console.table(rows)`
After:  `for (const r of rows) console.log(r)`

## TSN2042 — workers and concurrency
**What:** a `worker_threads`, `Atomics`, `SharedArrayBuffer` or `MessageChannel` form tsn does not implement yet.
On project TypeScript sources, `tsn check` reports direct `new` expressions using the `Worker` export from `node:worker_threads` or `worker_threads`. This covers named imports (including aliases), namespace and default imports, and literal `["Worker"]` access on those imports. Constructor references, type-only uses, and calls through reassigned or forwarded values are outside this check's scope. Native compilation still uses the runtime implementation and its `ERR_TSN_UNSUPPORTED` guard.
**Why:** tsn's runtime is a single heap, so `worker_threads.Worker` is not supported yet; shared-memory forms are limited.
**Rewrite:** do the work in-process with async I/O, or run a separate program with `child_process.spawn` / `spawnSync`.
Before: `import { Worker } from "node:worker_threads"; new Worker("./worker.js")`
After:  `spawn(process.execPath, ["helper.ts"])  // in-process: for await (const x of fs.promises.glob(...)) { ... }`

## TSN2060 — third-party package not compiled
**What:** an npm package tsn has neither compiled from source nor stubbed (lib/npm), or a member of it tsn cannot use.
**Why:** whole-program compilation needs the package's TypeScript (or typed) source.
**Rewrite:** use a package tsn supports (see tests/libs.txt), or vendor the needed code as TypeScript.
Before: `import pkg from "some-js-only-package";`
After:  `import { helper } from "./vendor/helper.ts";`

## TSN2061 — module form
**What:** an import/export form, an import cycle with initialization order, a type-only name imported as a value, or a namespace form tsn cannot compile yet.
**Why:** modules are linked statically into one program with a fixed initialization order.
**Rewrite:** use `import type` for types, plain named imports/exports, and avoid cycles that run code at import time.
Before: `import { T } from "./types.js";  // T is only a type`
After:  `import type { T } from "./types.js";`

## TSN2099 — other construct not supported yet
**What:** a construct tsn cannot compile yet that has no more specific code.
**Why:** see the message; tsn refuses explicitly rather than compile something that would behave differently from Node.
**Rewrite:** simplify the expression or statement named in the message; `tsn check --format json` gives the exact range.
Before: `(the construct named in the message)`
After:  `(the same logic written with plain statements and precisely typed values)`

## TSN3001 — project or input error
**What:** the project cannot be read (missing tsconfig or entry file, invalid options), or the program is invalid in a way tsn detects.
**Why:** tsn needs a readable project with an entry file.
**Rewrite:** fix the path or option named in the message.
Before: `tsn run mian.ts`
After:  `tsn run main.ts`

## TSN9001 — internal compiler error
**What:** the compiler reached a state that should not happen.
**Why:** a bug in tsn.
**Rewrite:** please report it with the program; meanwhile, rewriting the construct at the reported location usually avoids it.
Before: `(the reported construct)`
After:  `(an equivalent simpler form)`

## TSN9002 — debug self-check failed
**What:** an internal consistency check enabled by a `TSN_*_CHECK` variable failed.
**Why:** a bug in tsn found by its own checking mode.
**Rewrite:** report it; run without the check variable to compile normally.
Before: `TSN_REP_CHECK=1 tsn build …`
After:  `tsn build …`

# Performance diagnostics

`tsn check --perf` adds notes (severity `note`, codes `TSNPxxx`) where the compiler has taken a slow path it already knows about.
They never fail the check (exit 0 if there are no errors) and `tsn build` never prints them. Each names the cost class from
docs/perf-model.md and the change that avoids it. Only decisions visible in the generated program are reported.

Codes TSNP101–TSNP106 are the measured hints of `tsn perf`: `tsn perf <entry>` builds the program with the profiling runtime (rt/tsn_prof.h), runs it, and reports the TypeScript lines that
cost the most *measured* time (time samples, with the collector's time spread over the allocation sites by bytes allocated), each
with the counted events behind it (heap allocations and bytes, dynamic-value operations, boxing, string concatenation / slicing).
Severity `note`; the JSON adds a `cost` object (`category`, `share` of the run, `counts`, `called_from`). Cost the compiler could
remove by itself is listed under `compiler_todo`, not as a hint. Interface: README "tsn perf".

## TSNP001 — heap allocation in a loop
**What:** an object, array, closure or call result made inside a loop goes to the garbage-collected heap, because it outlives the iteration (stored in an outer variable, a field, a closure, or returned).
**Why:** cost class "garbage collector" (docs/perf-model.md): a heap allocation per iteration plus collection work, where a value local to the iteration would use the function's region (bump allocation, freed at once).
**Rewrite:** keep the value local to the iteration, or allocate once before the loop and reuse it.
Before: `for (const x of xs) out.push({ x, y: f(x) });`
After:  `const ys = new Float64Array(xs.length); for (let i = 0; i < xs.length; i++) ys[i] = f(xs[i]);  // when only numbers are needed`

## TSNP002 — operation on a dynamic value
**What:** a member read, method call, call or arithmetic on a value the compiler represents as a tagged dynamic value: its type is `any`, `unknown` or `object`, a union whose members have no common static representation, an erased type parameter, or a record read by computed key / with an index signature.
**Why:** cost class "dynamic value" (docs/perf-model.md): every operation is a runtime type test plus a by-name property lookup (a hash probe instead of a fixed field offset), and numbers are boxed and unboxed on the way; nothing about the value can be inlined.
**Rewrite:** give the value a concrete type where it is declared (an interface or class with fixed fields), or narrow it once (`typeof`, a discriminant, `instanceof`) before the operations.
Before: `function total(rows: any[]) { let s = 0; for (const r of rows) s += r.price * r.qty; return s; }`
After:  `interface Row { price: number; qty: number }  function total(rows: Row[]) { let s = 0; for (const r of rows) s += r.price * r.qty; return s; }`

## TSNP003 — interface call through the method table
**What:** a call through an interface implemented by more classes than the guarded direct-call chain covers (4): an indirect call behind a per-site inline cache.
**Why:** cost class "e calling convention" (docs/perf-model.md): an indirect call that cannot be inlined.
**Rewrite:** if one class reaches this call, type the receiver as that class (or a narrower interface implemented by few classes).
Before: `function area(s: Shape) { return s.area(); }  // 7 classes implement Shape`
After:  `function area(s: Circle) { return s.area(); }`



## TSNP004 — typed view of a dynamic value
**What:** a variable, loop variable or parameter of a typed container type (`T[]`, `Record<string, T>`, an object type) receives a dynamic value (`any`, a property of one, `x as T[]`) and is written afterwards (push, index or field store, `++`, a callee that writes it). Decoding it would make a copy and the writes would be lost (docs/bugs.md 252 / 427), so it is a *view*: it keeps the dynamic value itself and every access goes through it (reads decode per element, writes store into the original). A parameter becomes a view only in a second instance of the function used by the callers that pass a dynamic value (`fdv<mask>_<name>`); typed callers keep the typed function.
**Why:** cost class "dynamic value" for every access through the view.
**Rewrite:** decode a fresh value instead (`const xs = JSON.parse(text) as T[]`, or a local only used once, `Object.create(null)`, a literal: the copy is then indistinguishable and the typed fast path is used), or copy explicitly (`[...xs]`, `{ ...o }`) when the original does not need to see the writes, or give the source its real type so no decode happens.
## TSNP005 — temporary storage decision
`tsn audit --temps --all` reports how the compiler handled a small temporary after inlining. This includes guarded optional records and, on the C backend, arrays consumed by a local iterator. A `temp-elided` finding means that the checker accounted for every use and the compiler replaced the heap allocation with private frame storage.
For `temp-retained`, inspect the indicated use and the allocation named in the message. An alias, a view, an unknown call or a variable index can prevent replacement. Keep the allocation when another operation needs the original object. Use a runtime measurement to see how often the code executes.
## TSNP101 — allocation-heavy line
**What:** many heap allocations at this line (objects, arrays, closures, captured variables, strings, copies made by a library call), measured with their share of the run's time including collector time.
**Why:** cost class "allocation / garbage collector" (docs/perf-model.md): each heap object is an allocation now and tracing / sweeping work later; values that escape their function or loop iteration cannot use the function's region.
**Rewrite:** the hint names what allocates (an object / array literal, `new`, a closure, `slice` / `split` / `match` / `Object.keys`, a callback adapter) and the matching change: keep the value local, reuse one object or array (reset it), return parts through a reused object instead of a tuple, iterate by index instead of copying, replace `forEach` callbacks that assign outer variables by a `for` loop.
Before: `function find(xs: Item[]) { for (const x of xs) { const r = check(x); if (r) return [r, x.kind]; } return [null, ""]; }`
After:  `function find(xs: Item[]): Rgba | null { for (const x of xs) { const r = check(x); if (r) return r; } return null; }  // the caller only used [0]`

## TSNP102 — dynamic-value operations on a hot line
**What:** many member reads / writes / calls / tests on values represented as tagged dynamic values, measured at this line.
**Why:** cost class "dynamic value": a tag test plus a by-name lookup per operation, and boxing of the values stored. The hint names the declaration the dynamic type comes from (the static TSNP002 note of the line, or a declaration of a name used there: `any` / `unknown`, an index signature / `Record`, a union, a type parameter).
**Rewrite:** give that declaration a concrete type, split a union into one typed path per member (narrow once at the entry), make a generic hot function non-generic, iterate a fixed key list instead of `for…in` over a dictionary.
Before: `for (const key in this.entries) { const s = this.entries[key]; … }`
After:  `const keys = Object.keys(entries), schemas = keys.map(k => entries[k]);  for (let i = 0; i < keys.length; i++) { const s = schemas[i]; … }`

## TSNP103 — values boxed into dynamic values
**What:** numbers / strings / objects converted to dynamic values (or back) many times at this line, with no dynamic operation on them there.
**Why:** a value of a static type is stored into a dynamic slot (an `any` / `unknown` variable, a union-typed field or parameter, an object literal typed as a dictionary); strings are boxed in a heap cell.
**Rewrite:** declare the slot with the value's type (`number`, `string`, an interface).
Before: `const d: any = { a: i, b: 2 };`
After:  `const d: { a: number; b: number } = { a: i, b: 2 };`

## TSNP104 — string concatenation on a hot line
**What:** many `+` concatenations at this line, each copying both strings into a new one.
**Why:** cost class "strings". A local `let s` grown with `s += …` is compiled to an in-place append buffer; a field or outer variable is not.
**Rewrite:** build the string in a local with `+=` and assign it once, or collect the parts and `join("")` once.
Before: `for (const p of parts) this.out = this.out + p;`
After:  `let s = this.out; for (const p of parts) s += p; this.out = s;`

## TSNP105 — substrings on a hot line
**What:** many `slice` / `substring` / `charAt` / `s[i]` results at this line.
**Why:** each makes a new string (one-character strings included).
**Rewrite:** compare character codes (`s.charCodeAt(i) === 47`), keep indexes and compare in place (`startsWith(x, i)`, `indexOf(x, i)`).
Before: `if (s[i] === "/") …`
After:  `if (s.charCodeAt(i) === 47) …`

## TSNP106 — library call dominating a line
**What:** a library operation (regular expression, `split`, `replace`, `toLowerCase`, `trim`, number-to-string, `join`) dominates this line's measured time.
**Why:** cost class "library call": the regular-expression engine backtracks (V8 compiles regexes to machine code), the string operations allocate a new result per call.
**Rewrite:** `test` instead of `exec` / `match` when only a yes/no is needed; test before `replace`; fixed prefixes / substrings with `startsWith` / `indexOf`; normalize once when a value enters the program.
Before: `const t = input.replace(/\\/g, "/");`
After:  `const t = input.includes("\\") ? input.replace(/\\/g, "/") : input;`
