// URL and URLSearchParams for v2 (the globals, and the classes the url module exports), written per the WHATWG URL standard
// (https://url.spec.whatwg.org/); behavior matches Node. Ported from v1's lib/classes/url.ts with v1's workarounds removed:
// one URLSearchParams constructor judging its argument by value, real iterators.
//
// Not done (says `v2: ... not supported yet` and stops, never a result that differs from Node):
// - Internationalized domain names in URL hosts (including from percent-escapes). Only the explicit
//   domain conversion APIs pull in the IDNA tables. ASCII xn-- labels are kept as written.
import { hexValue, utf8Decode, decodeComponentStrict, toWellFormed } from "./file_url.ts";

function unsupported(what: string): never {
  throw new Error("v2: " + what + " not supported yet");
}

const HEX = "0123456789ABCDEF";
const HEX_LOWER = "0123456789abcdef";

// ---------- Bytes, UTF-8, percent-encoding ----------

// Append the UTF-8 bytes of a code point to out.
function pushUtf8(out: number[], cp: number): void {
  if (cp < 0x80) {
    out.push(cp);
  } else if (cp < 0x800) {
    out.push(0xc0 | (cp >> 6));
    out.push(0x80 | (cp & 0x3f));
  } else if (cp < 0x10000) {
    out.push(0xe0 | (cp >> 12));
    out.push(0x80 | ((cp >> 6) & 0x3f));
    out.push(0x80 | (cp & 0x3f));
  } else {
    out.push(0xf0 | (cp >> 18));
    out.push(0x80 | ((cp >> 12) & 0x3f));
    out.push(0x80 | ((cp >> 6) & 0x3f));
    out.push(0x80 | (cp & 0x3f));
  }
}

// The code points of a string. Lone surrogate code units are treated as the replacement character U+FFFD (the USVString in the standard).
function codePoints(s: string): number[] {
  const out: number[] = [];
  for (const ch of s) {
    let cp = ch.codePointAt(0) ?? 0;
    if (cp >= 0xd800 && cp <= 0xdfff) cp = 0xfffd;
    out.push(cp);
  }
  return out;
}

// The UTF-8 bytes of a string.
function utf8Bytes(s: string): number[] {
  const out: number[] = [];
  for (const ch of s) {
    let cp = ch.codePointAt(0) ?? 0;
    if (cp >= 0xd800 && cp <= 0xdfff) cp = 0xfffd;
    pushUtf8(out, cp);
  }
  return out;
}

// The value of one hex digit, -1 if it is not one.

function isDigit(c: number): boolean {
  return c >= 48 && c <= 57;
}

function isAlpha(c: number): boolean {
  return (c >= 65 && c <= 90) || (c >= 97 && c <= 122);
}

// Write one byte as %XX (uppercase).
function percentByte(b: number): string {
  return "%" + HEX.charAt(b >> 4) + HEX.charAt(b & 15);
}

// Decode percent-escapes (leniently): %XX becomes that byte, a malformed % is kept as-is.
function percentDecode(bytes: number[]): number[] {
  const out: number[] = [];
  let i = 0;
  while (i < bytes.length) {
    const b = bytes[i];
    if (b === 37 && i + 2 < bytes.length && hexValue(bytes[i + 1]) >= 0 && hexValue(bytes[i + 2]) >= 0) {
      out.push(hexValue(bytes[i + 1]) * 16 + hexValue(bytes[i + 2]));
      i += 3;
    } else {
      out.push(b);
      i++;
    }
  }
  return out;
}

// Decode UTF-8 bytes into a string. When strict is false: invalid spots produce the replacement character U+FFFD (the standard's "UTF-8 decode without BOM");
// when strict is true: any invalid spot returns null.


// The percent-encode sets, each larger than the last (spec section 1.3).
const SET_C0 = 0; // control characters and non-ASCII
const SET_FRAGMENT = 1; // fragment
const SET_QUERY = 2; // query
const SET_SPECIAL_QUERY = 3; // query for special schemes (plus ')
const SET_PATH = 4; // path
const SET_USERINFO = 5; // username and password
const SET_COMPONENT = 6; // the encodeURIComponent set
const SET_FORM = 7; // application/x-www-form-urlencoded

function inEncodeSet(c: number, set: number): boolean {
  if (c < 0x20 || c > 0x7e) return true;
  if (set === SET_C0) return false;
  if (set === SET_FRAGMENT) return c === 0x20 || c === 0x22 || c === 0x3c || c === 0x3e || c === 0x60;
  // query: space " # < >
  if (c === 0x20 || c === 0x22 || c === 0x23 || c === 0x3c || c === 0x3e) return true;
  if (set === SET_QUERY) return false;
  if (set === SET_SPECIAL_QUERY) return c === 0x27;
  // path: plus ? ^ ` { }
  if (c === 0x3f || c === 0x5e || c === 0x60 || c === 0x7b || c === 0x7d) return true;
  if (set === SET_PATH) return false;
  // userinfo: plus / : ; = @ [ \ ] |
  if (c === 0x2f || c === 0x3a || c === 0x3b || c === 0x3d || c === 0x40 || c === 0x5b || c === 0x5c || c === 0x5d || c === 0x7c) return true;
  if (set === SET_USERINFO) return false;
  // component: plus $ % & + ,
  if ((c >= 0x24 && c <= 0x26) || c === 0x2b || c === 0x2c) return true;
  if (set === SET_COMPONENT) return false;
  // form: plus ! ' ( ) ~
  return c === 0x21 || (c >= 0x27 && c <= 0x29) || c === 0x7e;
}

// Encode one code point per a set: those in the set become %XX of its UTF-8 bytes, others are kept as-is.
function encodeCodePoint(cp: number, set: number): string {
  if (!inEncodeSet(cp, set)) return String.fromCodePoint(cp);
  if (cp < 0x80) return percentByte(cp);
  const bytes: number[] = [];
  pushUtf8(bytes, cp);
  let out = "";
  for (const b of bytes) out += percentByte(b);
  return out;
}

// Encode a whole string per a set.
function encodeString(s: string, set: number): string {
  let out = "";
  for (const cp of codePoints(s)) out += encodeCodePoint(cp, set);
  return out;
}

// ---------- Hosts ----------

// Characters not allowed in a hostname (the standard's forbidden host code points).
function forbiddenHost(c: number): boolean {
  return c === 0 || c === 9 || c === 10 || c === 13 || c === 32 || c === 35 || c === 47 || c === 58 || c === 60 || c === 62 || c === 63 || c === 64 || c === 91 || c === 92 || c === 93 || c === 94 || c === 124;
}

// Characters not allowed in a domain: the above, plus control characters, %, and DEL.
function forbiddenDomain(c: number): boolean {
  return forbiddenHost(c) || c <= 31 || c === 37 || c === 127;
}

// One numeric part of an IPv4 address: decimal, 0x-prefixed hex, or 0-prefixed octal. Returns -1 when not a number.
function parseIPv4Number(input: string): number {
  if (input === "") return -1;
  let s = input;
  let radix = 10;
  if (s.length >= 2 && (s.startsWith("0x") || s.startsWith("0X"))) {
    s = s.slice(2);
    radix = 16;
  } else if (s.length >= 2 && s.startsWith("0")) {
    s = s.slice(1);
    radix = 8;
  }
  if (s === "") return 0;
  let value = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    let d = -1;
    if (radix === 16) d = hexValue(c);
    else if (isDigit(c)) d = c - 48;
    if (d < 0 || d >= radix) return -1;
    value = value * radix + d;
  }
  return value;
}

// Whether the last label of the domain is a number (if so, the whole host must be parsed as an IPv4 address).
function endsInNumber(input: string): boolean {
  const parts = input.split(".");
  if (parts[parts.length - 1] === "") {
    if (parts.length === 1) return false;
    parts.pop();
  }
  const last = parts[parts.length - 1];
  if (last !== "") {
    let allDigits = true;
    for (let i = 0; i < last.length; i++) if (!isDigit(last.charCodeAt(i))) allDigits = false;
    if (allDigits) return true;
  }
  return parseIPv4Number(last) >= 0;
}

// Parse an IPv4 address and write it as a.b.c.d. Returns null on failure.
function parseIPv4(input: string): string | null {
  const parts = input.split(".");
  if (parts[parts.length - 1] === "") {
    if (parts.length > 1) parts.pop();
  }
  if (parts.length > 4) return null;
  const numbers: number[] = [];
  for (const part of parts) {
    const n = parseIPv4Number(part);
    if (n < 0) return null;
    numbers.push(n);
  }
  for (let i = 0; i < numbers.length - 1; i++) if (numbers[i] > 255) return null;
  const last = numbers[numbers.length - 1];
  if (last >= Math.pow(256, 5 - numbers.length)) return null;
  let ipv4 = last;
  for (let i = 0; i < numbers.length - 1; i++) ipv4 += numbers[i] * Math.pow(256, 3 - i);
  const out: string[] = [];
  for (let i = 0; i < 4; i++) {
    out.unshift(String(ipv4 % 256));
    ipv4 = Math.floor(ipv4 / 256);
  }
  return out.join(".");
}

// Parse an IPv6 address (the part inside the brackets) and write it in canonical form (lowercase, longest run of zeros collapsed to ::). Returns null on failure.
function parseIPv6(input: string): string | null {
  const s = codePoints(input);
  const n = s.length;
  const address: number[] = [0, 0, 0, 0, 0, 0, 0, 0];
  let pieceIndex = 0;
  let compress = -1;
  let p = 0;
  if (p < n && s[p] === 58) {
    if (p + 1 >= n || s[p + 1] !== 58) return null;
    p += 2;
    pieceIndex++;
    compress = pieceIndex;
  }
  while (p < n) {
    if (pieceIndex === 8) return null;
    if (s[p] === 58) {
      if (compress !== -1) return null;
      p++;
      pieceIndex++;
      compress = pieceIndex;
      continue;
    }
    let value = 0;
    let length = 0;
    while (length < 4 && p < n && hexValue(s[p]) >= 0) {
      value = value * 16 + hexValue(s[p]);
      p++;
      length++;
    }
    if (p < n && s[p] === 46) {
      // An IPv4 address is embedded at the end
      if (length === 0) return null;
      p -= length;
      if (pieceIndex > 6) return null;
      let numbersSeen = 0;
      while (p < n) {
        let ipv4Piece = -1;
        if (numbersSeen > 0) {
          if (s[p] === 46 && numbersSeen < 4) p++;
          else return null;
        }
        if (p >= n || !isDigit(s[p])) return null;
        while (p < n && isDigit(s[p])) {
          const num = s[p] - 48;
          if (ipv4Piece === -1) ipv4Piece = num;
          else if (ipv4Piece === 0) return null;
          else ipv4Piece = ipv4Piece * 10 + num;
          if (ipv4Piece > 255) return null;
          p++;
        }
        address[pieceIndex] = address[pieceIndex] * 256 + ipv4Piece;
        numbersSeen++;
        if (numbersSeen === 2 || numbersSeen === 4) pieceIndex++;
      }
      if (numbersSeen !== 4) return null;
      break;
    } else if (p < n && s[p] === 58) {
      p++;
      if (p >= n) return null;
    } else if (p < n) {
      return null;
    }
    address[pieceIndex] = value;
    pieceIndex++;
  }
  if (compress !== -1) {
    let swaps = pieceIndex - compress;
    pieceIndex = 7;
    while (pieceIndex !== 0 && swaps > 0) {
      const t = address[compress + swaps - 1];
      address[compress + swaps - 1] = address[pieceIndex];
      address[pieceIndex] = t;
      pieceIndex--;
      swaps--;
    }
  } else if (pieceIndex !== 8) {
    return null;
  }
  // Write it out: find the first longest run of at least two zero pieces
  let best = -1;
  let bestLen = 1;
  let i = 0;
  while (i < 8) {
    if (address[i] !== 0) {
      i++;
      continue;
    }
    let j = i;
    while (j < 8 && address[j] === 0) j++;
    if (j - i > bestLen) {
      best = i;
      bestLen = j - i;
    }
    i = j;
  }
  let out = "";
  let ignore0 = false;
  for (let k = 0; k < 8; k++) {
    if (ignore0 && address[k] === 0) continue;
    if (ignore0) ignore0 = false;
    if (best === k) {
      out += k === 0 ? "::" : ":";
      ignore0 = true;
      continue;
    }
    out += hexLower(address[k]);
    if (k !== 7) out += ":";
  }
  return out;
}

// Write a number as lowercase hex without zero-padding.
function hexLower(v: number): string {
  if (v === 0) return "0";
  let out = "";
  let x = v;
  while (x > 0) {
    out = HEX_LOWER.charAt(x % 16) + out;
    x = Math.floor(x / 16);
  }
  return out;
}

// Parse a host, returning its written form (domain lowercased, IPv4 as a.b.c.d, IPv6 in brackets). Returns null on failure.
// opaque: the host of a non-special scheme, not parsed as a domain, only encoded.
function parseHost(input: string, opaque: boolean): string | null {
  if (input.startsWith("[")) {
    if (!input.endsWith("]")) return null;
    const v6 = parseIPv6(input.slice(1, input.length - 1));
    if (v6 === null) return null;
    return "[" + v6 + "]";
  }
  if (opaque) {
    const cps = codePoints(input);
    for (const c of cps) if (forbiddenHost(c)) return null;
    let out = "";
    for (const c of cps) out += encodeCodePoint(c, SET_C0);
    return out;
  }
  // Domain: first decode percent-escapes, then decode as UTF-8, then "domain to ASCII".
  const bytes = percentDecode(utf8Bytes(input));
  let domain = "";
  for (const b of bytes) {
    if (b >= 0x80) unsupported("internationalized domain names in URL hosts (" + input + ")");
    // When fully ASCII, "domain to ASCII" is just lowercasing
    domain += String.fromCodePoint(b >= 65 && b <= 90 ? b + 32 : b);
  }
  // (an xn-- label of an ASCII domain is kept as written: Node does not validate its punycode — "xn--a", "xn--" parse)
  return parseAsciiDomain(domain);
}

function parseAsciiDomain(domain: string): string | null {
  if (domain === "") return null;
  for (let i = 0; i < domain.length; i++) if (forbiddenDomain(domain.charCodeAt(i))) return null;
  if (endsInNumber(domain)) return parseIPv4(domain);
  return domain;
}

// Node 24's domain conversion APIs take a hostname, not a full URL. As with the hostname
// setter, tabs and line breaks disappear, and a path, query or fragment ends the input.
// Keep IDNA out of the ordinary URL parser's link set.
declare function __tsn2_net_idna(domain: string, unicode: boolean): string;
export function parseDomain(input: string, unicode: boolean): string {
  let host = input.replace(/[\t\r\n]/g, "");
  const end = host.search(/[\\/?#]/);
  if (end >= 0) host = host.slice(0, end);
  if (host.startsWith("[")) return parseHost(host, false) ?? "";
  const decoded = decodeComponentStrict(host);
  if (decoded === null) return "";
  // ASCII hosts are accepted without validating xn-- labels. For Unicode input, UTS #46
  // validates each label, including existing xn-- labels.
  const ascii = /[^\x00-\x7f]/.test(decoded) ? __tsn2_net_idna(decoded, false) : decoded.toLowerCase();
  const result = parseAsciiDomain(ascii) ?? "";
  return unicode && result.includes("xn--") ? __tsn2_net_idna(result, true) : result;
}

// ---------- URL record and parsing ----------

// A parsed URL (the URL record in the standard).
class UrlRecord {
  scheme: string = "";
  username: string = "";
  password: string = "";
  // The host's written form; null means no host, "" means an empty host (file:///x)
  host: string | null = null;
  // Port; -1 means none (or the scheme's default port)
  port: number = -1;
  // Path: segment by segment; when opaque is true, the path is one unsegmented string stored in opaquePath (mailto:x, data:...)
  path: string[] = [];
  opaque: boolean = false;
  opaquePath: string = "";
  query: string | null = null;
  fragment: string | null = null;
}

function isSpecialScheme(s: string): boolean {
  return s === "http" || s === "https" || s === "ftp" || s === "file" || s === "ws" || s === "wss";
}

// A scheme's default port, -1 when it has none.
function defaultPort(s: string): number {
  if (s === "http" || s === "ws") return 80;
  if (s === "https" || s === "wss") return 443;
  if (s === "ftp") return 21;
  return -1;
}

// Whether two code points are a Windows drive letter (C: or C|).
function isDriveLetter(a: number, b: number): boolean {
  return isAlpha(a) && (b === 58 || b === 124);
}

// Whether the string is a normalized drive letter (C:).
function isNormalizedDrive(s: string): boolean {
  return s.length === 2 && isAlpha(s.charCodeAt(0)) && s.charCodeAt(1) === 58;
}

// Whether the input from p starts with a drive letter (followed by end or / \ ? #).
function startsWithDrive(cps: number[], p: number): boolean {
  if (p + 1 >= cps.length) return false;
  if (!isDriveLetter(cps[p], cps[p + 1])) return false;
  if (p + 2 === cps.length) return true;
  const c = cps[p + 2];
  return c === 47 || c === 92 || c === 63 || c === 35;
}

// Remove the last path segment (not a drive letter under the file scheme).
function shortenPath(url: UrlRecord): void {
  if (url.scheme === "file" && url.path.length === 1 && isNormalizedDrive(url.path[0])) return;
  if (url.path.length > 0) url.path.pop();
}

function isSingleDot(s: string): boolean {
  return s === "." || s === "%2e" || s === "%2E";
}

function isDoubleDot(s: string): boolean {
  if (s === "..") return true;
  const l = s.toLowerCase();
  return l === ".%2e" || l === "%2e." || l === "%2e%2e";
}

function copyPath(p: string[]): string[] {
  const out: string[] = [];
  for (const seg of p) out.push(seg);
  return out;
}

// Parser states (the state machine in spec section 4.4).
const ST_SCHEME_START = 1;
const ST_SCHEME = 2;
const ST_NO_SCHEME = 3;
const ST_SPECIAL_RELATIVE_OR_AUTHORITY = 4;
const ST_PATH_OR_AUTHORITY = 5;
const ST_RELATIVE = 6;
const ST_RELATIVE_SLASH = 7;
const ST_SPECIAL_AUTHORITY_SLASHES = 8;
const ST_SPECIAL_AUTHORITY_IGNORE_SLASHES = 9;
const ST_AUTHORITY = 10;
const ST_HOST = 11;
const ST_HOSTNAME = 12;
const ST_PORT = 13;
const ST_FILE = 14;
const ST_FILE_SLASH = 15;
const ST_FILE_HOST = 16;
const ST_PATH_START = 17;
const ST_PATH = 18;
const ST_OPAQUE_PATH = 19;
const ST_QUERY = 20;
const ST_FRAGMENT = 21;

// The standard's basic URL parser. Parses input into url; base is the base URL (null when absent);
// override other than 0 is for property setters: start from that state and only change that part of url.
// Returns false on failure (a failed set leaves it unchanged).
function basicParse(input: string, base: UrlRecord | null, url: UrlRecord, override: number): boolean {
  const all = codePoints(input);
  // Not a set: strip leading/trailing control characters and spaces; always strip inner tabs and line breaks
  let start = 0;
  let end = all.length;
  if (override === 0) {
    while (start < end && all[start] <= 0x20) start++;
    while (end > start && all[end - 1] <= 0x20) end--;
  }
  const cps: number[] = [];
  for (let i = start; i < end; i++) {
    const c = all[i];
    if (c !== 9 && c !== 10 && c !== 13) cps.push(c);
  }
  const len = cps.length;
  let state = override === 0 ? ST_SCHEME_START : override;
  let buffer = "";
  let atSignSeen = false;
  let insideBrackets = false;
  let passwordTokenSeen = false;
  let p = 0;
  for (;;) {
    const c = p < len ? cps[p] : -1;
    const special = isSpecialScheme(url.scheme);
    if (state === ST_SCHEME_START) {
      if (c !== -1 && isAlpha(c)) {
        buffer += String.fromCodePoint(c >= 65 && c <= 90 ? c + 32 : c);
        state = ST_SCHEME;
      } else if (override === 0) {
        state = ST_NO_SCHEME;
        p--;
      } else {
        return false;
      }
    } else if (state === ST_SCHEME) {
      if (c !== -1 && (isAlpha(c) || isDigit(c) || c === 43 || c === 45 || c === 46)) {
        buffer += String.fromCodePoint(c >= 65 && c <= 90 ? c + 32 : c);
      } else if (c === 58) {
        if (override !== 0) {
          if (special !== isSpecialScheme(buffer)) return true;
          if ((url.username !== "" || url.password !== "" || url.port !== -1) && buffer === "file") return true;
          if (url.scheme === "file" && url.host === "") return true;
        }
        url.scheme = buffer;
        if (override !== 0) {
          if (url.port === defaultPort(url.scheme)) url.port = -1;
          return true;
        }
        buffer = "";
        if (url.scheme === "file") {
          state = ST_FILE;
        } else if (isSpecialScheme(url.scheme) && base !== null && base.scheme === url.scheme) {
          state = ST_SPECIAL_RELATIVE_OR_AUTHORITY;
        } else if (isSpecialScheme(url.scheme)) {
          state = ST_SPECIAL_AUTHORITY_SLASHES;
        } else if (p + 1 < len && cps[p + 1] === 47) {
          state = ST_PATH_OR_AUTHORITY;
          p++;
        } else {
          url.opaque = true;
          url.opaquePath = "";
          state = ST_OPAQUE_PATH;
        }
      } else if (override === 0) {
        buffer = "";
        state = ST_NO_SCHEME;
        p = -1;
      } else {
        return false;
      }
    } else if (state === ST_NO_SCHEME) {
      if (base === null || (base.opaque && c !== 35)) return false;
      if (base.opaque && c === 35) {
        url.scheme = base.scheme;
        url.opaque = true;
        url.opaquePath = base.opaquePath;
        url.query = base.query;
        url.fragment = "";
        state = ST_FRAGMENT;
      } else if (base.scheme !== "file") {
        state = ST_RELATIVE;
        p--;
      } else {
        state = ST_FILE;
        p--;
      }
    } else if (state === ST_SPECIAL_RELATIVE_OR_AUTHORITY) {
      if (c === 47 && p + 1 < len && cps[p + 1] === 47) {
        state = ST_SPECIAL_AUTHORITY_IGNORE_SLASHES;
        p++;
      } else {
        state = ST_RELATIVE;
        p--;
      }
    } else if (state === ST_PATH_OR_AUTHORITY) {
      if (c === 47) {
        state = ST_AUTHORITY;
      } else {
        state = ST_PATH;
        p--;
      }
    } else if (state === ST_RELATIVE) {
      if (base === null) return false;
      url.scheme = base.scheme;
      const sp = isSpecialScheme(url.scheme);
      if (c === 47) {
        state = ST_RELATIVE_SLASH;
      } else if (sp && c === 92) {
        state = ST_RELATIVE_SLASH;
      } else {
        url.username = base.username;
        url.password = base.password;
        url.host = base.host;
        url.port = base.port;
        url.path = copyPath(base.path);
        url.query = base.query;
        if (c === 63) {
          url.query = "";
          state = ST_QUERY;
        } else if (c === 35) {
          url.fragment = "";
          state = ST_FRAGMENT;
        } else if (c !== -1) {
          url.query = null;
          shortenPath(url);
          state = ST_PATH;
          p--;
        }
      }
    } else if (state === ST_RELATIVE_SLASH) {
      if (special && (c === 47 || c === 92)) {
        state = ST_SPECIAL_AUTHORITY_IGNORE_SLASHES;
      } else if (c === 47) {
        state = ST_AUTHORITY;
      } else {
        if (base === null) return false;
        url.username = base.username;
        url.password = base.password;
        url.host = base.host;
        url.port = base.port;
        state = ST_PATH;
        p--;
      }
    } else if (state === ST_SPECIAL_AUTHORITY_SLASHES) {
      if (c === 47 && p + 1 < len && cps[p + 1] === 47) {
        state = ST_SPECIAL_AUTHORITY_IGNORE_SLASHES;
        p++;
      } else {
        state = ST_SPECIAL_AUTHORITY_IGNORE_SLASHES;
        p--;
      }
    } else if (state === ST_SPECIAL_AUTHORITY_IGNORE_SLASHES) {
      if (c !== 47 && c !== 92) {
        state = ST_AUTHORITY;
        p--;
      }
    } else if (state === ST_AUTHORITY) {
      if (c === 64) {
        if (atSignSeen) buffer = "%40" + buffer;
        atSignSeen = true;
        for (const cp of codePoints(buffer)) {
          if (cp === 58 && !passwordTokenSeen) {
            passwordTokenSeen = true;
            continue;
          }
          const enc = encodeCodePoint(cp, SET_USERINFO);
          if (passwordTokenSeen) url.password += enc;
          else url.username += enc;
        }
        buffer = "";
      } else if (c === -1 || c === 47 || c === 63 || c === 35 || (special && c === 92)) {
        if (atSignSeen && buffer === "") return false;
        p -= codePoints(buffer).length + 1;
        buffer = "";
        state = ST_HOST;
      } else {
        buffer += String.fromCodePoint(c);
      }
    } else if (state === ST_HOST || state === ST_HOSTNAME) {
      if (override !== 0 && url.scheme === "file") {
        p--;
        state = ST_FILE_HOST;
      } else if (c === 58 && !insideBrackets) {
        if (buffer === "") return false;
        if (override === ST_HOSTNAME) return false;
        const host = parseHost(buffer, !special);
        if (host === null) return false;
        url.host = host;
        buffer = "";
        state = ST_PORT;
      } else if (c === -1 || c === 47 || c === 63 || c === 35 || (special && c === 92)) {
        p--;
        if (special && buffer === "") return false;
        if (override !== 0 && buffer === "" && (url.username !== "" || url.password !== "" || url.port !== -1)) return false;
        const host = parseHost(buffer, !special);
        if (host === null) return false;
        url.host = host;
        buffer = "";
        state = ST_PATH_START;
        if (override !== 0) return true;
      } else {
        if (c === 91) insideBrackets = true;
        if (c === 93) insideBrackets = false;
        buffer += String.fromCodePoint(c);
      }
    } else if (state === ST_PORT) {
      if (c !== -1 && isDigit(c)) {
        buffer += String.fromCodePoint(c);
      } else if (c === -1 || c === 47 || c === 63 || c === 35 || (special && c === 92) || override !== 0) {
        if (buffer !== "") {
          let port = 0;
          for (let i = 0; i < buffer.length; i++) {
            port = port * 10 + (buffer.charCodeAt(i) - 48);
            if (port > 65535) return false;
          }
          url.port = port === defaultPort(url.scheme) ? -1 : port;
          buffer = "";
          if (override !== 0) return true;
        }
        if (override !== 0) return false;
        state = ST_PATH_START;
        p--;
      } else {
        return false;
      }
    } else if (state === ST_FILE) {
      url.scheme = "file";
      url.host = "";
      if (c === 47 || c === 92) {
        state = ST_FILE_SLASH;
      } else if (base !== null && base.scheme === "file") {
        url.host = base.host;
        url.path = copyPath(base.path);
        url.query = base.query;
        if (c === 63) {
          url.query = "";
          state = ST_QUERY;
        } else if (c === 35) {
          url.fragment = "";
          state = ST_FRAGMENT;
        } else if (c !== -1) {
          url.query = null;
          if (!startsWithDrive(cps, p)) {
            shortenPath(url);
          } else {
            url.path = [];
          }
          state = ST_PATH;
          p--;
        }
      } else {
        state = ST_PATH;
        p--;
      }
    } else if (state === ST_FILE_SLASH) {
      if (c === 47 || c === 92) {
        state = ST_FILE_HOST;
      } else {
        if (base !== null && base.scheme === "file") {
          url.host = base.host;
          if (!startsWithDrive(cps, p) && base.path.length > 0 && isNormalizedDrive(base.path[0])) url.path.push(base.path[0]);
        }
        state = ST_PATH;
        p--;
      }
    } else if (state === ST_FILE_HOST) {
      if (c === -1 || c === 47 || c === 92 || c === 63 || c === 35) {
        p--;
        if (override === 0 && buffer.length === 2 && isDriveLetter(buffer.charCodeAt(0), buffer.charCodeAt(1))) {
          state = ST_PATH;
        } else if (buffer === "") {
          url.host = "";
          if (override !== 0) return true;
          state = ST_PATH_START;
        } else {
          let host = parseHost(buffer, !special);
          if (host === null) return false;
          if (host === "localhost") host = "";
          url.host = host;
          if (override !== 0) return true;
          buffer = "";
          state = ST_PATH_START;
        }
      } else {
        buffer += String.fromCodePoint(c);
      }
    } else if (state === ST_PATH_START) {
      if (special) {
        state = ST_PATH;
        if (c !== 47 && c !== 92) p--;
      } else if (override === 0 && c === 63) {
        url.query = "";
        state = ST_QUERY;
      } else if (override === 0 && c === 35) {
        url.fragment = "";
        state = ST_FRAGMENT;
      } else if (c !== -1) {
        state = ST_PATH;
        if (c !== 47) p--;
      } else if (override !== 0 && url.host === null) {
        url.path.push("");
      }
    } else if (state === ST_PATH) {
      const slash = c === 47 || (special && c === 92);
      if (c === -1 || slash || (override === 0 && (c === 63 || c === 35))) {
        if (isDoubleDot(buffer)) {
          shortenPath(url);
          if (!slash) url.path.push("");
        } else if (isSingleDot(buffer) && !slash) {
          url.path.push("");
        } else if (!isSingleDot(buffer)) {
          if (url.scheme === "file" && url.path.length === 0 && buffer.length === 2 && isDriveLetter(buffer.charCodeAt(0), buffer.charCodeAt(1))) {
            buffer = buffer.charAt(0) + ":";
          }
          url.path.push(buffer);
        }
        buffer = "";
        if (c === 63) {
          url.query = "";
          state = ST_QUERY;
        }
        if (c === 35) {
          url.fragment = "";
          state = ST_FRAGMENT;
        }
      } else {
        buffer += encodeCodePoint(c, SET_PATH);
      }
    } else if (state === ST_OPAQUE_PATH) {
      if (c === 63) {
        url.query = "";
        state = ST_QUERY;
      } else if (c === 35) {
        url.fragment = "";
        state = ST_FRAGMENT;
      } else if (c === 32) {
        // A space immediately before ? or # is written as %20 (otherwise it would be lost on re-parse), other spaces stay as-is
        const next = p + 1 < len ? cps[p + 1] : -1;
        if (next === 63 || next === 35) url.opaquePath += "%20";
        else url.opaquePath += " ";
      } else if (c !== -1) {
        url.opaquePath += encodeCodePoint(c, SET_C0);
      }
    } else if (state === ST_QUERY) {
      if ((override === 0 && c === 35) || c === -1) {
        const set = special ? SET_SPECIAL_QUERY : SET_QUERY;
        url.query = (url.query ?? "") + encodeString(buffer, set);
        buffer = "";
        if (c === 35) {
          url.fragment = "";
          state = ST_FRAGMENT;
        }
      } else {
        buffer += String.fromCodePoint(c);
      }
    } else if (state === ST_FRAGMENT) {
      if (c !== -1) url.fragment = (url.fragment ?? "") + encodeCodePoint(c, SET_FRAGMENT);
    }
    if (p >= len) break;
    p++;
  }
  return true;
}

// Write a record as a string (the standard's URL serializer).
function serializeUrl(url: UrlRecord, withFragment: boolean): string {
  let out = url.scheme + ":";
  const host = url.host;
  if (host !== null) {
    out += "//";
    if (url.username !== "" || url.password !== "") {
      out += url.username;
      if (url.password !== "") out += ":" + url.password;
      out += "@";
    }
    out += host;
    if (url.port !== -1) out += ":" + String(url.port);
  }
  if (host === null && !url.opaque && url.path.length > 1 && url.path[0] === "") out += "/.";
  out += serializePath(url);
  const query = url.query;
  if (query !== null) out += "?" + query;
  const fragment = url.fragment;
  if (withFragment && fragment !== null) out += "#" + fragment;
  return out;
}

function serializePath(url: UrlRecord): string {
  if (url.opaque) return url.opaquePath;
  let out = "";
  for (const seg of url.path) out += "/" + seg;
  return out;
}

// Parse a URL (optionally with a base). Returns null on failure.
function parseUrl(input: string, base: UrlRecord | null): UrlRecord | null {
  const url = new UrlRecord();
  if (!basicParse(input, base, url, 0)) return null;
  return url;
}

// A TypeError with a code that Node itself throws (its string form is "TypeError [code]: message").
export class NodeTypeError extends TypeError {
  code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
  toString(): string {
    return "TypeError [" + this.code + "]: " + this.message;
  }
}

// Thrown when new URL(...) fails to parse: a TypeError with message "Invalid URL", code "ERR_INVALID_URL", carrying input (and base).
class InvalidUrlError extends TypeError {
  code: string = "ERR_INVALID_URL";
  input: string;
  base: string | undefined;
  constructor(input: string, base: string | undefined) {
    super("Invalid URL");
    this.input = input;
    this.base = base;
  }
}

// ---------- URL ----------

export class URL {
  #url: UrlRecord;
  #params: URLSearchParams | null = null;

  constructor(input: string | URL, base?: string | URL) {
    const text = typeof input === "string" ? input : String(input);   // (a URL: its href; undefined: "undefined")
    let baseRecord: UrlRecord | null = null;
    let baseText: string | undefined = undefined;
    if (base !== undefined) {
      baseText = typeof base === "string" ? base : String(base);
      baseRecord = parseUrl(baseText, null);
      if (baseRecord === null) throw new InvalidUrlError(text, baseText);
    }
    const parsed = parseUrl(text, baseRecord);
    if (parsed === null) throw new InvalidUrlError(text, baseText);
    this.#url = parsed;
  }

  // Whether it can be parsed (without throwing).
  static canParse(input: string | URL, base?: string | URL): boolean {
    const text = typeof input === "string" ? input : String(input);
    let baseRecord: UrlRecord | null = null;
    if (base !== undefined) {
      baseRecord = parseUrl(typeof base === "string" ? base : String(base), null);
      if (baseRecord === null) return false;
    }
    return parseUrl(text, baseRecord) !== null;
  }

  // Parse; returns null instead of throwing on failure.
  static parse(input: string | URL, base?: string | URL): URL | null {
    if (!URL.canParse(input, base)) return null;
    return new URL(input, base);
  }

  get href(): string {
    return serializeUrl(this.#url, true);
  }

  set href(value: string) {
    const parsed = parseUrl(value, null);
    if (parsed === null) throw new NodeTypeError("ERR_INVALID_URL", "Invalid URL");
    this.#url = parsed;
    const params = this.#params;
    if (params !== null) params.__reset(parsed.query ?? "");
  }

  get origin(): string {
    const url = this.#url;
    const s = url.scheme;
    if (s === "http" || s === "https" || s === "ws" || s === "wss" || s === "ftp") {
      let out = s + "://" + (url.host ?? "");
      if (url.port !== -1) out += ":" + String(url.port);
      return out;
    }
    if (s === "blob") {
      // blob: is followed by another URL: if it is http / https, use its origin
      const inner = parseUrl(serializePath(url), null);
      if (inner !== null && (inner.scheme === "http" || inner.scheme === "https")) {
        let out = inner.scheme + "://" + (inner.host ?? "");
        if (inner.port !== -1) out += ":" + String(inner.port);
        return out;
      }
    }
    return "null";
  }

  get protocol(): string {
    return this.#url.scheme + ":";
  }

  set protocol(value: string) {
    basicParse(value + ":", null, this.#url, ST_SCHEME_START);
  }

  get username(): string {
    return this.#url.username;
  }

  set username(value: string) {
    const url = this.#url;
    if (url.host === null || url.host === "" || url.scheme === "file") return;
    url.username = encodeString(value, SET_USERINFO);
  }

  get password(): string {
    return this.#url.password;
  }

  set password(value: string) {
    const url = this.#url;
    if (url.host === null || url.host === "" || url.scheme === "file") return;
    url.password = encodeString(value, SET_USERINFO);
  }

  get host(): string {
    const url = this.#url;
    const host = url.host;
    if (host === null) return "";
    if (url.port === -1) return host;
    return host + ":" + String(url.port);
  }

  set host(value: string) {
    if (this.#url.opaque) return;
    basicParse(value, null, this.#url, ST_HOST);
  }

  get hostname(): string {
    return this.#url.host ?? "";
  }

  set hostname(value: string) {
    if (this.#url.opaque) return;
    basicParse(value, null, this.#url, ST_HOSTNAME);
  }

  get port(): string {
    const port = this.#url.port;
    return port === -1 ? "" : String(port);
  }

  set port(value: string) {
    const url = this.#url;
    if (url.host === null || url.host === "" || url.scheme === "file") return;
    if (value === "") {
      url.port = -1;
      return;
    }
    basicParse(value, null, url, ST_PORT);
  }

  get pathname(): string {
    return serializePath(this.#url);
  }

  set pathname(value: string) {
    const url = this.#url;
    if (url.opaque) return;
    url.path = [];
    basicParse(value, null, url, ST_PATH_START);
  }

  get search(): string {
    const query = this.#url.query;
    if (query === null || query === "") return "";
    return "?" + query;
  }

  set search(value: string) {
    const url = this.#url;
    const params = this.#params;
    if (value === "") {
      url.query = null;
      if (params !== null) params.__reset("");
      return;
    }
    const input = value.startsWith("?") ? value.slice(1) : value;
    url.query = "";
    basicParse(input, null, url, ST_QUERY);
    if (params !== null) params.__reset(input);
  }

  get searchParams(): URLSearchParams {
    const existing = this.#params;
    if (existing !== null) return existing;
    const params = new URLSearchParams();
    params.__reset(this.#url.query ?? "");
    params.__attach(this);
    this.#params = params;
    return params;
  }

  get hash(): string {
    const fragment = this.#url.fragment;
    if (fragment === null || fragment === "") return "";
    return "#" + fragment;
  }

  set hash(value: string) {
    const url = this.#url;
    if (value === "") {
      url.fragment = null;
      return;
    }
    const input = value.startsWith("#") ? value.slice(1) : value;
    url.fragment = "";
    basicParse(input, null, url, ST_FRAGMENT);
  }

  toString(): string {
    return serializeUrl(this.#url, true);
  }

  toJSON(): string {
    return serializeUrl(this.#url, true);
  }

  // Write the query back after searchParams changes (an empty query means no query). Only for URLSearchParams.
  __setQuery(query: string): void {
    this.#url.query = query === "" ? null : query;
  }
}

// ---------- URLSearchParams ----------

// application/x-www-form-urlencoded parsing: split on &, split each item at the first = into name and value, + is a space, then decode percent-escapes.
function parseForm(input: string): string[][] {
  const out: string[][] = [];
  if (input === "") return out;
  for (const part of input.split("&")) {
    if (part === "") continue;
    const eq = part.indexOf("=");
    const name = eq < 0 ? part : part.slice(0, eq);
    const value = eq < 0 ? "" : part.slice(eq + 1);
    out.push([formDecode(name), formDecode(value)]);
  }
  return out;
}

function formDecode(s: string): string {
  const bytes = utf8Bytes(s);
  for (let i = 0; i < bytes.length; i++) if (bytes[i] === 43) bytes[i] = 32;
  return utf8Decode(percentDecode(bytes), false) ?? "";
}

// Encoding when writing out: space is +, letters, digits and * - . _ stay as-is, everything else becomes %XX from its UTF-8 bytes.
function formEncode(s: string): string {
  let out = "";
  for (const cp of codePoints(s)) {
    if (cp === 32) out += "+";
    else out += encodeCodePoint(cp, SET_FORM);
  }
  return out;
}

// Compare two strings by UTF-16 code units: returns true when a comes after b.
function codeUnitsAfter(a: string, b: string): boolean {
  const n = a.length < b.length ? a.length : b.length;
  for (let i = 0; i < n; i++) {
    const x = a.charCodeAt(i);
    const y = b.charCodeAt(i);
    if (x !== y) return x > y;
  }
  return a.length > b.length;
}

export class URLSearchParams {
  #list: string[][] = [];
  #url: URL | null = null;

  // new URLSearchParams(): a query string, another URLSearchParams, an iterable of [name, value] pairs, or a record
  constructor(init?: unknown) {
    if (init === undefined || init === null) return;
    if (init instanceof URLSearchParams) {
      for (const pair of init.#list) this.#list.push([pair[0], pair[1]]);
      return;
    }
    if (typeof init === "object" || typeof init === "function") {
      const it = (init as any)[Symbol.iterator];
      if (it !== undefined && it !== null) {
        if (typeof it !== "function") throw new NodeTypeError("ERR_ARG_NOT_ITERABLE", "Query pairs must be iterable");
        for (const pair of init as Iterable<unknown>) {
          if ((typeof pair !== "object" && typeof pair !== "function") || pair === null || typeof (pair as any)[Symbol.iterator] !== "function") {
            throw new NodeTypeError("ERR_INVALID_TUPLE", "Each query pair must be an iterable [name, value] tuple");
          }
          const kv = Array.from(pair as Iterable<unknown>);
          if (kv.length !== 2) throw new NodeTypeError("ERR_INVALID_TUPLE", "Each query pair must be an iterable [name, value] tuple");
          this.#list.push([toWellFormed(String(kv[0])), toWellFormed(String(kv[1]))]);
        }
        return;
      }
      const rec = init as Record<string, unknown>;
      for (const key of Object.keys(rec)) this.#list.push([toWellFormed(key), toWellFormed(String(rec[key]))]);
      return;
    }
    const text = String(init);
    this.#list = parseForm(text.startsWith("?") ? text.slice(1) : text);
  }

  get size(): number {
    return this.#list.length;
  }

  append(name: string, value: string): void {
    this.#list.push([toWellFormed(name), toWellFormed(value)]);
    this.#update();
  }

  delete(name: string, value?: string): void {
    const key = toWellFormed(name);
    const kept: string[][] = [];
    if (value === undefined) {
      for (const pair of this.#list) if (pair[0] !== key) kept.push(pair);
    } else {
      const v = toWellFormed(value);
      for (const pair of this.#list) if (pair[0] !== key || pair[1] !== v) kept.push(pair);
    }
    this.#list = kept;
    this.#update();
  }

  get(name: string): string | null {
    const key = toWellFormed(name);
    for (const pair of this.#list) if (pair[0] === key) return pair[1];
    return null;
  }

  getAll(name: string): string[] {
    const key = toWellFormed(name);
    const out: string[] = [];
    for (const pair of this.#list) if (pair[0] === key) out.push(pair[1]);
    return out;
  }

  has(name: string, value?: string): boolean {
    const key = toWellFormed(name);
    if (value === undefined) {
      for (const pair of this.#list) if (pair[0] === key) return true;
      return false;
    }
    const v = toWellFormed(value);
    for (const pair of this.#list) if (pair[0] === key && pair[1] === v) return true;
    return false;
  }

  // Change the first occurrence of the name to this value and delete the rest; append at the end if absent.
  set(name: string, value: string): void {
    const key = toWellFormed(name);
    const v = toWellFormed(value);
    const kept: string[][] = [];
    let found = false;
    for (const pair of this.#list) {
      if (pair[0] !== key) {
        kept.push(pair);
      } else if (!found) {
        found = true;
        kept.push([key, v]);
      }
    }
    if (!found) kept.push([key, v]);
    this.#list = kept;
    this.#update();
  }

  // Sort by name in UTF-16 code-unit order, keeping the original order among same names.
  sort(): void {
    const list = this.#list;
    for (let i = 1; i < list.length; i++) {
      const item = list[i];
      let j = i - 1;
      while (j >= 0 && codeUnitsAfter(list[j][0], item[0])) {
        list[j + 1] = list[j];
        j--;
      }
      list[j + 1] = item;
    }
    this.#update();
  }

  forEach(callback: (value: string, key: string, parent: URLSearchParams) => void, thisArg?: unknown): void {
    if (typeof callback !== "function") throw new NodeTypeError("ERR_INVALID_ARG_TYPE", 'The "callback" argument must be of type function. Received ' + (callback === undefined ? "undefined" : typeof callback));
    // The callback can add or remove: re-read the current list each round
    for (let i = 0; i < this.#list.length; i++) {
      const pair = this.#list[i];
      callback.call(thisArg, pair[1], pair[0], this);
    }
  }

  // iterators advance by "the current i-th item" like Node when the list changes during iteration
  // (generator functions outside the class, reading the list through a closure: v2 has no generator methods yet)
  keys(): IterableIterator<string> {
    return spKeys(() => this.#list);
  }

  values(): IterableIterator<string> {
    return spValues(() => this.#list);
  }

  entries(): IterableIterator<[string, string]> {
    return spEntries(() => this.#list);
  }

  [Symbol.iterator](): IterableIterator<[string, string]> {
    return this.entries();
  }

  toString(): string {
    let out = "";
    for (let i = 0; i < this.#list.length; i++) {
      if (i > 0) out += "&";
      out += formEncode(this.#list[i][0]) + "=" + formEncode(this.#list[i][1]);
    }
    return out;
  }

  // Replace the whole list with the parsed query (when URL's search / href changed). Only for URL.
  __reset(query: string): void {
    this.#list = parseForm(query);
  }

  // Record which URL's searchParams this is. Only for URL.
  __attach(url: URL): void {
    this.#url = url;
  }

  // After changing itself, write the result back into the owning URL's query.
  #update(): void {
    const url = this.#url;
    if (url !== null) url.__setQuery(this.toString());
  }
}

// URLSearchParams iterators: each step reads the current list (Node's "i-th item" semantics when it changes)
function* spKeys(list: () => string[][]): IterableIterator<string> {
  for (let i = 0; i < list().length; i++) yield list()[i][0];
}
function* spValues(list: () => string[][]): IterableIterator<string> {
  for (let i = 0; i < list().length; i++) yield list()[i][1];
}
function* spEntries(list: () => string[][]): IterableIterator<[string, string]> {
  for (let i = 0; i < list().length; i++) yield [list()[i][0], list()[i][1]];
}
