// Node.js v24.22.2 lib/internal/http2/{core,util}.js, settings data only.
// Copyright Node.js contributors. MIT terms in THIRD_PARTY_NOTICES.md.
// Session, server and stream APIs remain unsupported.
import { Buffer } from "./buffer.ts";
import { emitWarning } from "./process.ts";
import { isArrayBufferView } from "./util/types.ts";
import { codedError, codedRangeError, codedTypeError, invalidArgInstance } from "./internal/errors.ts";
import { validateObject } from "./internal/validators.ts";

declare function __tsn2_unsupported(what: string): never;

export const constants: Record<string, number | string> = Object.freeze(
{
  NGHTTP2_ERR_FRAME_SIZE_ERROR: -522, NGHTTP2_SESSION_SERVER: 0, NGHTTP2_SESSION_CLIENT: 1, NGHTTP2_STREAM_STATE_IDLE: 1,
  NGHTTP2_STREAM_STATE_OPEN: 2, NGHTTP2_STREAM_STATE_RESERVED_LOCAL: 3, NGHTTP2_STREAM_STATE_RESERVED_REMOTE: 4, NGHTTP2_STREAM_STATE_HALF_CLOSED_LOCAL: 5,
  NGHTTP2_STREAM_STATE_HALF_CLOSED_REMOTE: 6, NGHTTP2_STREAM_STATE_CLOSED: 7, NGHTTP2_FLAG_NONE: 0, NGHTTP2_FLAG_END_STREAM: 1,
  NGHTTP2_FLAG_END_HEADERS: 4, NGHTTP2_FLAG_ACK: 1, NGHTTP2_FLAG_PADDED: 8, NGHTTP2_FLAG_PRIORITY: 32,
  DEFAULT_SETTINGS_HEADER_TABLE_SIZE: 4096, DEFAULT_SETTINGS_ENABLE_PUSH: 1, DEFAULT_SETTINGS_MAX_CONCURRENT_STREAMS: 4294967295, DEFAULT_SETTINGS_INITIAL_WINDOW_SIZE: 65535,
  DEFAULT_SETTINGS_MAX_FRAME_SIZE: 16384, DEFAULT_SETTINGS_MAX_HEADER_LIST_SIZE: 65535, DEFAULT_SETTINGS_ENABLE_CONNECT_PROTOCOL: 0, MAX_MAX_FRAME_SIZE: 16777215,
  MIN_MAX_FRAME_SIZE: 16384, MAX_INITIAL_WINDOW_SIZE: 2147483647, NGHTTP2_SETTINGS_HEADER_TABLE_SIZE: 1, NGHTTP2_SETTINGS_ENABLE_PUSH: 2,
  NGHTTP2_SETTINGS_MAX_CONCURRENT_STREAMS: 3, NGHTTP2_SETTINGS_INITIAL_WINDOW_SIZE: 4, NGHTTP2_SETTINGS_MAX_FRAME_SIZE: 5, NGHTTP2_SETTINGS_MAX_HEADER_LIST_SIZE: 6,
  NGHTTP2_SETTINGS_ENABLE_CONNECT_PROTOCOL: 8, PADDING_STRATEGY_NONE: 0, PADDING_STRATEGY_ALIGNED: 1, PADDING_STRATEGY_MAX: 2,
  PADDING_STRATEGY_CALLBACK: 1, NGHTTP2_NO_ERROR: 0, NGHTTP2_PROTOCOL_ERROR: 1, NGHTTP2_INTERNAL_ERROR: 2,
  NGHTTP2_FLOW_CONTROL_ERROR: 3, NGHTTP2_SETTINGS_TIMEOUT: 4, NGHTTP2_STREAM_CLOSED: 5, NGHTTP2_FRAME_SIZE_ERROR: 6,
  NGHTTP2_REFUSED_STREAM: 7, NGHTTP2_CANCEL: 8, NGHTTP2_COMPRESSION_ERROR: 9, NGHTTP2_CONNECT_ERROR: 10,
  NGHTTP2_ENHANCE_YOUR_CALM: 11, NGHTTP2_INADEQUATE_SECURITY: 12, NGHTTP2_HTTP_1_1_REQUIRED: 13, NGHTTP2_DEFAULT_WEIGHT: 16,
  HTTP2_HEADER_STATUS: ":status", HTTP2_HEADER_METHOD: ":method", HTTP2_HEADER_AUTHORITY: ":authority", HTTP2_HEADER_SCHEME: ":scheme",
  HTTP2_HEADER_PATH: ":path", HTTP2_HEADER_PROTOCOL: ":protocol", HTTP2_HEADER_ACCEPT_ENCODING: "accept-encoding", HTTP2_HEADER_ACCEPT_LANGUAGE: "accept-language",
  HTTP2_HEADER_ACCEPT_RANGES: "accept-ranges", HTTP2_HEADER_ACCEPT: "accept", HTTP2_HEADER_ACCESS_CONTROL_ALLOW_CREDENTIALS: "access-control-allow-credentials", HTTP2_HEADER_ACCESS_CONTROL_ALLOW_HEADERS: "access-control-allow-headers",
  HTTP2_HEADER_ACCESS_CONTROL_ALLOW_METHODS: "access-control-allow-methods", HTTP2_HEADER_ACCESS_CONTROL_ALLOW_ORIGIN: "access-control-allow-origin", HTTP2_HEADER_ACCESS_CONTROL_EXPOSE_HEADERS: "access-control-expose-headers", HTTP2_HEADER_ACCESS_CONTROL_REQUEST_HEADERS: "access-control-request-headers",
  HTTP2_HEADER_ACCESS_CONTROL_REQUEST_METHOD: "access-control-request-method", HTTP2_HEADER_AGE: "age", HTTP2_HEADER_AUTHORIZATION: "authorization", HTTP2_HEADER_CACHE_CONTROL: "cache-control",
  HTTP2_HEADER_CONNECTION: "connection", HTTP2_HEADER_CONTENT_DISPOSITION: "content-disposition", HTTP2_HEADER_CONTENT_ENCODING: "content-encoding", HTTP2_HEADER_CONTENT_LENGTH: "content-length",
  HTTP2_HEADER_CONTENT_TYPE: "content-type", HTTP2_HEADER_COOKIE: "cookie", HTTP2_HEADER_DATE: "date", HTTP2_HEADER_ETAG: "etag",
  HTTP2_HEADER_FORWARDED: "forwarded", HTTP2_HEADER_HOST: "host", HTTP2_HEADER_IF_MODIFIED_SINCE: "if-modified-since", HTTP2_HEADER_IF_NONE_MATCH: "if-none-match",
  HTTP2_HEADER_IF_RANGE: "if-range", HTTP2_HEADER_LAST_MODIFIED: "last-modified", HTTP2_HEADER_LINK: "link", HTTP2_HEADER_LOCATION: "location",
  HTTP2_HEADER_RANGE: "range", HTTP2_HEADER_REFERER: "referer", HTTP2_HEADER_SERVER: "server", HTTP2_HEADER_SET_COOKIE: "set-cookie",
  HTTP2_HEADER_STRICT_TRANSPORT_SECURITY: "strict-transport-security", HTTP2_HEADER_TRANSFER_ENCODING: "transfer-encoding", HTTP2_HEADER_TE: "te", HTTP2_HEADER_UPGRADE_INSECURE_REQUESTS: "upgrade-insecure-requests",
  HTTP2_HEADER_UPGRADE: "upgrade", HTTP2_HEADER_USER_AGENT: "user-agent", HTTP2_HEADER_VARY: "vary", HTTP2_HEADER_X_CONTENT_TYPE_OPTIONS: "x-content-type-options",
  HTTP2_HEADER_X_FRAME_OPTIONS: "x-frame-options", HTTP2_HEADER_KEEP_ALIVE: "keep-alive", HTTP2_HEADER_PROXY_CONNECTION: "proxy-connection", HTTP2_HEADER_X_XSS_PROTECTION: "x-xss-protection",
  HTTP2_HEADER_ALT_SVC: "alt-svc", HTTP2_HEADER_CONTENT_SECURITY_POLICY: "content-security-policy", HTTP2_HEADER_EARLY_DATA: "early-data", HTTP2_HEADER_EXPECT_CT: "expect-ct",
  HTTP2_HEADER_ORIGIN: "origin", HTTP2_HEADER_PURPOSE: "purpose", HTTP2_HEADER_TIMING_ALLOW_ORIGIN: "timing-allow-origin", HTTP2_HEADER_X_FORWARDED_FOR: "x-forwarded-for",
  HTTP2_HEADER_PRIORITY: "priority", HTTP2_HEADER_ACCEPT_CHARSET: "accept-charset", HTTP2_HEADER_ACCESS_CONTROL_MAX_AGE: "access-control-max-age", HTTP2_HEADER_ALLOW: "allow",
  HTTP2_HEADER_CONTENT_LANGUAGE: "content-language", HTTP2_HEADER_CONTENT_LOCATION: "content-location", HTTP2_HEADER_CONTENT_MD5: "content-md5", HTTP2_HEADER_CONTENT_RANGE: "content-range",
  HTTP2_HEADER_DNT: "dnt", HTTP2_HEADER_EXPECT: "expect", HTTP2_HEADER_EXPIRES: "expires", HTTP2_HEADER_FROM: "from",
  HTTP2_HEADER_IF_MATCH: "if-match", HTTP2_HEADER_IF_UNMODIFIED_SINCE: "if-unmodified-since", HTTP2_HEADER_MAX_FORWARDS: "max-forwards", HTTP2_HEADER_PREFER: "prefer",
  HTTP2_HEADER_PROXY_AUTHENTICATE: "proxy-authenticate", HTTP2_HEADER_PROXY_AUTHORIZATION: "proxy-authorization", HTTP2_HEADER_REFRESH: "refresh", HTTP2_HEADER_RETRY_AFTER: "retry-after",
  HTTP2_HEADER_TRAILER: "trailer", HTTP2_HEADER_TK: "tk", HTTP2_HEADER_VIA: "via", HTTP2_HEADER_WARNING: "warning",
  HTTP2_HEADER_WWW_AUTHENTICATE: "www-authenticate", HTTP2_HEADER_HTTP2_SETTINGS: "http2-settings", HTTP2_METHOD_ACL: "ACL", HTTP2_METHOD_BASELINE_CONTROL: "BASELINE-CONTROL",
  HTTP2_METHOD_BIND: "BIND", HTTP2_METHOD_CHECKIN: "CHECKIN", HTTP2_METHOD_CHECKOUT: "CHECKOUT", HTTP2_METHOD_CONNECT: "CONNECT",
  HTTP2_METHOD_COPY: "COPY", HTTP2_METHOD_DELETE: "DELETE", HTTP2_METHOD_GET: "GET", HTTP2_METHOD_HEAD: "HEAD",
  HTTP2_METHOD_LABEL: "LABEL", HTTP2_METHOD_LINK: "LINK", HTTP2_METHOD_LOCK: "LOCK", HTTP2_METHOD_MERGE: "MERGE",
  HTTP2_METHOD_MKACTIVITY: "MKACTIVITY", HTTP2_METHOD_MKCALENDAR: "MKCALENDAR", HTTP2_METHOD_MKCOL: "MKCOL", HTTP2_METHOD_MKREDIRECTREF: "MKREDIRECTREF",
  HTTP2_METHOD_MKWORKSPACE: "MKWORKSPACE", HTTP2_METHOD_MOVE: "MOVE", HTTP2_METHOD_OPTIONS: "OPTIONS", HTTP2_METHOD_ORDERPATCH: "ORDERPATCH",
  HTTP2_METHOD_PATCH: "PATCH", HTTP2_METHOD_POST: "POST", HTTP2_METHOD_PRI: "PRI", HTTP2_METHOD_PROPFIND: "PROPFIND",
  HTTP2_METHOD_PROPPATCH: "PROPPATCH", HTTP2_METHOD_PUT: "PUT", HTTP2_METHOD_REBIND: "REBIND", HTTP2_METHOD_REPORT: "REPORT",
  HTTP2_METHOD_SEARCH: "SEARCH", HTTP2_METHOD_TRACE: "TRACE", HTTP2_METHOD_UNBIND: "UNBIND", HTTP2_METHOD_UNCHECKOUT: "UNCHECKOUT",
  HTTP2_METHOD_UNLINK: "UNLINK", HTTP2_METHOD_UNLOCK: "UNLOCK", HTTP2_METHOD_UPDATE: "UPDATE", HTTP2_METHOD_UPDATEREDIRECTREF: "UPDATEREDIRECTREF",
  HTTP2_METHOD_VERSION_CONTROL: "VERSION-CONTROL", HTTP_STATUS_CONTINUE: 100, HTTP_STATUS_SWITCHING_PROTOCOLS: 101, HTTP_STATUS_PROCESSING: 102,
  HTTP_STATUS_EARLY_HINTS: 103, HTTP_STATUS_OK: 200, HTTP_STATUS_CREATED: 201, HTTP_STATUS_ACCEPTED: 202,
  HTTP_STATUS_NON_AUTHORITATIVE_INFORMATION: 203, HTTP_STATUS_NO_CONTENT: 204, HTTP_STATUS_RESET_CONTENT: 205, HTTP_STATUS_PARTIAL_CONTENT: 206,
  HTTP_STATUS_MULTI_STATUS: 207, HTTP_STATUS_ALREADY_REPORTED: 208, HTTP_STATUS_IM_USED: 226, HTTP_STATUS_MULTIPLE_CHOICES: 300,
  HTTP_STATUS_MOVED_PERMANENTLY: 301, HTTP_STATUS_FOUND: 302, HTTP_STATUS_SEE_OTHER: 303, HTTP_STATUS_NOT_MODIFIED: 304,
  HTTP_STATUS_USE_PROXY: 305, HTTP_STATUS_TEMPORARY_REDIRECT: 307, HTTP_STATUS_PERMANENT_REDIRECT: 308, HTTP_STATUS_BAD_REQUEST: 400,
  HTTP_STATUS_UNAUTHORIZED: 401, HTTP_STATUS_PAYMENT_REQUIRED: 402, HTTP_STATUS_FORBIDDEN: 403, HTTP_STATUS_NOT_FOUND: 404,
  HTTP_STATUS_METHOD_NOT_ALLOWED: 405, HTTP_STATUS_NOT_ACCEPTABLE: 406, HTTP_STATUS_PROXY_AUTHENTICATION_REQUIRED: 407, HTTP_STATUS_REQUEST_TIMEOUT: 408,
  HTTP_STATUS_CONFLICT: 409, HTTP_STATUS_GONE: 410, HTTP_STATUS_LENGTH_REQUIRED: 411, HTTP_STATUS_PRECONDITION_FAILED: 412,
  HTTP_STATUS_PAYLOAD_TOO_LARGE: 413, HTTP_STATUS_URI_TOO_LONG: 414, HTTP_STATUS_UNSUPPORTED_MEDIA_TYPE: 415, HTTP_STATUS_RANGE_NOT_SATISFIABLE: 416,
  HTTP_STATUS_EXPECTATION_FAILED: 417, HTTP_STATUS_TEAPOT: 418, HTTP_STATUS_MISDIRECTED_REQUEST: 421, HTTP_STATUS_UNPROCESSABLE_ENTITY: 422,
  HTTP_STATUS_LOCKED: 423, HTTP_STATUS_FAILED_DEPENDENCY: 424, HTTP_STATUS_TOO_EARLY: 425, HTTP_STATUS_UPGRADE_REQUIRED: 426,
  HTTP_STATUS_PRECONDITION_REQUIRED: 428, HTTP_STATUS_TOO_MANY_REQUESTS: 429, HTTP_STATUS_REQUEST_HEADER_FIELDS_TOO_LARGE: 431, HTTP_STATUS_UNAVAILABLE_FOR_LEGAL_REASONS: 451,
  HTTP_STATUS_INTERNAL_SERVER_ERROR: 500, HTTP_STATUS_NOT_IMPLEMENTED: 501, HTTP_STATUS_BAD_GATEWAY: 502, HTTP_STATUS_SERVICE_UNAVAILABLE: 503,
  HTTP_STATUS_GATEWAY_TIMEOUT: 504, HTTP_STATUS_HTTP_VERSION_NOT_SUPPORTED: 505, HTTP_STATUS_VARIANT_ALSO_NEGOTIATES: 506, HTTP_STATUS_INSUFFICIENT_STORAGE: 507,
  HTTP_STATUS_LOOP_DETECTED: 508, HTTP_STATUS_BANDWIDTH_LIMIT_EXCEEDED: 509, HTTP_STATUS_NOT_EXTENDED: 510, HTTP_STATUS_NETWORK_AUTHENTICATION_REQUIRED: 511,
});
export function connect(...args: unknown[]): never {
  __tsn2_unsupported("http2.connect");
}
export function createServer(...args: unknown[]): never {
  __tsn2_unsupported("http2.createServer");
}
export function createSecureServer(...args: unknown[]): never {
  __tsn2_unsupported("http2.createSecureServer");
}
type Settings = {
  headerTableSize?: number;
  enablePush?: boolean;
  initialWindowSize?: number;
  maxFrameSize?: number;
  maxConcurrentStreams?: number;
  maxHeaderSize?: number;
  maxHeaderListSize?: number;
  enableConnectProtocol?: boolean;
  customSettings?: Record<string, number>;
};

export function getDefaultSettings(): Settings {
  // A fresh object with a null prototype, in Node's property order.
  const s: Settings = Object.create(null);
  s.headerTableSize = 4096;
  s.enablePush = true;
  s.initialWindowSize = 65535;
  s.maxFrameSize = 16384;
  s.maxConcurrentStreams = 0xffffffff;
  s.maxHeaderSize = 65535;
  s.maxHeaderListSize = 65535;
  s.enableConnectProtocol = false;
  return s;
}

const maxAdditional = 10;
function tooManySettings(): never {
  throw codedError("ERR_HTTP2_TOO_MANY_CUSTOM_SETTINGS", "Number of custom settings exceeds MAX_ADDITIONAL_SETTINGS");
}
function badSetting(name: string, actual: unknown, min?: number, max?: number): never {
  const code = "ERR_HTTP2_INVALID_SETTING_VALUE";
  const message = `Invalid value for setting "${name}": ${actual}`;
  if (min === undefined) throw Object.assign(codedTypeError(code, message), { actual });
  throw Object.assign(codedRangeError(code, message), { actual, min, max });
}
function range(name: string, value: unknown, min: number, max: number): void {
  if (value !== undefined && (typeof value !== "number" || value < min || value > max))
    badSetting(name, value, min, max);
}
function validateSettings(s: Settings): void {
  const custom = s.customSettings;
  if (custom !== undefined && (custom === null || typeof custom !== "object" || Array.isArray(custom)))
    throw invalidArgInstance("customSettings", "Number", custom);
  if (s.customSettings) {
    const entries = Object.entries(s.customSettings);
    if (entries.length > maxAdditional) tooManySettings();
    for (const [id, value] of entries) {
      range("customSettings:id", Number(id), 0, 0xffff);
      range("customSettings:value", Number(value), 0, 0xffffffff);
    }
  }
  range("headerTableSize", s.headerTableSize, 0, 0xffffffff);
  range("initialWindowSize", s.initialWindowSize, 0, 0x7fffffff);
  range("maxFrameSize", s.maxFrameSize, 16384, 0xffffff);
  range("maxConcurrentStreams", s.maxConcurrentStreams, 0, 0xffffffff);
  range("maxHeaderListSize", s.maxHeaderListSize, 0, 0xffffffff);
  range("maxHeaderSize", s.maxHeaderSize, 0, 0xffffffff);
  if (s.enablePush !== undefined && typeof s.enablePush !== "boolean")
    badSetting("enablePush", s.enablePush);
  if (s.enableConnectProtocol !== undefined && typeof s.enableConnectProtocol !== "boolean")
    badSetting("enableConnectProtocol", s.enableConnectProtocol);
}

// Node's custom IDs 1..6 select settingsBuffer indices before packing.
// The binding emits these in wire ID order, followed by any additional IDs.
const wireId = [1, 2, 4, 5, 3, 6, 8];
export function getPackedSettings(settings?: Settings): Buffer | undefined {
  if (settings !== undefined) {
    validateObject(settings, "settings");
    validateSettings(settings);
  }
  const s = { ...settings };
  const known: Record<number, number> = Object.create(null);
  const extra: number[] = [];
  if (typeof s.customSettings === "object") {
    for (const key in s.customSettings) {
      const value = s.customSettings[key];
      if (typeof value !== "number") continue;
      const id = Number(key);
      if (!(id > 0 && id <= 0xffff)) badSetting("Range Error", id, 0, 0xffff);
      if (!(value > 0 && value <= 0xffffffff)) badSetting("Range Error", value, 0, 0xffffffff);
      if (id < wireId.length && Number.isInteger(id)) {
        known[wireId[id]] = value;
      } else {
        let i = 0;
        while (i < extra.length && extra[i] !== id) i += 2;
        if (i === extra.length) {
          if (i === maxAdditional * 2) tooManySettings();
          extra.push(id >>> 0, value);
        } else extra[i + 1] = value;
      }
    }
  }
  if (typeof s.headerTableSize === "number") known[1] = s.headerTableSize;
  if (typeof s.enablePush === "boolean") known[2] = Number(s.enablePush);
  if (typeof s.maxConcurrentStreams === "number") known[3] = s.maxConcurrentStreams;
  if (typeof s.initialWindowSize === "number") known[4] = s.initialWindowSize;
  if (typeof s.maxFrameSize === "number") known[5] = s.maxFrameSize;
  if (typeof s.maxHeaderListSize === "number" || typeof s.maxHeaderSize === "number") {
    if (s.maxHeaderSize !== undefined && s.maxHeaderSize !== s.maxHeaderListSize) {
      emitWarning("settings.maxHeaderSize overwrite settings.maxHeaderListSize");
      known[6] = s.maxHeaderSize;
    } else known[6] = s.maxHeaderListSize!;
  }
  if (typeof s.enableConnectProtocol === "boolean") known[8] = Number(s.enableConnectProtocol);

  const pairs: number[] = [];
  for (const id of [1, 2, 3, 4, 5, 6, 8]) {
    if (known[id] !== undefined) pairs.push(id, known[id]);
  }
  pairs.push(...extra);
  const buf = Buffer.alloc(pairs.length * 3);
  for (let i = 0; i < pairs.length; i += 2) {
    const id = pairs[i], value = pairs[i + 1] >>> 0;
    // The native packer can reject custom settings after the JS checks.
    if (((id === 2 || id === 8 || id === 9) && value > 1) ||
        (id === 4 && value > 0x7fffffff) ||
        (id === 5 && (value < 16384 || value > 0xffffff))) return undefined;
    buf.writeUInt16BE(id, i * 3);
    buf.writeUInt32BE(value, i * 3 + 2);
  }
  return buf;
}

const emptyOptions = Object.create(null);
export function getUnpackedSettings(buf: any, options: { validate?: boolean } = emptyOptions): Settings {
  if (!isArrayBufferView(buf) || buf.length === undefined)
    throw invalidArgInstance("buf", "Buffer or TypedArray", buf);
  if (buf.length % 6 !== 0)
    throw codedRangeError("ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH", "Packed settings length must be a multiple of six");
  const s: Settings = {};
  // Node's internal/buffer readers operate on elements even for wider views.
  for (let i = 0; i < buf.length; i += 6) {
    const id = buf[i] * 256 + buf[i + 1];
    const value = buf[i + 2] * 0x1000000 + buf[i + 3] * 0x10000 + buf[i + 4] * 256 + buf[i + 5];
    switch (id) {
      case 1: s.headerTableSize = value; break;
      case 2: s.enablePush = value !== 0; break;
      case 3: s.maxConcurrentStreams = value; break;
      case 4: s.initialWindowSize = value; break;
      case 5: s.maxFrameSize = value; break;
      case 6: s.maxHeaderListSize = s.maxHeaderSize = value; break;
      case 8: s.enableConnectProtocol = value !== 0; break;
      default:
        if (!s.customSettings) s.customSettings = {};
        s.customSettings[id] = value;
    }
  }
  if (options != null && options.validate) validateSettings(s);
  return s;
}

export function performServerHandshake(socket: unknown, options?: unknown): never {
  __tsn2_unsupported("http2.performServerHandshake");
}
export const sensitiveHeaders = Symbol("nodejs.http2.sensitiveHeaders");
export class Http2ServerRequest {
  constructor(...args: unknown[]) {
    __tsn2_unsupported("http2.Http2ServerRequest");
  }
}
export class Http2ServerResponse {
  constructor(...args: unknown[]) {
    __tsn2_unsupported("http2.Http2ServerResponse");
  }
}
export default {
  connect, constants, createServer, createSecureServer, getDefaultSettings, getPackedSettings, getUnpackedSettings,
  performServerHandshake, sensitiveHeaders, Http2ServerRequest, Http2ServerResponse,
};
