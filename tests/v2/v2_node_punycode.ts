// node:punycode preserves raw code points and uses label conversion without IDNA mapping.
import punycode, { version, ucs2, decode, encode, toASCII, toUnicode } from "node:punycode";
import * as bare from "punycode";

console.log(version, punycode.version, bare.version, bare.ucs2 === ucs2,
  punycode.decode === decode, bare.encode === encode, punycode.toASCII === toASCII,
  punycode.toUnicode === toUnicode);
console.log(punycode.encode("mañana"), bare.decode("BCHER-KVA"), decode("dn32g"));

for (const value of [
  "", "-", "a--b", "ABC", "Straße", "☃-⌘", "bücher", "bu\u0308cher", "مثال",
  "他们为什么不说中文", "日本語", "☺☻☹☺☻", "\x00\x7f\x80", "💩😃💩",
  "\ud800", "\udc00", "\ud800\ud800\udc00", "\udbff\uffff\udfff",
]) {
  const points = ucs2.decode(value);
  const ascii = encode(value);
  console.log(JSON.stringify(ascii), points.join(","), ucs2.encode(points) === value, decode(ascii) === value);
}
for (const domain of [
  "", ".", "EXAMPLE.com.", "a..b", "☃.net", "faß.de", "BÜCHER.ORG", "ＦＯＯ。ｃｏｍ",
  "مثال．إختبار｡", "user@中文.com", "ß@XX。bücher", "a@ß@A", "a@@ABC",
  "XN--Maana-PTA", "xn--Maana-PTA", "xn--ABC-", "xn--", "xn--a", "foo\ud800",
]) {
  const ascii = toASCII(domain);
  console.log(JSON.stringify([ascii, toUnicode(domain), toUnicode(ascii)]));
}

for (const value of ["-", "-a", "t", ":", "!", "é", "é-", "9999999999999", "en32g"]) {
  try { console.log(decode(value)); } catch (e: any) { console.log(e.name, e.message); }
}
try { toUnicode("xn--!.xn--999999999999"); } catch (e: any) { console.log(e.name, e.message); }
try { encode("a".repeat(2000) + "\u{10ffff}"); } catch (e: any) { console.log(e.name, e.message); }
for (const point of [-1, 0.5, 0x110000, NaN, Infinity]) {
  try { console.log(ucs2.encode([point])); } catch (e: any) { console.log(e.name, e.message); }
}
