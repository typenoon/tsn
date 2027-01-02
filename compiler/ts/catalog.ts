// The catalog array is generated from docs/unsupported.md by tools/sync-diagnostics.py.
interface Entry {
  code: string;
  title: string;
  documentation: string;
}

const catalog: Entry[] = [
  {
    code: "TSN1001",
    title: "modifying a built-in prototype",
    documentation: "## TSN1001 — modifying a built-in prototype\n**What:** assigning to or replacing members of a built-in prototype (`Array.prototype.x = …`, `String.prototype.trim = …`).\n**Why:** built-in methods are compiled statically; patching them would make every call site dynamic.\n**Rewrite:** use a helper function, or a subclass / wrapper you own.\nBefore: `Array.prototype.last = function () { return this[this.length - 1]; };  xs.last();`\nAfter:  `function last<T>(xs: T[]): T | undefined { return xs[xs.length - 1]; }  last(xs);`\n",
  },
  {
    code: "TSN1002",
    title: "changing an object's prototype at runtime",
    documentation: "## TSN1002 — changing an object's prototype at runtime\n**What:** `Object.setPrototypeOf`, assigning `__proto__`, `Object.create(p)` with a prototype chosen at runtime.\n**Why:** object layout and method dispatch are decided from types at compile time.\n**Rewrite:** use a class hierarchy (`class B extends A`) or composition (keep the \"parent\" in a field).\nBefore: `const o = Object.create(base); o.x = 1;`\nAfter:  `class O extends Base { x = 1; }  const o = new O();`\n",
  },
  {
    code: "TSN1003",
    title: "eval / new Function",
    documentation: "## TSN1003 — eval / new Function\n**What:** `eval(s)`, `new Function(s)`, `Function(s)` where the code is not known at compile time.\n**Why:** no JavaScript engine is embedded in the compiled program.\n**Rewrite:** write the code as a normal function; for data, use `JSON.parse`; for small expression languages, a parser.\nBefore: `const f = new Function(\"a\", \"b\", \"return a + b\");`\nAfter:  `const f = (a: number, b: number) => a + b;`\n",
  },
  {
    code: "TSN1004",
    title: "`with` statement",
    documentation: "## TSN1004 — `with` statement\n**What:** the `with` statement.\n**Why:** not allowed in strict mode / ES modules, which is all tsn compiles.\n**Rewrite:** name the object explicitly.\nBefore: `with (Math) { y = sin(x); }`\nAfter:  `y = Math.sin(x);`\n",
  },
  {
    code: "TSN1005",
    title: "sloppy-mode `arguments`",
    documentation: "## TSN1005 — sloppy-mode `arguments`\n**What:** `arguments` aliasing parameters, `arguments.callee`.\n**Why:** tsn implements strict-mode semantics only.\n**Rewrite:** use rest parameters and named functions.\nBefore: `function f() { return arguments.length; }`\nAfter:  `function f(...args: unknown[]) { return args.length; }`\n",
  },
  {
    code: "TSN1006",
    title: "import() / require() of an unknown module",
    documentation: "## TSN1006 — import() / require() of an unknown module\n**What:** a dynamic `import()` / `require()` whose path cannot be resolved at compile time.\n**Why:** whole-program compilation: every module must be known when compiling.\n**Rewrite:** import statically, or choose between a fixed set of static imports.\nBefore: `const m = await import(`./plugins/${name}.js`);`\nAfter:  `import * as a from \"./plugins/a.js\"; import * as b from \"./plugins/b.js\"; const m = name === \"a\" ? a : b;`\n",
  },
  {
    code: "TSN1007",
    title: "replacing members of a built-in module",
    documentation: "## TSN1007 — replacing members of a built-in module\n**What:** `fs.readFileSync = …`, or viewing a built-in module object as another object type (`fs as { readFileSync: … }`).\n**Why:** built-in module functions are called statically. The `as` view compiles to throw `TsnUnsupportedError` where it runs.\n**Rewrite:** inject the dependency: pass the function you want to replace as a parameter.\nBefore: `(fs as any).readFileSync = fake;`\nAfter:  `function load(read: (p: string) => string = (p) => fs.readFileSync(p, \"utf8\")) { … }`\n",
  },
  {
    code: "TSN1008",
    title: "WebAssembly modules unknown at build time",
    documentation: "## TSN1008 — WebAssembly modules unknown at build time\n**What:** the application loads WebAssembly bytes that were unavailable to the compiler.\n**Why:** tsn compiles known modules ahead of time. A runtime request for unknown bytes throws a WebAssembly compile error.\n**Rewrite:** for an external module, use `TSN_V2_WASM=\"$PWD/path/to/file.wasm\" tsn build src/main.ts`. Separate multiple paths with `:`. If the library reads the file at runtime, ship the same bytes and configure its loader to find them. A library that generates fresh modules at runtime needs a fallback.\n",
  },
  {
    code: "TSN1009",
    title: "V8-specific details",
    documentation: "## TSN1009 — V8-specific details\n**What:** reading `Error.prototype.stack` text, `%Debug` intrinsics, `v8` heap internals.\n**Why:** V8 implementation details, not language semantics; the text cannot be reproduced byte for byte.\n**Rewrite:** print `e.message` (and `e.name`); uncaught errors still print a TS-located stack.\nBefore: `console.log(e.stack);`\nAfter:  `console.log(`${e.name}: ${e.message}`);`\n",
  },
  {
    code: "TSN1010",
    title: "Node's CommonJS wrapper names (`__dirname`, `__filename`)",
    documentation: "## TSN1010 — Node's CommonJS wrapper names (`__dirname`, `__filename`)\n**What:** a TypeScript file that reads `__dirname` or `__filename`.\n**Why:** Node defines both in the CommonJS wrapper function it puts around a CommonJS file; tsn runs every file as an ES module (there is no wrapping function), so the name is undefined at run time. `@types/node` declares them globally, so the type checker alone accepts them.\n**Rewrite:** derive the path from the module URL: `path.dirname(fileURLToPath(import.meta.url))`, or `import.meta.dirname` / `import.meta.filename`.\nBefore: `const here = __dirname;`\nAfter:  `import path from \"node:path\"; import { fileURLToPath } from \"node:url\"; const here = path.dirname(fileURLToPath(import.meta.url));`\n",
  },
  {
    code: "TSN2001",
    title: "extending a built-in class",
    documentation: "## TSN2001 — extending a built-in class\n**What:** `class X extends Uint8Array / Promise / Array / Map …` in a form tsn does not support yet.\n**Why:** built-in objects have fixed native layouts; a subclass would need the layout and every built-in method to be generic over it.\n**Rewrite:** wrap the built-in in a field and forward the methods you need.\nBefore: `class Bytes extends Uint8Array { extra = 1; }`\nAfter:  `class Bytes { data: Uint8Array; extra = 1; constructor(n: number) { this.data = new Uint8Array(n); } }`\n",
  },
  {
    code: "TSN2002",
    title: "class feature not supported yet",
    documentation: "## TSN2002 — class feature not supported yet\n**What:** a class member or form (accessor, private member, static block, decorator, class expression, constructor form, …) tsn cannot compile yet.\nProject TypeScript supports standard class and member decorators, including `context.addInitializer`, with the default settings or `target: \"ESNext\"`. The compiler checks the original TypeScript, then lowers decorators in memory with the embedded tsrs compiler. No separate `tsc` command is needed.\nSet `experimentalDecorators: true` for the legacy TypeScript protocol, including parameter decorators. Set `emitDecoratorMetadata: true` for legacy runtime type information and load the metadata implementation before decorated classes.\nStandard decorator metadata uses `Symbol.metadata`. Define it before the class if the application needs metadata and the runtime does not provide it.\n**Why:** the native backend requires decorators to be lowered before it compiles class bodies. Decorator syntax left in JavaScript or in a runtime dependency under `node_modules` is rejected even with type checking disabled.\n**Rewrite:** compile such dependencies to JavaScript with decorators lowered. Keep conflicting JavaScript output in a separate directory. A generated path must not shadow another file.\nBefore: `const C = class { static { init(); } };`\nAfter:  `class C {}  init();`\n",
  },
  {
    code: "TSN2003",
    title: "a class used as a value",
    documentation: "## TSN2003 — a class used as a value\n**What:** a constructor stored in a variable, passed as an argument, or `new` applied to a variable, in a form not supported yet.\n**Why:** a class value needs a runtime representation of its constructor and static side.\n**Rewrite:** pass a factory function instead of the class.\nBefore: `function make(C: new () => Base) { return new C(); }`\nAfter:  `function make(create: () => Base) { return create(); }  make(() => new Impl());`\n",
  },
  {
    code: "TSN2010",
    title: "operation on a dynamic value",
    documentation: "## TSN2010 — operation on a dynamic value\n**What:** an operation on a value of type `any` / `unknown` (or a union tsn stores dynamically) that tsn does not support on dynamic values yet.\n**Why:** dynamic values carry their type at runtime; only some operations are implemented on them.\n**Rewrite:** narrow the value first (`typeof`, `instanceof`, a type guard) or give it a precise type.\nBefore: `function f(x: unknown) { return x.length; }`\nAfter:  `function f(x: string | unknown[]) { return x.length; }`\n",
  },
  {
    code: "TSN2011",
    title: "conversion between two representations",
    documentation: "## TSN2011 — conversion between two representations\n**What:** a value has to change representation (e.g. a struct to a dictionary, an array of one element type to another) in a way tsn cannot do yet.\n**Why:** tsn picks a native layout per type; converting between layouts must copy and must keep identity and order semantics exactly.\n**Rewrite:** give both sides the same type, or build the target value explicitly (`{ ...src }`, `xs.map(…)`).\nBefore: `const d: Record<string, number> = point;`\nAfter:  `const d: Record<string, number> = { x: point.x, y: point.y };`\n",
  },
  {
    code: "TSN2012",
    title: "object stored by value used by identity",
    documentation: "## TSN2012 — object stored by value used by identity\n**What:** a small object tsn stores by value is compared with `===`, used as a `Map` / `Set` key, or given to `unknown`, and could not be moved to by-pointer storage.\n**Why:** by-value objects have no identity.\n**Rewrite:** compare a field (an id) instead of the object, or key the map by that field.\nBefore: `seen.has(point)`\nAfter:  `seen.has(`${point.x},${point.y}`)`\n",
  },
  {
    code: "TSN2013",
    title: "field order or enumeration that cannot match Node",
    documentation: "## TSN2013 — field order or enumeration that cannot match Node\n**What:** an object's fields are enumerated (`Object.keys`, spread into a dictionary, `JSON.stringify`) but objects of that type are created with different field orders.\n**Why:** Node enumerates in insertion order; a struct has one fixed order.\n**Rewrite:** create objects of the type with the same field order everywhere (or use a `Map`).\nBefore: `const a = { x: 1, y: 2 }; const b: P = { y: 2, x: 1 }; JSON.stringify(b);`\nAfter:  `const b: P = { x: 1, y: 2 };`\n",
  },
  {
    code: "TSN2014",
    title: "object or dictionary shape not supported",
    documentation: "## TSN2014 — object or dictionary shape not supported\n**What:** an object literal, discriminated union, open object, index signature or optional field in a form tsn cannot lay out yet.\n**Why:** objects become structs or typed dictionaries chosen from their types; some shapes have no single layout.\n**Rewrite:** add a discriminant field, give the literal an explicit type, or use `Map` for open-ended keys.\nBefore: `const o: { [k: string]: number } | { name: string } = …;`\nAfter:  `const o: { kind: \"dict\"; m: Map<string, number> } | { kind: \"named\"; name: string } = …;`\n",
  },
  {
    code: "TSN2015",
    title: "union / intersection type not representable",
    documentation: "## TSN2015 — union / intersection type not representable\n**What:** a union, intersection or literal type tsn cannot give a representation yet.\n**Why:** each value needs one native layout; some unions mix layouts tsn cannot tag yet.\n**Rewrite:** use a discriminated union, or split the code per type.\nBefore: `let v: number | string[] | Map<string, number>;`\nAfter:  `let v: { k: \"n\"; n: number } | { k: \"a\"; a: string[] } | { k: \"m\"; m: Map<string, number> };`\n",
  },
  {
    code: "TSN2016",
    title: "generic code not supported",
    documentation: "## TSN2016 — generic code not supported\n**What:** a use of a type parameter or a generic instantiation tsn cannot specialize yet.\n**Why:** generics are specialized per instantiation at compile time.\n**Rewrite:** give the call explicit type arguments, or write the specific type.\nBefore: `wrap(x)  // T inferred from a value tsn cannot see statically`\nAfter:  `wrap<number>(x)`\n",
  },
  {
    code: "TSN2017",
    title: "function value or callback form not supported",
    documentation: "## TSN2017 — function value or callback form not supported\n**What:** a closure, `this` binding, `call` / `apply` / `bind`, overload, arity mismatch or rest/default parameter form tsn cannot compile yet.\n**Why:** function values have fixed C signatures; some forms need adapters tsn does not generate yet.\n**Rewrite:** use an arrow function with the exact parameters the callee expects.\nBefore: `xs.forEach(obj.method.bind(obj));`\nAfter:  `xs.forEach((x) => obj.method(x));`\n",
  },
  {
    code: "TSN2018",
    title: "type with no representation",
    documentation: "## TSN2018 — type with no representation\n**What:** a type (call/construct signature, recursive or mapped/conditional type, declared-only type) tsn cannot give a native representation.\n**Why:** every value needs a layout decided at compile time.\n**Rewrite:** spell out the resulting object type, or use a class.\nBefore: `type R = { [K in keyof T]: Box<T[K]> };  let r: R;`\nAfter:  `interface R { a: Box<number>; b: Box<string>; }`\n",
  },
  {
    code: "TSN2020",
    title: "generators and iterators",
    documentation: "## TSN2020 — generators and iterators\n**What:** a generator / `yield` form, iterator protocol use, or `for…of` over a custom iterable that tsn cannot compile yet.\n**Why:** generators become state machines; some forms (yield inside complex expressions, delegation, return values) are not done yet.\n**Rewrite:** collect into an array, or move the `yield` into its own statement.\nBefore: `const v = f(yield x);`\nAfter:  `const y = yield x; const v = f(y);`\n",
  },
  {
    code: "TSN2021",
    title: "async / await / Promise form",
    documentation: "## TSN2021 — async / await / Promise form\n**What:** an `await` position, Promise combinator or Promise use tsn cannot compile yet.\n**Why:** async functions become state machines; `await` inside some expressions needs splitting tsn does not do yet.\n**Rewrite:** move the `await` into its own statement.\nBefore: `a ||= await load();`\nAfter:  `if (!a) a = await load();`\n",
  },
  {
    code: "TSN2022",
    title: "destructuring form",
    documentation: "## TSN2022 — destructuring form\n**What:** a destructuring pattern (nested, default values, rest, of dynamic values) tsn cannot compile yet.\n**Rewrite:** destructure in steps, or read the fields explicitly.\n**Why:** destructuring is lowered to field reads on the value's representation; some combinations are not done yet.\nBefore: `const { a: { b = 1 } = {} } = o;`\nAfter:  `const a = o.a ?? {}; const b = a.b ?? 1;`\n",
  },
  {
    code: "TSN2023",
    title: "spread / rest form",
    documentation: "## TSN2023 — spread / rest form\n**What:** `...x` in a call, array or object literal, or a rest element, in a form tsn cannot compile yet.\n**Why:** spreads are lowered per representation (arrays, iterables, structs); some combinations are not done yet.\n**Rewrite:** build the array/object explicitly (`concat`, `Object.assign`, a loop), or pass the arguments by name.\nBefore: `f(...args)`\nAfter:  `f(args[0], args[1])`\n",
  },
  {
    code: "TSN2024",
    title: "operator or expression form",
    documentation: "## TSN2024 — operator or expression form\n**What:** an operator (`??=`, `||=`, `delete`, `in`, `typeof`, `instanceof`, comma, assignment used as a value, `++` on unusual targets, …) in a form tsn cannot compile yet.\n**Why:** operators are lowered per operand representation; some combinations are not done yet.\n**Rewrite:** split the expression into simple statements.\nBefore: `while ((m = re.exec(s)) !== null) …`\nAfter:  `for (;;) { m = re.exec(s); if (m === null) break; … }`\n",
  },
  {
    code: "TSN2025",
    title: "statement form",
    documentation: "## TSN2025 — statement form\n**What:** a statement form (labels, `for…in`, `switch` form, `try`/`finally` form, `var` hoisting across blocks, …) tsn cannot compile yet.\n**Why:** statements are lowered to C control flow; some forms are not done yet.\n**Rewrite:** use `for…of Object.keys(o)` instead of `for…in`, `let`/`const` instead of `var`, plain loops instead of labels.\nBefore: `for (const k in o) …`\nAfter:  `for (const k of Object.keys(o)) …`\n",
  },
  {
    code: "TSN2026",
    title: "number / integer semantics",
    documentation: "## TSN2026 — number / integer semantics\n**What:** a numeric operation, conversion or formatting tsn cannot reproduce exactly yet.\n**Why:** numbers are doubles (with integer fast paths); results must match Node bit for bit.\n**Rewrite:** use plain `number` arithmetic, `Math.trunc` / `| 0` explicitly, or `toFixed` with a constant argument.\nBefore: `n.toString(radix)  // radix not constant`\nAfter:  `n.toString(16)`\n",
  },
  {
    code: "TSN2030",
    title: "built-in API form not supported",
    documentation: "## TSN2030 — built-in API form not supported\n**What:** an `Array` / `String` / `Object` / `Map` / `Set` / `Math` / `Number` method, overload or argument form tsn does not implement yet.\n**Why:** built-ins are implemented natively one method (and form) at a time.\n**Rewrite:** use another overload or a simple loop.\nBefore: `xs.flat(depth)`\nAfter:  `xs.flat()`\n",
  },
  {
    code: "TSN2031",
    title: "binary data",
    documentation: "## TSN2031 — binary data\n**What:** a `Buffer`, typed array, `ArrayBuffer`, `DataView`, `TextEncoder` / `TextDecoder` form tsn does not implement yet.\n**Why:** binary data is implemented natively per method and argument form.\n**Rewrite:** use `Uint8Array` with the supported methods, or convert with `Buffer.from(…)` first.\nBefore: `buf.write(str, offset, length, \"latin1\")`\nAfter:  `Buffer.from(str, \"latin1\").copy(buf, offset)`\n",
  },
  {
    code: "TSN2032",
    title: "BigInt",
    documentation: "## TSN2032 — BigInt\n**What:** a `BigInt` operation or conversion tsn does not implement yet.\n**Rewrite:** convert at the boundary with `BigInt(…)` / `Number(…)` and keep arithmetic in one type.\n**Why:** bigints are implemented natively per operation.\nBefore: `BigInt.asUintN(bits, x)  // bits not constant`\nAfter:  `BigInt.asUintN(64, x)`\n",
  },
  {
    code: "TSN2033",
    title: "JSON",
    documentation: "## TSN2033 — JSON\n**What:** a `JSON.parse` / `JSON.stringify` form (reviver, replacer, value type) tsn cannot compile yet.\n**Why:** JSON is decoded/encoded straight from/to the value's native representation chosen from its type.\n**Rewrite:** give the parsed value an explicit type; replace a replacer function by building the object first.\nBefore: `JSON.stringify(v, (k, x) => typeof x === \"bigint\" ? x.toString() : x)`\nAfter:  `JSON.stringify({ ...v, n: v.n.toString() })`\n",
  },
  {
    code: "TSN2034",
    title: "RegExp",
    documentation: "## TSN2034 — RegExp\n**What:** a regular expression feature or method form tsn does not implement yet.\n**Why:** regexes are compiled by tsn's own engine, matching V8's semantics feature by feature.\n**Rewrite:** simplify the pattern (avoid the unsupported feature), or use string methods.\nBefore: `/(?<=\\$)\\d+/`\nAfter:  `/\\$(\\d+)/  // and use match[1]`\n",
  },
  {
    code: "TSN2035",
    title: "Date / Intl / locale",
    documentation: "## TSN2035 — Date / Intl / locale\n**What:** a `Date`, `Intl` or locale-dependent form tsn does not implement yet.\n**Why:** date and locale behavior must match Node's ICU data byte for byte.\n**Rewrite:** use ISO strings / timestamps, or the supported `Intl` constructors and options.\nBefore: `d.toLocaleString(\"de-DE\", { era: \"long\" })`\nAfter:  `d.toISOString()`\n",
  },
  {
    code: "TSN2036",
    title: "reflection and property descriptors",
    documentation: "## TSN2036 — reflection and property descriptors\n**What:** `Reflect`, `Object.defineProperty`, getters/setters on plain objects, `Proxy`, `Object.getOwnPropertyNames` in a form tsn cannot compile.\n**Why:** objects are fixed structs; descriptors and interception need dynamic objects.\n**Rewrite:** use a class with methods or accessors, or a `Map`.\nBefore: `Object.defineProperty(o, \"x\", { get() { return 1; } });`\nAfter:  `class O { get x() { return 1; } }`\n",
  },
  {
    code: "TSN2037",
    title: "Symbol and well-known symbols",
    documentation: "## TSN2037 — Symbol and well-known symbols\n**What:** a `Symbol` use (well-known symbols, symbol-keyed members, `Symbol.for`) tsn cannot compile yet.\n**Why:** symbol-keyed members need dynamic property tables.\n**Rewrite:** use string keys, or implement the iterator protocol on a class.\nBefore: `o[Symbol.toStringTag]`\nAfter:  `o.constructor.name`\n",
  },
  {
    code: "TSN2038",
    title: "errors and exceptions",
    documentation: "## TSN2038 — errors and exceptions\n**What:** an `Error` subclass form, `throw` of an unusual value, or an error property tsn cannot compile yet.\n**Why:** errors are native objects with a fixed set of fields.\n**Rewrite:** subclass `Error` plainly (`class E extends Error { constructor(m: string) { super(m); this.name = \"E\"; } }`) and throw `Error` instances.\nBefore: `throw { code: 1 };`\nAfter:  `throw Object.assign(new Error(\"failed\"), { code: 1 });`\n",
  },
  {
    code: "TSN2040",
    title: "Node built-in module API",
    documentation: "## TSN2040 — Node built-in module API\n**What:** a function, overload or option of a Node built-in module (`fs`, `path`, `process`, `child_process`, `net`, `http`, `events`, streams, …) tsn does not implement yet.\nOn project TypeScript sources, `tsn check` warns about direct calls to imported functions and constructors whose implementation immediately reports an unsupported operation. `--strict-runtime` makes these warnings errors. A conditional refusal for a particular option is outside this check.\n**Why:** Node's built-in modules are reimplemented natively (lib/node), one API at a time.\n**Rewrite:** use a supported overload (often the synchronous or promise form), or check lib/node for what exists.\nBefore: `fs.watch(dir, { recursive: true }, cb)`\nAfter:  `// poll: setInterval(() => fs.statSync(file), 500)`\n",
  },
  {
    code: "TSN2041",
    title: "Web / global API",
    documentation: "## TSN2041 — Web / global API\n**What:** `fetch`, `URL`, `AbortController`, timers, `structuredClone`, `console` or another global in a form tsn does not implement yet.\nThis includes direct calls to known missing ECMAScript built-ins. A declaration describes the TypeScript API, even when the native runtime has no such method. `tsn check` warns about these calls and `tsn check --strict-runtime` rejects them.\n**Why:** globals are reimplemented natively, one API and option at a time.\n**Rewrite:** use a supported form or provide a fallback for missing methods.\nBefore: `console.table(rows)`\nAfter:  `for (const r of rows) console.log(r)`\n",
  },
  {
    code: "TSN2042",
    title: "workers and concurrency",
    documentation: "## TSN2042 — workers and concurrency\n**What:** a `worker_threads`, `Atomics`, `SharedArrayBuffer` or `MessageChannel` form tsn does not implement yet.\nOn project TypeScript sources, `tsn check` reports direct `new` expressions using the `Worker` export from `node:worker_threads` or `worker_threads`. This covers named imports (including aliases), namespace and default imports, and literal `[\"Worker\"]` access on those imports. Constructor references, type-only uses, and calls through reassigned or forwarded values are outside this check's scope. Native compilation still uses the runtime implementation and its `ERR_TSN_UNSUPPORTED` guard.\n**Why:** tsn's runtime is a single heap, so `worker_threads.Worker` is not supported yet; shared-memory forms are limited.\n**Rewrite:** do the work in-process with async I/O, or run a separate program with `child_process.spawn` / `spawnSync`.\nBefore: `import { Worker } from \"node:worker_threads\"; new Worker(\"./worker.js\")`\nAfter:  `spawn(process.execPath, [\"helper.ts\"])  // in-process: for await (const x of fs.promises.glob(...)) { ... }`\n",
  },
  {
    code: "TSN2060",
    title: "third-party package not compiled",
    documentation: "## TSN2060 — third-party package not compiled\n**What:** an npm package tsn has neither compiled from source nor stubbed (lib/npm), or a member of it tsn cannot use.\n**Why:** whole-program compilation needs the package's TypeScript (or typed) source.\n**Rewrite:** use a package tsn supports (see tests/libs.txt), or vendor the needed code as TypeScript.\nBefore: `import pkg from \"some-js-only-package\";`\nAfter:  `import { helper } from \"./vendor/helper.ts\";`\n",
  },
  {
    code: "TSN2061",
    title: "module form",
    documentation: "## TSN2061 — module form\n**What:** an import/export form, an import cycle with initialization order, a type-only name imported as a value, or a namespace form tsn cannot compile yet.\n**Why:** modules are linked statically into one program with a fixed initialization order.\n**Rewrite:** use `import type` for types, plain named imports/exports, and avoid cycles that run code at import time.\nBefore: `import { T } from \"./types.js\";  // T is only a type`\nAfter:  `import type { T } from \"./types.js\";`\n",
  },
  {
    code: "TSN2099",
    title: "other construct not supported yet",
    documentation: "## TSN2099 — other construct not supported yet\n**What:** a construct tsn cannot compile yet that has no more specific code.\n**Why:** see the message; tsn refuses explicitly rather than compile something that would behave differently from Node.\n**Rewrite:** simplify the expression or statement named in the message; `tsn check --format json` gives the exact range.\nBefore: `(the construct named in the message)`\nAfter:  `(the same logic written with plain statements and precisely typed values)`\n",
  },
  {
    code: "TSN3001",
    title: "project or input error",
    documentation: "## TSN3001 — project or input error\n**What:** the project cannot be read (missing tsconfig or entry file, invalid options), or the program is invalid in a way tsn detects.\n**Why:** tsn needs a readable project with an entry file.\n**Rewrite:** fix the path or option named in the message.\nBefore: `tsn run mian.ts`\nAfter:  `tsn run main.ts`\n",
  },
  {
    code: "TSN9001",
    title: "internal compiler error",
    documentation: "## TSN9001 — internal compiler error\n**What:** the compiler reached a state that should not happen.\n**Why:** a bug in tsn.\n**Rewrite:** please report it with the program; meanwhile, rewriting the construct at the reported location usually avoids it.\nBefore: `(the reported construct)`\nAfter:  `(an equivalent simpler form)`\n",
  },
  {
    code: "TSN9002",
    title: "debug self-check failed",
    documentation: "## TSN9002 — debug self-check failed\n**What:** an internal consistency check enabled by a `TSN_*_CHECK` variable failed.\n**Why:** a bug in tsn found by its own checking mode.\n**Rewrite:** report it; run without the check variable to compile normally.\nBefore: `TSN_REP_CHECK=1 tsn build …`\nAfter:  `tsn build …`\n\n# Performance diagnostics\n\n`tsn check --perf` adds notes (severity `note`, codes `TSNPxxx`) where the compiler has taken a slow path it already knows about.\nThey never fail the check (exit 0 if there are no errors) and `tsn build` never prints them. Each names the cost class from\ndocs/perf-model.md and the change that avoids it. Only decisions visible in the generated program are reported.\n\nCodes TSNP101–TSNP106 are the measured hints of `tsn perf`: `tsn perf <entry>` builds the program with the profiling runtime (rt/tsn_prof.h), runs it, and reports the TypeScript lines that\ncost the most *measured* time (time samples, with the collector's time spread over the allocation sites by bytes allocated), each\nwith the counted events behind it (heap allocations and bytes, dynamic-value operations, boxing, string concatenation / slicing).\nSeverity `note`; the JSON adds a `cost` object (`category`, `share` of the run, `counts`, `called_from`). Cost the compiler could\nremove by itself is listed under `compiler_todo`, not as a hint. Interface: README \"tsn perf\".\n",
  },
  {
    code: "TSNP001",
    title: "heap allocation in a loop",
    documentation: "## TSNP001 — heap allocation in a loop\n**What:** an object, array, closure or call result made inside a loop goes to the garbage-collected heap, because it outlives the iteration (stored in an outer variable, a field, a closure, or returned).\n**Why:** cost class \"garbage collector\" (docs/perf-model.md): a heap allocation per iteration plus collection work, where a value local to the iteration would use the function's region (bump allocation, freed at once).\n**Rewrite:** keep the value local to the iteration, or allocate once before the loop and reuse it.\nBefore: `for (const x of xs) out.push({ x, y: f(x) });`\nAfter:  `const ys = new Float64Array(xs.length); for (let i = 0; i < xs.length; i++) ys[i] = f(xs[i]);  // when only numbers are needed`\n",
  },
  {
    code: "TSNP002",
    title: "operation on a dynamic value",
    documentation: "## TSNP002 — operation on a dynamic value\n**What:** a member read, method call, call or arithmetic on a value the compiler represents as a tagged dynamic value: its type is `any`, `unknown` or `object`, a union whose members have no common static representation, an erased type parameter, or a record read by computed key / with an index signature.\n**Why:** cost class \"dynamic value\" (docs/perf-model.md): every operation is a runtime type test plus a by-name property lookup (a hash probe instead of a fixed field offset), and numbers are boxed and unboxed on the way; nothing about the value can be inlined.\n**Rewrite:** give the value a concrete type where it is declared (an interface or class with fixed fields), or narrow it once (`typeof`, a discriminant, `instanceof`) before the operations.\nBefore: `function total(rows: any[]) { let s = 0; for (const r of rows) s += r.price * r.qty; return s; }`\nAfter:  `interface Row { price: number; qty: number }  function total(rows: Row[]) { let s = 0; for (const r of rows) s += r.price * r.qty; return s; }`\n",
  },
  {
    code: "TSNP003",
    title: "interface call through the method table",
    documentation: "## TSNP003 — interface call through the method table\n**What:** a call through an interface implemented by more classes than the guarded direct-call chain covers (4): an indirect call behind a per-site inline cache.\n**Why:** cost class \"e calling convention\" (docs/perf-model.md): an indirect call that cannot be inlined.\n**Rewrite:** if one class reaches this call, type the receiver as that class (or a narrower interface implemented by few classes).\nBefore: `function area(s: Shape) { return s.area(); }  // 7 classes implement Shape`\nAfter:  `function area(s: Circle) { return s.area(); }`\n",
  },
  {
    code: "TSNP004",
    title: "typed view of a dynamic value",
    documentation: "## TSNP004 — typed view of a dynamic value\n**What:** a variable, loop variable or parameter of a typed container type (`T[]`, `Record<string, T>`, an object type) receives a dynamic value (`any`, a property of one, `x as T[]`) and is written afterwards (push, index or field store, `++`, a callee that writes it). Decoding it would make a copy and the writes would be lost (docs/bugs.md 252 / 427), so it is a *view*: it keeps the dynamic value itself and every access goes through it (reads decode per element, writes store into the original). A parameter becomes a view only in a second instance of the function used by the callers that pass a dynamic value (`fdv<mask>_<name>`); typed callers keep the typed function.\n**Why:** cost class \"dynamic value\" for every access through the view.\n**Rewrite:** decode a fresh value instead (`const xs = JSON.parse(text) as T[]`, or a local only used once, `Object.create(null)`, a literal: the copy is then indistinguishable and the typed fast path is used), or copy explicitly (`[...xs]`, `{ ...o }`) when the original does not need to see the writes, or give the source its real type so no decode happens.\n",
  },
  {
    code: "TSNP005",
    title: "temporary storage decision",
    documentation: "## TSNP005 — temporary storage decision\n`tsn audit --temps --all` reports how the compiler handled a small temporary after inlining. This includes guarded optional records and, on the C backend, arrays consumed by a local iterator. A `temp-elided` finding means that the checker accounted for every use and the compiler replaced the heap allocation with private frame storage.\nFor `temp-retained`, inspect the indicated use and the allocation named in the message. An alias, a view, an unknown call or a variable index can prevent replacement. Keep the allocation when another operation needs the original object. Use a runtime measurement to see how often the code executes.\n",
  },
  {
    code: "TSNP101",
    title: "allocation-heavy line",
    documentation: "## TSNP101 — allocation-heavy line\n**What:** many heap allocations at this line (objects, arrays, closures, captured variables, strings, copies made by a library call), measured with their share of the run's time including collector time.\n**Why:** cost class \"allocation / garbage collector\" (docs/perf-model.md): each heap object is an allocation now and tracing / sweeping work later; values that escape their function or loop iteration cannot use the function's region.\n**Rewrite:** the hint names what allocates (an object / array literal, `new`, a closure, `slice` / `split` / `match` / `Object.keys`, a callback adapter) and the matching change: keep the value local, reuse one object or array (reset it), return parts through a reused object instead of a tuple, iterate by index instead of copying, replace `forEach` callbacks that assign outer variables by a `for` loop.\nBefore: `function find(xs: Item[]) { for (const x of xs) { const r = check(x); if (r) return [r, x.kind]; } return [null, \"\"]; }`\nAfter:  `function find(xs: Item[]): Rgba | null { for (const x of xs) { const r = check(x); if (r) return r; } return null; }  // the caller only used [0]`\n",
  },
  {
    code: "TSNP102",
    title: "dynamic-value operations on a hot line",
    documentation: "## TSNP102 — dynamic-value operations on a hot line\n**What:** many member reads / writes / calls / tests on values represented as tagged dynamic values, measured at this line.\n**Why:** cost class \"dynamic value\": a tag test plus a by-name lookup per operation, and boxing of the values stored. The hint names the declaration the dynamic type comes from (the static TSNP002 note of the line, or a declaration of a name used there: `any` / `unknown`, an index signature / `Record`, a union, a type parameter).\n**Rewrite:** give that declaration a concrete type, split a union into one typed path per member (narrow once at the entry), make a generic hot function non-generic, iterate a fixed key list instead of `for…in` over a dictionary.\nBefore: `for (const key in this.entries) { const s = this.entries[key]; … }`\nAfter:  `const keys = Object.keys(entries), schemas = keys.map(k => entries[k]);  for (let i = 0; i < keys.length; i++) { const s = schemas[i]; … }`\n",
  },
  {
    code: "TSNP103",
    title: "values boxed into dynamic values",
    documentation: "## TSNP103 — values boxed into dynamic values\n**What:** numbers / strings / objects converted to dynamic values (or back) many times at this line, with no dynamic operation on them there.\n**Why:** a value of a static type is stored into a dynamic slot (an `any` / `unknown` variable, a union-typed field or parameter, an object literal typed as a dictionary); strings are boxed in a heap cell.\n**Rewrite:** declare the slot with the value's type (`number`, `string`, an interface).\nBefore: `const d: any = { a: i, b: 2 };`\nAfter:  `const d: { a: number; b: number } = { a: i, b: 2 };`\n",
  },
  {
    code: "TSNP104",
    title: "string concatenation on a hot line",
    documentation: "## TSNP104 — string concatenation on a hot line\n**What:** many `+` concatenations at this line, each copying both strings into a new one.\n**Why:** cost class \"strings\". A local `let s` grown with `s += …` is compiled to an in-place append buffer; a field or outer variable is not.\n**Rewrite:** build the string in a local with `+=` and assign it once, or collect the parts and `join(\"\")` once.\nBefore: `for (const p of parts) this.out = this.out + p;`\nAfter:  `let s = this.out; for (const p of parts) s += p; this.out = s;`\n",
  },
  {
    code: "TSNP105",
    title: "substrings on a hot line",
    documentation: "## TSNP105 — substrings on a hot line\n**What:** many `slice` / `substring` / `charAt` / `s[i]` results at this line.\n**Why:** each makes a new string (one-character strings included).\n**Rewrite:** compare character codes (`s.charCodeAt(i) === 47`), keep indexes and compare in place (`startsWith(x, i)`, `indexOf(x, i)`).\nBefore: `if (s[i] === \"/\") …`\nAfter:  `if (s.charCodeAt(i) === 47) …`\n",
  },
  {
    code: "TSNP106",
    title: "library call dominating a line",
    documentation: "## TSNP106 — library call dominating a line\n**What:** a library operation (regular expression, `split`, `replace`, `toLowerCase`, `trim`, number-to-string, `join`) dominates this line's measured time.\n**Why:** cost class \"library call\": the regular-expression engine backtracks (V8 compiles regexes to machine code), the string operations allocate a new result per call.\n**Rewrite:** `test` instead of `exec` / `match` when only a yes/no is needed; test before `replace`; fixed prefixes / substrings with `startsWith` / `indexOf`; normalize once when a value enters the program.\nBefore: `const t = input.replace(/\\\\/g, \"/\");`\nAfter:  `const t = input.includes(\"\\\\\") ? input.replace(/\\\\/g, \"/\") : input;`\n",
  },
];

export function explain(args: string[]): number {
  const arg = args[0];
  if (arg === "--help" || arg === "-h") {
    console.log("usage: tsn explain <code>    explain a diagnostic code (e.g. TSN1003)\n       tsn explain --list    list all diagnostic codes");
    return 0;
  }
  if (arg === undefined || arg === "--list") {
    for (const entry of catalog) console.log(entry.code + "  " + entry.title);
    return arg === undefined ? 2 : 0;
  }
  const code = arg.trim().toUpperCase();
  for (const entry of catalog) {
    if (entry.code === code) {
      process.stdout.write(entry.documentation);
      return 0;
    }
  }
  console.error(`tsn explain: unknown code ${code} (codes: tsn explain --list)`);
  return 1;
}
