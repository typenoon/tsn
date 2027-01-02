/// <reference lib="es2025" />
// Check strings as UTF-16, including paired and lone surrogates. No implicit
// string conversion is allowed, even on receivers with a user toString.
const escapeText = RegExp.escape;
const d = Object.getOwnPropertyDescriptor(RegExp, "escape")!;
console.log(escapeText.name, escapeText.length, d.enumerable, d.writable, d.configurable, d.value === escapeText);
for (const s of [
  "", "a b?", "09", "Z", "_az", "^$\\.*+?()[]{}|/", ",-=<>#&!%:;@~'`\"",
  "\0\b\t\n\v\f\r\x7f\x85\xa0", "\u1680\u2000\u200a\u200b\u2028\u2029\u202f\u205f\u3000\ufeff",
  "中😀é", "\ud800!\udfff", "\ud800\ud800\udfff\udfff", "ab😀c".slice(3),
]) {
  const pattern = escapeText(s);
  console.log(JSON.stringify(pattern), new RegExp("^(?:" + pattern + ")$", "u").test(s));
}
console.log(new RegExp("^(a)\\1" + escapeText("1") + "$").test("aa1"));
let calls = 0;
for (const x of [undefined, null, false, 1, {}, new String("a"), Symbol(), {toString() { calls++; return "a"; }}]) {
  try { console.log(escapeText(x as string)); }
  catch (e) { console.log(e instanceof TypeError, (e as Error).message); }
}
console.log("conversions", calls);
