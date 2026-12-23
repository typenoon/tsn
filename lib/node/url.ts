// Node's url module for v2: URL / URLSearchParams (internal/url.ts, also the globals), fileURLToPath, pathToFileURL,
// urlToHttpOptions, and the legacy API of Node's lib/url.js: the Url class with url.parse / url.resolve /
// url.resolveObject / url.format (both the WHATWG URL form and the legacy UrlObject / string ones). POSIX paths only;
// percent-escapes are encoded and decoded as UTF-8 bytes (same as Node).
// Ported from v1's lib/node/url.ts: fileURLToPath takes a string or a URL again (v1 split it in two).
import { URL, URLSearchParams, parseDomain } from "./internal/url.ts";
import { pathFromFileURL, decodeComponent } from "./internal/file_url.ts";
import { invalidArgType, codedTypeError, describeReceived } from "./internal/errors.ts";
import { validateString } from "./internal/validators.ts";
import { defineGlobal } from "./internal/globals.ts";
import { parse as querystringParse, stringify as querystringStringify } from "./querystring.ts";

export { URL, URLSearchParams };

export function domainToASCII(domain: string): string {
  if (arguments.length === 0) throw codedTypeError("ERR_MISSING_ARGS", 'The "domain" argument must be specified');
  return parseDomain(`${domain}`, false);
}

export function domainToUnicode(domain: string): string {
  if (arguments.length === 0) throw codedTypeError("ERR_MISSING_ARGS", 'The "domain" argument must be specified');
  return parseDomain(`${domain}`, true);
}

// the globals this module implements (nodelib::GLOBALS) on the global object
defineGlobal("URL", URL);
defineGlobal("URLSearchParams", URLSearchParams);

declare function __tsn2_cwd(): string | undefined;

const HEX = "0123456789ABCDEF";

const CHAR_SLASH = 47; // "/"
const CHAR_SPACE = 32;
const CHAR_TAB = 9;
const CHAR_LINE_FEED = 10;
const CHAR_CARRIAGE_RETURN = 13;
const CHAR_NO_BREAK_SPACE = 160;
const CHAR_ZERO_WIDTH_NOBREAK_SPACE = 65279;
const CHAR_DOUBLE_QUOTE = 34;
const CHAR_HASH = 35;
const CHAR_PERCENT = 37;
const CHAR_SINGLE_QUOTE = 39;
const CHAR_FORWARD_SLASH = 47;
const CHAR_SEMICOLON = 59;
const CHAR_LEFT_ANGLE_BRACKET = 60;
const CHAR_RIGHT_ANGLE_BRACKET = 62;
const CHAR_QUESTION_MARK = 63;
const CHAR_COLON = 58;
const CHAR_AT = 64;
const CHAR_LEFT_SQUARE_BRACKET = 91;
const CHAR_BACKWARD_SLASH = 92;
const CHAR_RIGHT_SQUARE_BRACKET = 93;
const CHAR_CIRCUMFLEX_ACCENT = 94;
const CHAR_GRAVE_ACCENT = 96;
const CHAR_LEFT_CURLY_BRACKET = 123;
const CHAR_VERTICAL_LINE = 124;
const CHAR_RIGHT_CURLY_BRACKET = 125;

// ---- encoding: path → file:// URL ----

// Whether this byte should be written as %XX. Node's URL escapes these characters when writing the pathname.
function needsEscape(code: number): boolean {
  if (code <= 32) return true; // control characters and space
  if (code >= 127) return true; // non-ASCII (each byte of UTF-8) and DEL
  if (code === 34 || code === 35 || code === 37) return true; // " # %
  if (code === 60 || code === 62 || code === 63) return true; // < > ?
  if (code === 91 || code === 92 || code === 93 || code === 94) return true; // [ \ ] ^
  if (code === 96) return true; // `
  if (code >= 123 && code <= 126) return true; // { | } ~
  return false;
}

// Write one byte as %XX (uppercase hexadecimal).
function escapeByte(code: number): string {
  const hi = Math.floor(code / 16);
  const lo = code % 16;
  return "%" + HEX.charAt(hi) + HEX.charAt(lo);
}

// Walk the path by code point: ASCII characters that need escaping are written as %XX, the rest of ASCII is copied as-is;
// non-ASCII characters are first encoded to UTF-8, and each byte is written as %XX (a string's charCodeAt gives UTF-16 code units, not bytes, so we encode it ourselves).
function encodePath(path: string): string {
  let out = "";
  for (const ch of path) {
    let cp = ch.codePointAt(0) ?? 0;
    if (cp < 128) {
      out += needsEscape(cp) ? escapeByte(cp) : ch;
      continue;
    }
    if (cp >= 0xd800 && cp <= 0xdfff) cp = 0xfffd; // a lone surrogate code unit can't be written as UTF-8: write it as the replacement character like Node
    if (cp < 0x800) {
      out += escapeByte(0xc0 + Math.floor(cp / 64)) + escapeByte(0x80 + (cp % 64));
    } else if (cp < 0x10000) {
      out += escapeByte(0xe0 + Math.floor(cp / 4096)) + escapeByte(0x80 + (Math.floor(cp / 64) % 64)) + escapeByte(0x80 + (cp % 64));
    } else {
      out += escapeByte(0xf0 + Math.floor(cp / 262144)) + escapeByte(0x80 + (Math.floor(cp / 4096) % 64)) + escapeByte(0x80 + (Math.floor(cp / 64) % 64)) + escapeByte(0x80 + (cp % 64));
    }
  }
  return out;
}

// Turn the path into an absolute path, resolving . and .. (same as what path.resolve does with a single argument).
// It doesn't use lib/node/path.ts here; it has its own copy (back when string positions were counted in bytes, the one over there would slice incorrectly; now positions are counted in UTF-16 code units, so either works).
function toAbsolute(path: string): string {
  let full = path;
  if (full.length === 0 || full.charCodeAt(0) !== CHAR_SLASH) full = (__tsn2_cwd() ?? "") + "/" + full;
  const parts = full.split("/");
  const out: string[] = [];
  for (const part of parts) {
    if (part === "" || part === ".") continue;
    if (part === "..") {
      if (out.length > 0) out.pop();
      continue;
    }
    out.push(part);
  }
  return "/" + out.join("/");
}

// Like pathToFileURL: first make the path absolute, then encode it.
export function pathToFileURL(filepath: string, options?: { windows?: boolean }): URL {
  if (typeof filepath !== "string") throw invalidArgType("path", "string", filepath);
  if (options !== undefined && options.windows === true) throw new Error("v2: pathToFileURL with windows: true not supported yet");
  let resolved = toAbsolute(filepath);
  // When the original path ends with a slash, the URL must also end with a slash (path.resolve would strip that slash)
  if (filepath.endsWith("/") && !resolved.endsWith("/")) resolved += "/";
  return new URL("file://" + encodePath(resolved));
}

// ---- decoding: file:// URL → path ----

// file: URL (string or URL object) → POSIX path. The error cases match Node: not the file scheme, a host, an escaped slash
// in the path are TypeErrors with a code; percent-escapes that do not decode are a URIError.
export function fileURLToPath(path: string | URL, options?: { windows?: boolean }): string {
  if (options !== undefined && options.windows === true) throw new Error("v2: fileURLToPath with windows: true not supported yet");
  let url: URL;
  if (typeof path === "string") url = new URL(path);
  else if (path instanceof URL) url = path;
  else throw invalidArgType("path", "string or an instance of URL", path);
  return pathFromFileURL(url);
}

// Taking a URL apart for http.request / https.request (Node's lib/internal/url.js urlToHttpOptions)
export function urlToHttpOptions(url: URL): { [k: string]: unknown } {
  if (url === null || typeof url !== "object") throw invalidArgType("url", "object", url);
  const host = url.hostname;
  const out: { [k: string]: unknown } = {
    protocol: url.protocol,
    hostname: host.startsWith("[") && host.endsWith("]") ? host.slice(1, host.length - 1) : host,
    hash: url.hash,
    search: url.search,
    pathname: url.pathname,
    path: `${url.pathname || ""}${url.search || ""}`,
    href: url.href,
  };
  if (url.port !== "") out.port = Number(url.port);
  if (url.username || url.password) out.auth = `${decodeComponent(url.username)}:${decodeComponent(url.password)}`;
  return out;
}

// ---- url.format(urlObject[, options]) ----
// Node's urlFormat: a string is parsed (url.parse) and written back out through the legacy formatter; a WHATWG URL goes
// through the binding's format (its href without the parts the options drop); anything else is a legacy UrlObject, whose
// fields are read dynamically (a plain object works, as in Node).
declare function __tsn2_unsupported(what: string): never;
export function format(urlObject: unknown, options?: unknown): string {
  if (typeof urlObject === "string") return formatUrlObject(parse(urlObject));
  if (urlObject === null || typeof urlObject !== "object") {
    throw codedTypeError("ERR_INVALID_ARG_TYPE",
      'The "urlObject" argument must be one of type object or string. ' + describeReceived(urlObject));
  }
  if (urlObject instanceof URL) {
    let fragment = true, unicode = false, search = true, auth = true;
    if (options !== undefined && options !== null) {
      if (typeof options !== "object") throw invalidArgType("options", "object", options);
      const o = options as { fragment?: unknown; unicode?: unknown; search?: unknown; auth?: unknown };
      if (o.fragment !== undefined && o.fragment !== null) fragment = Boolean(o.fragment);
      if (o.unicode !== undefined && o.unicode !== null) unicode = Boolean(o.unicode);
      if (o.search !== undefined && o.search !== null) search = Boolean(o.search);
      if (o.auth !== undefined && o.auth !== null) auth = Boolean(o.auth);
    }
    const u = new URL(urlObject.href);
    if (!fragment) u.hash = "";
    if (!search) u.search = "";
    if (!auth) {
      u.username = "";
      u.password = "";
    }
    if (unicode && u.hostname.indexOf("xn--") !== -1) __tsn2_unsupported("url.format with unicode: true of a punycode host");
    return u.href;
  }
  return formatUrlObject(urlObject);
}

// ---- the legacy URL API (Node's lib/url.js: Url, url.parse, url.resolve, url.resolveObject) ----
// Ported function by function from Node 24's lib/url.js; the field names, the null defaults and the dynamic reading of a
// UrlObject are Node's, so `url.format({protocol: 'http', host: 'h', pathname: '/'})` works the same way.
//
// Not done (says `v2: ... not supported yet` and stops, never a result that differs from Node):
// - a hostname with non-ASCII characters: Node runs it through IDNA (toASCII) and writes it as an xn-- label. This needs
//   Unicode's IDNA mapping tables, the same gap internal/url.ts has.
// - the DEP0169 (`url.parse()` is not standardized) and DEP0170 (an invalid port) deprecation warnings are not printed
//   (as the DEP0123 warning of internal/tls.ts is not): Node's own default warning output carries its pid, so a program
//   that prints them cannot match Node byte for byte either.

declare function __tsn2_null_object(): { [key: string]: unknown };

const protocolPattern = /^[a-z0-9.+-]+:/i;
const portPattern = /:[0-9]*$/;
const hostPattern = /^\/\/[^@/]+@[^@/]+/;
const hostnameMaxLen = 255;

// RFC 3986 / 1808 / 2396: the protocols that never have a hostname, and the ones that always contain a "//" bit.
const unsafeProtocol = ["javascript", "javascript:"];
const hostlessProtocol = ["javascript", "javascript:"];
const slashedProtocol = ["http", "http:", "https", "https:", "ftp", "ftp:", "gopher", "gopher:", "file", "file:", "ws", "ws:", "wss", "wss:"];

function inSet(set: string[], value: string | null | undefined): boolean {
  if (value === null || value === undefined) return false;
  return set.indexOf(value) !== -1;
}

// Node's Url: a plain record of the parts of an url.parse()ed URL (the WHATWG URL class next to it is a different API).
export class Url {
  protocol: string | null = null;
  slashes: boolean | null = null;
  auth: string | null = null;
  host: string | null = null;
  port: string | null = null;
  hostname: string | null = null;
  hash: string | null = null;
  search: string | null = null;
  query: string | { [key: string]: unknown } | null = null;
  pathname: string | null = null;
  path: string | null = null;
  href: string | null = null;

  // Url.prototype.parse: url.parse()'s worker. `this` is read and written dynamically (a UrlObject may be a plain object
  // on the way through url.format / url.resolveObject, as in Node).
  parse(url: string, parseQueryString?: boolean, slashesDenoteHost?: boolean): Url {
    validateString(url, "url");
    // `this` is dynamic: the fields are written through a loose reference (Node's prototype methods do the same on
    // whatever object they are called with).
    const self: any = this;

    // Copy chrome, IE, opera backslash-handling behavior: back slashes before the query string become forward slashes.
    let hasHash = false;
    let hasAt = false;
    let start = -1;
    let end = -1;
    let rest = "";
    let lastPos = 0;
    let inWs = false;
    let split = false;
    for (let i = 0; i < url.length; ++i) {
      const code = url.charCodeAt(i);

      // Find first and last non-whitespace characters for trimming
      const isWs = code < 33 || code === CHAR_NO_BREAK_SPACE || code === CHAR_ZERO_WIDTH_NOBREAK_SPACE;
      if (start === -1) {
        if (isWs) continue;
        lastPos = start = i;
      } else if (inWs) {
        if (!isWs) {
          end = -1;
          inWs = false;
        }
      } else if (isWs) {
        end = i;
        inWs = true;
      }

      // Only convert backslashes while we haven't seen a split character
      if (!split) {
        switch (code) {
          case CHAR_AT:
            hasAt = true;
            break;
          case CHAR_HASH:
            hasHash = true;
            split = true;
            break;
          case CHAR_QUESTION_MARK:
            split = true;
            break;
          case CHAR_BACKWARD_SLASH:
            if (i - lastPos > 0) rest += url.slice(lastPos, i);
            rest += "/";
            lastPos = i + 1;
            break;
        }
      } else if (!hasHash && code === CHAR_HASH) {
        hasHash = true;
      }
    }

    // Check if string was non-empty (including strings with only whitespace)
    if (start !== -1) {
      if (lastPos === start) {
        // We didn't convert any backslashes
        if (end === -1) {
          if (start === 0) rest = url;
          else rest = url.slice(start);
        } else {
          rest = url.slice(start, end);
        }
      } else if (end === -1 && lastPos < url.length) {
        // We converted some backslashes and have only part of the entire string
        rest += url.slice(lastPos);
      } else if (end !== -1 && lastPos < end) {
        // We converted some backslashes and have only part of the entire string
        rest += url.slice(lastPos, end);
      }
    }

    if (!slashesDenoteHost && !hasHash && !hasAt) {
      // Try the fast path for a plain path
      const simplePath = splitSimplePath(rest);
      if (simplePath !== null) {
        self.path = rest;
        self.href = rest;
        self.pathname = simplePath[0];
        if (simplePath[1]) {
          self.search = simplePath[1];
          if (parseQueryString) self.query = querystringParse(simplePath[1].slice(1));
          else self.query = simplePath[1].slice(1);
        } else if (parseQueryString) {
          self.search = null;
          self.query = __tsn2_null_object();
        }
        return this;
      }
    }

    let proto: string | undefined = undefined;
    let lowerProto: string | undefined = undefined;
    const protoMatch = protocolPattern.exec(rest);
    if (protoMatch !== null) {
      proto = protoMatch[0];
      lowerProto = proto.toLowerCase();
      self.protocol = lowerProto;
      rest = rest.slice(proto.length);
    }

    // Figure out if it's got a host. user@server is *always* interpreted as a hostname, and url resolution will treat
    // //foo/bar as host=foo,path=bar because that's how the browser resolves relative URLs.
    let slashes = false;
    if (slashesDenoteHost === true || proto !== undefined || hostPattern.test(rest)) {
      slashes = rest.charCodeAt(0) === CHAR_FORWARD_SLASH && rest.charCodeAt(1) === CHAR_FORWARD_SLASH;
      if (slashes && !(proto !== undefined && inSet(hostlessProtocol, lowerProto))) {
        rest = rest.slice(2);
        self.slashes = true;
      }
    }

    if (!inSet(hostlessProtocol, lowerProto) && (slashes || (proto !== undefined && !inSet(slashedProtocol, proto)))) {
      // there's a hostname: the first instance of /, ?, ;, or # ends the host.
      //
      // If there is an @ in the hostname, then non-host chars *are* allowed to the left of the last @ sign, unless some
      // host-ending character comes *before* the @-sign. URLs are obnoxious.  ex:
      // http://a@b@c/ => user:a@b host:c; http://a@b?@c => user:a host:b path:/?@c
      let hostEnd = -1;
      let atSign = -1;
      let nonHost = -1;
      for (let i = 0; i < rest.length; ++i) {
        switch (rest.charCodeAt(i)) {
          case CHAR_TAB:
          case CHAR_LINE_FEED:
          case CHAR_CARRIAGE_RETURN:
            // WHATWG URL removes tabs, newlines, and carriage returns. Let's do that too.
            rest = rest.slice(0, i) + rest.slice(i + 1);
            i -= 1;
            break;
          case CHAR_SPACE:
          case CHAR_DOUBLE_QUOTE:
          case CHAR_PERCENT:
          case CHAR_SINGLE_QUOTE:
          case CHAR_SEMICOLON:
          case CHAR_LEFT_ANGLE_BRACKET:
          case CHAR_RIGHT_ANGLE_BRACKET:
          case CHAR_BACKWARD_SLASH:
          case CHAR_CIRCUMFLEX_ACCENT:
          case CHAR_GRAVE_ACCENT:
          case CHAR_LEFT_CURLY_BRACKET:
          case CHAR_VERTICAL_LINE:
          case CHAR_RIGHT_CURLY_BRACKET:
            // Characters that are never ever allowed in a hostname from RFC 2396
            if (nonHost === -1) nonHost = i;
            break;
          case CHAR_HASH:
          case CHAR_FORWARD_SLASH:
          case CHAR_QUESTION_MARK:
            // Find the first instance of any host-ending characters
            if (nonHost === -1) nonHost = i;
            hostEnd = i;
            break;
          case CHAR_AT:
            // At this point, either we have an explicit point where the auth portion cannot go past, or the last @ char
            // is the decider.
            atSign = i;
            nonHost = -1;
            break;
        }
        if (hostEnd !== -1) break;
      }
      start = 0;
      if (atSign !== -1) {
        self.auth = decodeURIComponent(rest.slice(0, atSign));
        start = atSign + 1;
      }
      if (nonHost === -1) {
        self.host = rest.slice(start);
        rest = "";
      } else {
        self.host = rest.slice(start, nonHost);
        rest = rest.slice(nonHost);
      }

      // pull out port.
      this.parseHost();

      // We've indicated that there is a hostname, so even if it's empty, it has to be present.
      if (typeof self.hostname !== "string") self.hostname = "";

      const hostname: string = self.hostname;

      // If hostname begins with [ and ends with ] assume that it's an IPv6 address.
      const ipv6Hostname = isIpv6Hostname(hostname);

      // validate a little.
      if (!ipv6Hostname) rest = getHostname(self, rest, hostname);

      if (self.hostname.length > hostnameMaxLen) {
        self.hostname = "";
      } else {
        // Hostnames are always lower case.
        self.hostname = self.hostname.toLowerCase();
      }

      if (self.hostname !== "") {
        if (ipv6Hostname) {
          if (forbiddenHostCharsIpv6.test(self.hostname)) throw codedTypeError("ERR_INVALID_URL", "Invalid URL");
        } else {
          // IDNA support: Node's toASCII (see the note above: non-ASCII needs IDNA and is not supported yet).
          self.hostname = toASCII(self.hostname);
          // Prevent two potential routes of hostname spoofing (Node's reasoning, kept as is).
          if (self.hostname === "" || forbiddenHostChars.test(self.hostname)) throw codedTypeError("ERR_INVALID_URL", "Invalid URL");
        }
      }

      const p = self.port ? ":" + self.port : "";
      const h = self.hostname ? self.hostname : "";
      self.host = h + p;

      // strip [ and ] from the hostname; the host field still retains them, though
      if (ipv6Hostname) {
        self.hostname = self.hostname.slice(1, -1);
        if (rest.charAt(0) !== "/") rest = "/" + rest;
      }
    }

    // Now rest is set to the post-host stuff. Chop off any delim chars.
    if (!inSet(unsafeProtocol, lowerProto)) {
      // Make 100% sure that any "autoEscape" chars get escaped, even if encodeURIComponent doesn't think they need to be.
      rest = autoEscapeStr(rest);
    }

    let questionIdx = -1;
    let hashIdx = -1;
    for (let i = 0; i < rest.length; ++i) {
      const code = rest.charCodeAt(i);
      if (code === CHAR_HASH) {
        self.hash = rest.slice(i);
        hashIdx = i;
        break;
      } else if (code === CHAR_QUESTION_MARK && questionIdx === -1) {
        questionIdx = i;
      }
    }

    if (questionIdx !== -1) {
      if (hashIdx === -1) {
        self.search = rest.slice(questionIdx);
        self.query = rest.slice(questionIdx + 1);
      } else {
        self.search = rest.slice(questionIdx, hashIdx);
        self.query = rest.slice(questionIdx + 1, hashIdx);
      }
      if (parseQueryString) self.query = querystringParse(self.query);
    } else if (parseQueryString) {
      // No query string, but parseQueryString still requested
      self.search = null;
      self.query = __tsn2_null_object();
    }

    const useQuestionIdx = questionIdx !== -1 && (hashIdx === -1 || questionIdx < hashIdx);
    const firstIdx = useQuestionIdx ? questionIdx : hashIdx;
    if (firstIdx === -1) {
      if (rest.length > 0) self.pathname = rest;
    } else if (firstIdx > 0) {
      self.pathname = rest.slice(0, firstIdx);
    }
    if (inSet(slashedProtocol, lowerProto) && self.hostname && !self.pathname) self.pathname = "/";

    // To support http.request
    if (self.pathname || self.search) {
      const p = self.pathname ? self.pathname : "";
      const s = self.search ? self.search : "";
      self.path = p + s;
    }

    // Finally, reconstruct the href based on what has been validated.
    self.href = formatUrlObject(self);
    return this;
  }

  // The legacy formatter: url.format(UrlObject) for whatever object it is called on (Url.prototype.format).
  format(): string {
    return formatUrlObject(this);
  }

  // url.resolve(from, to) = url.parse(from, false, true).resolveObject(url.parse(to, false, true)).format()
  resolve(relative: string): string {
    return this.resolveObject(parse(relative, false, true)).format();
  }

  // The full RFC 1808 merge of a relative URL into this one (Node's resolveObject); returns a new Url.
  resolveObject(relative: unknown): Url {
    let rel: any = relative;
    if (typeof rel === "string") {
      const r = new Url();
      r.parse(rel, false, true);
      rel = r;
    }

    const result = new Url();
    copyUrlFields(this, result);

    // Hash is always overridden, no matter what: even href="" will remove it.
    result.hash = rel.hash;

    // If the relative url is empty, then there's nothing left to do here.
    if (rel.href === "") {
      result.href = formatUrlObject(result);
      return result;
    }

    // Hrefs like //foo/bar always cut to the protocol.
    if (rel.slashes && !rel.protocol) {
      // Take everything except the protocol from relative
      copyUrlFieldsExceptProtocol(rel, result);

      // urlParse appends a trailing / to urls like http://www.example.com
      if (inSet(slashedProtocol, result.protocol) && result.hostname && !result.pathname) result.path = result.pathname = "/";

      result.href = formatUrlObject(result);
      return result;
    }

    if (rel.protocol && rel.protocol !== result.protocol) {
      // If it's a known url protocol, then changing the protocol does weird things first, if it's not file:, then we MUST
      // have a host, and if there was a path to begin with, then we MUST have a path. If it is file:, then the host is
      // dropped, because that's known to be hostless. Anything else is assumed to be absolute.
      if (!inSet(slashedProtocol, rel.protocol)) {
        copyUrlFields(rel, result);
        result.href = formatUrlObject(result);
        return result;
      }

      result.protocol = rel.protocol;
      if (!rel.host && !/^file:?$/.test(rel.protocol) && !inSet(hostlessProtocol, rel.protocol)) {
        const relPath = (rel.pathname ? rel.pathname : "").split("/");
        while (relPath.length > 0) {
          rel.host = relPath.shift();
          if (rel.host) break;
        }
        if (!rel.host) rel.host = "";
        if (!rel.hostname) rel.hostname = "";
        if (relPath[0] !== "") relPath.unshift("");
        if (relPath.length < 2) relPath.unshift("");
        result.pathname = relPath.join("/");
      } else {
        result.pathname = rel.pathname;
      }
      result.search = rel.search;
      result.query = rel.query;
      result.host = rel.host ? rel.host : "";
      result.auth = rel.auth;
      result.hostname = rel.hostname ? rel.hostname : rel.host;
      result.port = rel.port;
      // To support http.request
      if (result.pathname || result.search) {
        const p = result.pathname ? result.pathname : "";
        const s = result.search ? result.search : "";
        result.path = p + s;
      }
      if (!result.slashes) result.slashes = rel.slashes;
      result.href = formatUrlObject(result);
      return result;
    }

    const isSourceAbs = !!(result.pathname && result.pathname.charAt(0) === "/");
    const isRelAbs = !!(rel.host || (rel.pathname && rel.pathname.charAt(0) === "/"));
    let mustEndAbs = isRelAbs || isSourceAbs || !!(result.host && rel.pathname);
    const removeAllDots = mustEndAbs;
    // `srcPath` is spliced below: a new array in both cases (Node's `|| []` shares the parse's array only when null)
    let srcPath: string[] = result.pathname ? result.pathname.split("/") : [];
    const relPath: string[] = rel.pathname ? rel.pathname.split("/") : [];
    const noLeadingSlashes = !!result.protocol && !inSet(slashedProtocol, result.protocol);

    // If the url is a non-slashed url, then relative links like ../.. should be able to crawl up to the hostname, as well.
    // This is strange. result.protocol has already been set by now. Later on, put the first path part into the host field.
    if (noLeadingSlashes) {
      result.hostname = "";
      result.port = null;
      if (result.host) {
        if (srcPath[0] === "") srcPath[0] = result.host;
        else srcPath.unshift(result.host);
      }
      result.host = "";
      if (rel.protocol) {
        rel.hostname = null;
        rel.port = null;
        result.auth = null;
        if (rel.host) {
          if (relPath[0] === "") relPath[0] = rel.host;
          else relPath.unshift(rel.host);
        }
        rel.host = null;
      }
      if (mustEndAbs) mustEndAbs = relPath[0] === "" || srcPath[0] === "";
    }

    if (isRelAbs) {
      // it's absolute.
      if (rel.host || rel.host === "") {
        if (result.host !== rel.host) result.auth = null;
        result.host = rel.host;
        result.port = rel.port;
      }
      if (rel.hostname || rel.hostname === "") {
        if (result.hostname !== rel.hostname) result.auth = null;
        result.hostname = rel.hostname;
      }
      result.search = rel.search;
      result.query = rel.query;
      srcPath = relPath;
      // Fall through to the dot-handling below.
    } else if (relPath.length > 0) {
      // it's relative: throw away the existing file, and take the new path instead.
      srcPath.pop();
      srcPath = srcPath.concat(relPath);
      result.search = rel.search;
      result.query = rel.query;
    } else if (rel.search !== null && rel.search !== undefined) {
      // Just pull out the search, like href='?foo'. (Put this after the other two cases because it simplifies the booleans.)
      if (noLeadingSlashes) {
        result.hostname = result.host = srcPath.shift();
        // Occasionally the auth can get stuck only in host. This especially happens in cases like
        // url.resolveObject('mailto:local1@domain1', 'local2@domain2')
        const authInHost: string[] | false = result.host && result.host.indexOf("@") > 0 ? result.host.split("@") : false;
        if (authInHost !== false) {
          result.auth = authInHost.shift();
          result.host = result.hostname = authInHost.shift();
        }
      }
      result.search = rel.search;
      result.query = rel.query;
      // To support http.request
      if (result.pathname !== null || result.search !== null) {
        result.path = (result.pathname ? result.pathname : "") + (result.search ? result.search : "");
      }
      result.href = formatUrlObject(result);
      return result;
    }

    if (srcPath.length === 0) {
      // No path at all. All other things were already handled above.
      result.pathname = null;
      // To support http.request
      if (result.search) result.path = "/" + result.search;
      else result.path = null;
      result.href = formatUrlObject(result);
      return result;
    }

    // If a url ENDs in . or .., then it must get a trailing slash. However, if it ends in anything else non-slashy, then it
    // must NOT get a trailing slash.
    let last = srcPath[srcPath.length - 1];
    const hasTrailingSlash = ((result.host || rel.host || srcPath.length > 1) && (last === "." || last === "..")) || last === "";

    // Strip single dots, resolve double dots to parent dir; if the path tries to go above the root, `up` ends up > 0
    let up = 0;
    for (let i = srcPath.length - 1; i >= 0; i--) {
      last = srcPath[i];
      if (last === ".") {
        srcPath.splice(i, 1);
      } else if (last === "..") {
        srcPath.splice(i, 1);
        up++;
      } else if (up) {
        srcPath.splice(i, 1);
        up--;
      }
    }

    // If the path is allowed to go above the root, restore leading ..s
    if (!mustEndAbs && !removeAllDots) {
      while (up > 0) {
        up--;
        srcPath.unshift("..");
      }
    }

    if (mustEndAbs && srcPath[0] !== "" && (!srcPath[0] || srcPath[0].charAt(0) !== "/")) srcPath.unshift("");

    if (hasTrailingSlash && srcPath.join("/").slice(-1) !== "/") srcPath.push("");

    const isAbsolute = srcPath[0] === "" || (!!srcPath[0] && srcPath[0].charAt(0) === "/");

    // put the host back
    if (noLeadingSlashes) {
      result.hostname = result.host = isAbsolute ? "" : srcPath.length > 0 ? (srcPath.shift() as string) : "";
      // Occasionally the auth can get stuck only in host. This especially happens in cases like
      // url.resolveObject('mailto:local1@domain1', 'local2@domain2')
      const authInHost: string[] | false = result.host && result.host.indexOf("@") > 0 ? result.host.split("@") : false;
      if (authInHost !== false) {
        result.auth = authInHost.shift();
        result.host = result.hostname = authInHost.shift();
      }
    }

    if (result.host && srcPath.length > 0) mustEndAbs = true;

    if (mustEndAbs && !isAbsolute) srcPath.unshift("");

    if (srcPath.length === 0) {
      result.pathname = null;
      result.path = null;
    } else {
      result.pathname = srcPath.join("/");
    }

    // To support request.http
    if (result.pathname !== null || result.search !== null) {
      result.path = (result.pathname ? result.pathname : "") + (result.search ? result.search : "");
    }
    result.auth = rel.auth ? rel.auth : result.auth;
    if (!result.slashes) result.slashes = rel.slashes;
    result.href = formatUrlObject(result);
    return result;
  }

  // pull the port out of this.host ("[::1]:8080" -> hostname "[::1]", port "8080")
  parseHost(): void {
    const self: any = this;
    let host: string = self.host;
    const portMatch = host === null || host === undefined ? null : portPattern.exec(host);
    if (portMatch !== null) {
      const port: string = portMatch[0];
      if (port !== ":") self.port = port.slice(1);
      host = host.slice(0, host.length - port.length);
    }
    if (host) self.hostname = host;
  }
}

// url.parse(urlString[, parseQueryString[, slashesDenoteHost]])
export function parse(url: string, parseQueryString?: boolean, slashesDenoteHost?: boolean): Url {
  if (url instanceof Url) return url;
  const urlObject = new Url();
  urlObject.parse(url, parseQueryString, slashesDenoteHost);
  return urlObject;
}

// url.resolve(from, to)
export function resolve(from: string, to: string): string {
  return parse(from, false, true).resolve(to);
}

// url.resolveObject(from, to) (deprecated with the rest of the legacy API, still exported by Node)
export function resolveObject(source: string | Url, relative: unknown): unknown {
  if (!source) return relative;
  return parse(source as string, false, true).resolveObject(relative);
}

// Paths that only need the fast path: ^(\/\/?(?!\/)[^?\s]*)(\?[^\s]*)?$ (a path, then an optional search without
// whitespace). Written out by hand so the grammar has no negative lookahead; returns [pathname, search].
function splitSimplePath(rest: string): string[] | null {
  if (rest.length === 0 || rest.charCodeAt(0) !== CHAR_FORWARD_SLASH) return null;
  let i = 1;
  if (i < rest.length && rest.charCodeAt(i) === CHAR_FORWARD_SLASH) i++;
  if (i < rest.length && rest.charCodeAt(i) === CHAR_FORWARD_SLASH) return null;
  while (i < rest.length) {
    const code = rest.charCodeAt(i);
    if (code === CHAR_QUESTION_MARK) break;
    if (isRegexWhitespace(code)) return null;
    i++;
  }
  const pathname = rest.slice(0, i);
  if (i >= rest.length) return [pathname, ""];
  for (let j = i; j < rest.length; j++) {
    if (isRegexWhitespace(rest.charCodeAt(j))) return null;
  }
  return [pathname, rest.slice(i)];
}

// the characters JavaScript's \s matches
function isRegexWhitespace(code: number): boolean {
  if (code === 32 || (code >= 9 && code <= 13)) return true;
  return code === 0xa0 || code === 0x1680 || (code >= 0x2000 && code <= 0x200a) || code === 0x2028 || code === 0x2029 ||
    code === 0x202f || code === 0x205f || code === 0x3000 || code === 0xfeff;
}

function isIpv6Hostname(hostname: string): boolean {
  return hostname.charCodeAt(0) === CHAR_LEFT_SQUARE_BRACKET && hostname.charCodeAt(hostname.length - 1) === CHAR_RIGHT_SQUARE_BRACKET;
}

// The intersection of the WHATWG "forbidden host code point" set and the characters in the host parsing loop above, plus
// ':'; '@'; '[' and ']' (Node's comment: it prevents common spoofing bugs due to the use of IDNA toASCII).
const forbiddenHostChars = /[\0\t\n\r #%/:<>?@[\\\]^|]/;
// For IPv6, permit '[', ']', and ':'.
const forbiddenHostCharsIpv6 = /[\0\t\n\r #%/<>?@\\^|]/;

// Legacy url.parse keeps ASCII names (already lowercased here). Only the explicit domain
// conversion APIs link the IDNA tables.
function toASCII(hostname: string): string {
  for (let i = 0; i < hostname.length; i++) {
    if (hostname.charCodeAt(i) >= 0x80) __tsn2_unsupported("internationalized domain names in url.parse hosts (" + hostname + ")");
  }
  return hostname;
}

// The first host-ending character ends the hostname; what is left of it goes back to the path (Node's getHostname).
function getHostname(self: any, rest: string, hostname: string): string {
  for (let i = 0; i < hostname.length; ++i) {
    const code = hostname.charCodeAt(i);
    const isValid = code !== CHAR_FORWARD_SLASH && code !== CHAR_BACKWARD_SLASH && code !== CHAR_HASH &&
      code !== CHAR_QUESTION_MARK && code !== CHAR_COLON;
    if (!isValid) {
      // If the leftover starts with :, then it represents an invalid port: Node warns DEP0170 here (not printed, see above).
      self.hostname = hostname.slice(0, i);
      return "/" + hostname.slice(i) + rest;
    }
  }
  return rest;
}

// The characters RFC 2396 calls delimiters and unwise ones, escaped by url.parse before the path is chopped up (Node's
// escapedCodes table; single quotes are escaped too, in case of an XSS attack).
const escapedCodes: { [code: number]: string } = {
  9: "%09", 10: "%0A", 13: "%0D", 32: "%20", 34: "%22", 39: "%27", 60: "%3C", 62: "%3E", 92: "%5C", 94: "%5E",
  96: "%60", 123: "%7B", 124: "%7C", 125: "%7D",
};

function autoEscapeStr(rest: string): string {
  let escaped = "";
  let lastEscapedPos = 0;
  for (let i = 0; i < rest.length; ++i) {
    // `escaped` contains the substring up to the last escaped character.
    const escapedChar = escapedCodes[rest.charCodeAt(i)];
    if (escapedChar !== undefined) {
      // Concat if there are ordinary characters in the middle.
      if (i > lastEscapedPos) escaped += rest.slice(lastEscapedPos, i);
      escaped += escapedChar;
      lastEscapedPos = i + 1;
    }
  }
  if (lastEscapedPos === 0) return rest; // Nothing has been escaped.
  // There are ordinary characters at the end.
  if (lastEscapedPos < rest.length) escaped += rest.slice(lastEscapedPos);
  return escaped;
}

// The characters of the auth part that need no escaping: ! - . _ ~ ' ( ) * : digits alpha (Node's noEscapeAuth table)
const noEscapeAuth = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!-._~'()*:";
const hexTable: string[] = [];
for (let i = 0; i < 0x80; i++) hexTable.push("%" + HEX.charAt(i >> 4) + HEX.charAt(i & 15));

// Node's internal/querystring encodeStr with the auth table: the bytes that do not need escaping stay, a run of non-ASCII
// characters goes through encodeURIComponent (so a lone surrogate throws URIError, as in Node).
function encodeAuth(str: string): string {
  let out = "";
  let i = 0;
  const n = str.length;
  while (i < n) {
    const code = str.charCodeAt(i);
    if (code < 0x80) {
      out += noEscapeAuth.indexOf(str.charAt(i)) !== -1 ? str.charAt(i) : hexTable[code];
      i++;
      continue;
    }
    let next = i + 1;
    while (next < n && str.charCodeAt(next) >= 0x80) next++;
    out += encodeURIComponent(str.slice(i, next));
    i = next;
  }
  return out;
}

// The fields of a legacy UrlObject, in the order Node's Object.assign copies them
const URL_FIELDS = ["protocol", "slashes", "auth", "host", "port", "hostname", "hash", "search", "query", "pathname", "path", "href"];

// Copy the fields a UrlObject has (Node's Object.assign(result, relative): a field the source does not carry keeps the
// value the result already has); `to` is a Url or a plain object.
function copyUrlFields(from: any, to: any): void {
  for (const k of URL_FIELDS) if (k in from) to[k] = from[k];
}

// The same without the protocol (Node's reduce over ObjectKeys(relative))
function copyUrlFieldsExceptProtocol(from: any, to: any): void {
  for (const k of URL_FIELDS) if (k !== "protocol" && k in from) to[k] = from[k];
}

// Url.prototype.format: writes a legacy UrlObject (Node's fields are read dynamically, so a plain object works too).
function formatUrlObject(o: any): string {
  let auth: string = o.auth ? o.auth : "";
  if (auth) {
    auth = encodeAuth(auth);
    auth += "@";
  }

  let protocol: string = o.protocol ? o.protocol : "";
  if (protocol && protocol.charCodeAt(protocol.length - 1) !== 58 /* : */) protocol += ":";

  let pathname: string = o.pathname ? o.pathname : "";
  let hash: string = o.hash ? o.hash : "";
  let host = "";
  let query = "";

  if (o.host) {
    host = auth + o.host;
  } else if (o.hostname) {
    host = auth + (o.hostname.indexOf(":") !== -1 && !isIpv6Hostname(o.hostname) ? "[" + o.hostname + "]" : o.hostname);
    if (o.port) host += ":" + o.port;
  }

  if (o.query !== null && o.query !== undefined && typeof o.query === "object") query = querystringStringify(o.query);
  let search: string = (o.search ? o.search : "") || (query ? "?" + query : "") || "";

  if (pathname.indexOf("#") !== -1 || pathname.indexOf("?") !== -1) {
    let newPathname = "";
    let lastPos = 0;
    const len = pathname.length;
    for (let i = 0; i < len; i++) {
      const code = pathname.charCodeAt(i);
      if (code === CHAR_HASH || code === CHAR_QUESTION_MARK) {
        if (i > lastPos) newPathname += pathname.slice(lastPos, i);
        newPathname += code === CHAR_HASH ? "%23" : "%3F";
        lastPos = i + 1;
      }
    }
    if (lastPos < len) newPathname += pathname.slice(lastPos);
    pathname = newPathname;
  }

  // Only the slashedProtocols get the //. Not mailto:, xmpp:, etc. unless they had them to begin with.
  if (o.slashes || inSet(slashedProtocol, protocol)) {
    if (o.slashes || host) {
      if (pathname && pathname.charCodeAt(0) !== CHAR_FORWARD_SLASH) pathname = "/" + pathname;
      host = "//" + host;
    } else if (protocol.length >= 4 && protocol.charCodeAt(0) === 102 /* f */ && protocol.charCodeAt(1) === 105 /* i */ &&
      protocol.charCodeAt(2) === 108 /* l */ && protocol.charCodeAt(3) === 101 /* e */) {
      host = "//";
    }
  }

  // Escape '#' in search.
  if (search.indexOf("#") !== -1) search = search.split("#").join("%23");

  if (hash && hash.charCodeAt(0) !== CHAR_HASH) hash = "#" + hash;
  if (search && search.charCodeAt(0) !== CHAR_QUESTION_MARK) search = "?" + search;

  return protocol + host + pathname + search + hash;
}

export default {
  domainToASCII, domainToUnicode,
  format: format, Url: Url, parse: parse, resolve: resolve, resolveObject: resolveObject,
  URL: URL, URLSearchParams: URLSearchParams, fileURLToPath: fileURLToPath, pathToFileURL: pathToFileURL, urlToHttpOptions: urlToHttpOptions,
};
