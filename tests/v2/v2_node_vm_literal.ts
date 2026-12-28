// node:vm with code known at compile time (src/vmscripts.rs, src/hir_vm.rs, lib/node/vm.ts): contexts, free names of the
// context, top-level var / function, completion values, closures, DONT_CONTEXTIFY globals, Script, option errors.
import * as vm from "node:vm";
import defaultVm, { runInNewContext as run } from "node:vm";

const show = (f: () => unknown) => {
  try {
    console.log(f());
  } catch (e: any) {
    console.log("throws", e.name, e.code, e.message);
  }
};

// contexts
const sandbox: any = { a: 2, list: [1, 2, 3] };
console.log(vm.isContext(sandbox), vm.createContext(sandbox) === sandbox, vm.isContext(sandbox), vm.createContext(sandbox) === sandbox);
console.log(vm.isContext([]), vm.isContext({}));
show(() => vm.isContext(5 as any));
show(() => vm.isContext(null as any));
show(() => vm.createContext({}, { microtaskMode: "later" } as any));
show(() => vm.createContext({}, { name: 1 } as any));
show(() => vm.createContext(7 as any));
show(() => vm.runInContext("a", {}));

// free names, var and function declarations, completion values
console.log(vm.runInContext("a + list.length", sandbox));
console.log(vm.runInContext("var v = a * 10; function f() { return v + 1; } f()", sandbox), sandbox.v, typeof sandbox.f, sandbox.f());
console.log(vm.runInContext("x = 5; typeof nope", sandbox), sandbox.x);
show(() => vm.runInContext("nope + 1", sandbox));
console.log(vm.runInContext("Math.max(a, 3) + ':' + list.map(n => n * a).join()", sandbox));
console.log(vm.runInContext("this.y = 7; y + 1", sandbox), sandbox.y);
console.log(vm.runInContext("if (a > 1) { 'big' } else { 'small' }", sandbox));
console.log(vm.runInContext("for (var i = 0, s = 0; i < 4; i++) s += i; s", sandbox), sandbox.i, sandbox.s);
console.log(vm.runInContext("var o = { k: 1, m: 2 }; for (var key in o) {} key", sandbox), sandbox.key);
console.log(vm.runInContext("var [p, { q }] = [1, { q: 2 }]; p + q", sandbox), sandbox.p, sandbox.q);
console.log(vm.runInContext("let local = 4; const c2 = local * 2; c2", sandbox), "local" in sandbox, "c2" in sandbox);
console.log(vm.runInContext("'use strict'; var z = 1; z + a", sandbox));
show(() => vm.runInContext("'use strict'; undeclared = 1", sandbox));
console.log(vm.runInContext("globalThis === this && typeof globalThis", sandbox));
console.log(vm.runInContext("a++; a", sandbox), sandbox.a);
console.log(vm.runInContext("var undef; typeof undef", sandbox));
console.log(vm.runInContext("class K { get v() { return a; } } new K().v", sandbox));
console.log(vm.runInContext("try { missing } catch (e) { e.name + ': ' + e.message }", sandbox));
console.log(vm.runInContext("[typeof Array, typeof JSON.parse, typeof Promise, typeof process, typeof setTimeout]", sandbox).join());

// closures over context names
const counter: any = vm.createContext({ n: 0 });
vm.runInContext("var inc = function () { n += 1; return n; }; var get = () => n", counter);
console.log(counter.inc(), counter.inc(), counter.get(), counter.n);
counter.n = 40;
console.log(counter.inc());

// a global object for a new context (what jsdom's runScripts option creates)
const g: any = vm.createContext(vm.constants.DONT_CONTEXTIFY);
console.log(vm.isContext(g), g.globalThis === g, typeof g.Array, typeof g.Uint8Array, Object.keys(g).length, "Math" in g);
console.log(Object.getOwnPropertyDescriptor(g, "Array")!.enumerable, Object.getOwnPropertyDescriptor(g, "NaN")!.writable);
console.log(vm.runInContext("void globalThis.Temporal; void Date.prototype.toTemporalInstant", g));
console.log(vm.runInContext("typeof Array.isArray + ' ' + (globalThis === this)", g));
console.log(vm.runInContext("typeof SharedArrayBuffer + ' ' + new SharedArrayBuffer(4).byteLength", g), typeof g.SharedArrayBuffer);
g.custom = 3;
console.log(vm.runInContext("custom * 2", g));
console.log(vm.createContext(vm.constants.DONT_CONTEXTIFY) !== g);

// runInNewContext, Script, createScript, runInThisContext
console.log(vm.runInNewContext("p + q", { p: 2, q: 3 }));
const script = new vm.Script("count += 1; count");
const c1 = vm.createContext({ count: 0 });
console.log(script.runInContext(c1), script.runInContext(c1), script.runInNewContext({ count: 10 }), c1.count);
console.log((vm as any).createScript("count * 3").runInContext(c1));
(globalThis as any).shared = 41;
console.log(vm.runInThisContext("shared + 1"));
console.log(new vm.Script("typeof shared", "file.js").runInThisContext());

// a top-level function is a property of the context: its name reads and writes that property, in closures too
const fns: any = vm.createContext({});
console.log(vm.runInNewContext("function f() { return 1; } this.f = () => 2; f()"));
vm.runInContext("function f() { return 1; } function callF() { return f(); } const viaClosure = () => ({ f }).f(); this.viaClosure = viaClosure", fns);
console.log(fns.f(), fns.callF(), fns.viaClosure(), fns.f.name);
fns.f = () => "host";
console.log(fns.callF(), fns.viaClosure(), vm.runInContext("f() + typeof f", fns));
console.log(vm.runInContext("function fact(n) { return n < 2 ? 1 : n * fact(n - 1); } fact(5)", fns));
fns.savedFact = fns.fact;
fns.fact = () => 100;
console.log(vm.runInContext("savedFact(3)", fns));
console.log(vm.runInContext("function r() {} r = 2; r++; r", fns), fns.r);
console.log(vm.runInContext("function s() { return 1; } var s = 5; s", fns), fns.s);
console.log(vm.runInContext("function d() { return 1; } function d() { return 2; } d()", fns), fns.d());
console.log(vm.runInContext("function t1() {} function t2() {} ({ t1, k: t2 } = { t1: 3, k: 4 }); [t1, t2].join()", fns), fns.t1, fns.t2);
console.log(vm.runInContext("var early = e1(); function e1() { return 'hoisted'; } early", fns));
console.log(vm.runInContext("function outer(f) { return f; } outer(7)", fns), vm.runInContext("function o2() { function f() { return 'inner'; } return f(); } o2()", fns), fns.f());

// a directive is an expression statement: the script's value until another one runs
console.log(vm.runInNewContext("'hello'"), vm.runInNewContext("'use strict'"), vm.runInNewContext("'a'; \"b\"; var q = 1; function z() {}"), vm.runInNewContext("'a'; 2"));

// a strict store to a built-in that the context object does not have makes a property of the context
console.log(vm.runInNewContext("'use strict'; Math = 1; Math"), typeof Math.max);
const strict: any = vm.createContext({});
console.log(vm.runInContext("'use strict'; (function () { JSON = 'mine'; globalThis = 4; })(); JSON", strict), strict.JSON, strict.globalThis);
show(() => vm.runInContext("'use strict'; notThere = 1", strict));

// built-ins and globals that only the scripts name: their modules run before the program
console.log(vm.runInNewContext("typeof Atomics + ':' + typeof WebAssembly + ':' + typeof Intl"));
console.log(vm.runInNewContext("Atomics.add(new Int32Array([5]), 0, 2)"), vm.runInNewContext("typeof WebAssembly.Module"));
console.log(vm.runInThisContext("new URL('https://example.com/a?b=2').searchParams.get('b')"), new vm.Script("typeof EventTarget").runInThisContext());
console.log(vm.runInNewContext("typeof URLSearchParams + typeof Buffer"), vm.runInThisContext("typeof Buffer.from"));

// the calls that count: node:vm's under any name (src/vm_callee.rs), and only node:vm's
const { runInNewContext: fresh, Script: S } = vm;
const again = fresh;
console.log(run("1 + 2"), defaultVm.runInNewContext("2 + 2"), fresh("3 + 2"), again("4 + 2"), new S("5 + 2").runInNewContext(), (0, vm.runInNewContext)("6 + 2"), vm["runInNewContext"]("7 + 2"));
console.log(process.getBuiltinModule("node:vm").runInNewContext("8 + 2"));
const other = { Script: (s: string) => s.length, runInNewContext: (s: string) => s.toUpperCase() };
console.log(other.Script("break;"), other.runInNewContext("let a; var a"));
{
  const vm = other;
  console.log(vm.Script("return 1; }"));
}

// completion values, as V8 computes them
console.log(fresh("try { 1 } finally { 2 }"), fresh("7; if (false) 9"), fresh("7; if (true) 9"), fresh("1; {}"), fresh("1; var x = 2"), fresh("1; for (var i = 0; i < 0; i++) ;"));
console.log(fresh("do { 1; if (true) { break; } } while (0)"), fresh("do { try { 39 } finally { 42; break } } while (0)"), fresh("do { try { 39 } finally { break } } while (0)"));
console.log(fresh("try { 1; var q = nope(); } catch (e) {}"), fresh("try { 1; nope(); } catch (e) {}"), fresh("switch (1) { case 1: 2; case 2: ; }"), fresh("l: { 1; break l; }"), fresh("for (let i of [1, 2, 3]) i * 2"));
console.log(JSON.stringify([fresh("(function () {})").name, fresh("() => 1").name, fresh("(class {})").name, fresh("var named = function () {}; named").name]));
console.log(fresh("var a\n(5)"), fresh("var e = () => 3\n;(e())"));

// var: the context object is not read or changed until there is a value, and a built-in stays
let reads = 0;
const getter: any = { get gg() { reads++; return 7; } };
console.log(fresh("var gg; 0", getter), reads, fresh("var gg; gg", getter), reads);
const vars: any = vm.createContext({});
console.log(vm.runInContext("var Math; typeof Math", vars), vm.runInContext("var u; typeof u", vars), vm.runInContext("u", vars), vm.runInContext("'use strict'; u = 3; u", vars), Object.keys(vars).join());
console.log(vm.runInContext("var later; function f() { return typeof later; } f()", vars), Object.keys(vars).join());
const real: any = vm.createContext(vm.constants.DONT_CONTEXTIFY);
console.log(JSON.stringify([vm.runInContext("var x; function h() {} Object.getOwnPropertyDescriptor(this, 'x')", real), Object.getOwnPropertyDescriptor(real, "h")!.configurable]));
console.log(vm.runInContext("NaN", vars), fresh("NaN + 1 + typeof NaN", { NaN: "mine" }));

// `this`: the context in the script's own code, and in a sloppy function called without one
console.log(fresh("(() => this === globalThis)()"), fresh("function f() { return this === globalThis } f()"), fresh("(function () { return (() => this === globalThis)() })()"));
console.log(fresh("(function () { 'use strict'; return this })()"), fresh("'use strict'; (function () { return this })()"), fresh("var o = { m() { return this === o } }; o.m()"), fresh("class A { m() { return this } } (0, new A().m)()"));
console.log(fresh("(function () { this.made = 4 })(); made"), fresh("(function (root) { root.lib = 1 })(this); lib"), fresh("(() => this).toString()"));

// option errors
show(() => new vm.Script("1", { lineOffset: 1.5 } as any));
show(() => new vm.Script("1", { filename: 3 } as any));
show(() => new vm.Script("1", 5 as any));
show(() => vm.runInContext("a", sandbox, { timeout: 0 }));
show(() => vm.runInContext("a", sandbox, { displayErrors: "yes" } as any));
show(() => script.runInContext({}));
show(() => vm.runInNewContext("p", { p: 1 }, { contextName: 2 } as any));

// code known only at run time: `this` or one identifier runs (jsdom: vm.runInContext(globalName, window))
const label = (r: unknown) => (r === g ? "the context" : typeof r === "function" ? `function ${(r as Function).name}` : r);
const dynamic = ["this", "Object", " Math ;\n", "custom", "globalThis", "undefined", "NaN", "eval", "nope", "process", "let", "await", "ün"];
const shadowing: any = vm.createContext({ undefined: 5, NaN: "not NaN" });
for (const code of ["undefined", "NaN"]) show(() => vm.runInContext(code, shadowing));
for (const code of dynamic) show(() => label(vm.runInContext(code, g)));
for (const name of ["Object", "Array", "JSON", "Promise", "parseInt", "Symbol", "WeakRef", "SharedArrayBuffer", "globalThis", "eval"]) {
  const code = [name][0];
  console.log(name, vm.runInContext(code, g) === g[name]);
}
const inherited: any = vm.createContext(Object.create({ fromProto: "proto" }));
inherited.own = 1;
for (const code of ["own", "fromProto", "Math", "process", "this"]) show(() => label(vm.runInContext(code, inherited)));
const dynScript = new vm.Script(["count"][0]);
console.log(dynScript.runInContext(c1), dynScript.runInNewContext({ count: 9 }), vm.runInThisContext(["shared"][0]));
show(() => vm.runInThisContext(["process"][0]) === process);
