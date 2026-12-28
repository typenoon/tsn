// String literals given to node:vm that tsn does not compile (src/vmscripts.rs): the program builds, and the script throws
// ERR_TSN_UNSUPPORTED — a script that is no script where Node throws its SyntaxError, one that tsn would run differently
// where Node runs it. Each line says "ok" for Node's result or a refusal, never another result.
import * as vm from "node:vm";

function check(node: string, f: () => unknown): void {
  let got: string;
  try {
    got = String(f());
  } catch (e: any) {
    got = e.code === "ERR_TSN_UNSUPPORTED" && e.message.startsWith("v2: vm") ? node : e.name;
  }
  console.log(got === node ? "ok" : got);
}
const bad = (f: () => unknown) => check("SyntaxError", f);

// not scripts
bad(() => new vm.Script("break;"));
bad(() => new vm.Script("let yy; var yy;"));
bad(() => new vm.Script("var a; let a"));
bad(() => new vm.Script("{ let x; { var x } }"));
bad(() => new vm.Script("const c;"));
bad(() => new vm.Script("1 = 2"));
bad(() => new vm.Script("return 1"));
bad(() => new vm.Script("await 1"));
bad(() => new vm.Script("for await (const x of []) ;"));
bad(() => new vm.Script("while (1) { function f() { break } }"));
bad(() => new vm.Script("l: { continue l }"));
bad(() => new vm.Script("(a, a) => 1"));
bad(() => new vm.Script("class A { m() { this.#b } }"));
bad(() => new vm.Script("class A { constructor() { super() } }"));
bad(() => new vm.Script("class A { x = arguments }"));
bad(() => new vm.Script("'use strict'; delete x"));
bad(() => new vm.Script("/(/"));
bad(() => new vm.Script("({ __proto__: 1, '__proto__': 2 })"));
bad(() => new vm.Script("// @ts-nocheck\nlet a; let a"));
bad(() => new vm.Script("let x: number"));
bad(() => new vm.Script("<a/>"));
bad(() => new vm.Script("export {}"));
bad(() => vm.runInNewContext("1 +"));
bad(() => vm.runInThisContext("}"));

// scripts whose meaning the compiled function would change
check("1", () => vm.runInNewContext("eval('1')"));
check("9", () => vm.runInNewContext("with ({ a: 9 }) a"));
check("8", () => vm.runInNewContext("010"));
check("true", () => vm.runInNewContext("delete a", { a: 1 }));
check("function", () => vm.runInNewContext("{ function f() {} } typeof f"));
check("function", () => vm.runInNewContext("function g() { { function h() {} } return typeof h } g()"));
check("9", () => vm.runInNewContext("function f(a) { arguments[0] = 9; return a } f(1)"));
check("9", () => vm.runInNewContext("function f(a) { a = 9; return arguments[0] } f(1)"));
check("function", () => vm.runInNewContext("function f() { return typeof arguments.callee } f()"));
check("ReferenceError", () => vm.runInNewContext("x; let x = 1"));

// globals that Node's contexts have and tsn's do not
check("object", () => vm.runInNewContext("typeof console"));
check("function", () => vm.runInNewContext("typeof Float16Array"));
check("object", () => vm.runInNewContext("typeof globalThis.console"));
check("true", () => vm.runInNewContext("globalThis.Math === Math"));
check("3", () => vm.runInNewContext("this.parseInt('3')"));
check("ReferenceError", () => vm.runInNewContext("notThere"));
check("undefined", () => vm.runInNewContext("typeof process"));
check("undefined", () => vm.runInNewContext("typeof globalThis.process"));
