/// <reference path="./internal/sys.d.ts" />
// Port of Node v24.22.2 lib/sys.js. Expose the same object and methods as util.
// Required builtins may initialize before the require site. Do not issue
// DEP0025 for code that merely links this alias.

export { default, format, formatWithOptions, inspect, stripVTControlCharacters, styleText,
  getSystemErrorName, getSystemErrorMessage, getSystemErrorMap, toUSVString, inherits, deprecate,
  debuglog, debug, debounce, throttle, promisify, callbackify, aborted, MIMEType, MIMEParams, isArray, isDeepStrictEqual,
  parseArgs, parseEnv, TextEncoder, TextDecoder, types } from "./util.ts";
