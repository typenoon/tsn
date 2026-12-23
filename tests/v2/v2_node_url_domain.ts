// node:url uses the WHATWG hostname setter for domain conversion. Check both exports,
// the default object and the bare builtin name against Node 24.
import url, { domainToASCII, domainToUnicode } from "node:url";
import * as bare from "url";

console.log("exports", url.domainToASCII === domainToASCII, bare.domainToUnicode === domainToUnicode);
console.log(url.domainToUnicode("xn--espaol-zwa.com"), bare.domainToASCII("中文.com"));
for (const domain of [
  "", ".", "EXAMPLE.com.", "a..b", "_srv.example", "español.com", "中文.com", "日本語.テスト",
  "FAẞ.de", "faß.de", "bu\u0308cher.example", "☃.net", "💩.la", "مثال.إختبار", "ＦＯＯ。ｃｏｍ",
  "123.אב", "1é。אב｡org", "abcא", "ä..Ü", "123.אב．org", "xn--a.例子",
  "bücher.xn--p1ai", "xn--bcher-kva.xn--a", "xn--", "xn--a", "xn--iñvalid.com", "xn--a.测试",
  "a\u200cb", "\u0300x", "\ufffd", "\ud800", "a\u00adb", "a\u0000b", "fo\to\n.BAR", "bad host",
  "invalid@host", "a:80", "a/b", "a?b", "a#b", "a\\b", "a%2fb", "%C3%A9.com", "a%ff", "%",
  "0x7f.1", "127.1", "１.２.３.４", "[0:0:0:0:0:0:0:1]", "[::1]:80", "999.1", "foo.123",
]) {
  const ascii = domainToASCII(domain);
  console.log(JSON.stringify([ascii, domainToUnicode(domain), domainToUnicode(ascii)]));
}

// Explicit undefined is coerced. Omitting the argument or passing a Symbol throws.
for (const convert of [domainToASCII, domainToUnicode]) {
  for (const value of [undefined, null, true, 123, {}, { toString() { return "BÜCHER.DE"; } }]) {
    console.log("coerce", convert(value as any));
  }
  try { (convert as any)(); } catch (e: any) { console.log(e.name, e.code, e.message); }
  try { convert(Symbol("x") as any); } catch (e: any) { console.log(e.name, e.code, e.message); }
}
