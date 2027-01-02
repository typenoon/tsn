export {};
// A hoisted closure writes into a local lexical binding before initialization.
// Node prints next, close, ReferenceError. The write must throw, and IteratorClose
// must preserve that throw. See src/hir_tdz.rs and finish_array_pattern in
// src/hir_pattern.rs. Move into tests/v2 when local TDZ writes are checked.
function* rows() {
  try { console.log("next"); yield 1; }
  finally { console.log("close"); throw "close"; }
}
function test() {
  function assign() { [x] = rows(); }
  try { assign(); }
  catch (e) { console.log(e instanceof ReferenceError ? "ReferenceError" : String(e)); }
  let x: number;
}
test();
