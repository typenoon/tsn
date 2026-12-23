// Port of Node.js v24.22.2 lib/punycode.js (Punycode.js 2.1.0, RFC 3492).
// Copyright Mathias Bynens <https://mathiasbynens.be/>. MIT, see THIRD_PARTY_NOTICES.md.
// Raw Punycode preserves case and lone surrogates. The URL module uses UTS #46 instead.
export const version = "2.1.0";

const maxInt = 0x7fffffff;
const base = 36;
const tMin = 1;
const tMax = 26;
const skew = 38;
const damp = 700;
const initialBias = 72;
const initialN = 128;
const delimiter = "-";
const baseMinusTMin = base - tMin;
const overflow = "Overflow: input needs wider integers to process";

function ucs2decode(input: string): number[] {
  const output: number[] = [];
  for (let i = 0; i < input.length; i++) {
    const value = input.charCodeAt(i);
    if (value >= 0xd800 && value <= 0xdbff && i + 1 < input.length) {
      const extra = input.charCodeAt(i + 1);
      if ((extra & 0xfc00) === 0xdc00) {
        output.push(((value & 0x3ff) << 10) + (extra & 0x3ff) + 0x10000);
        i++;
        continue;
      }
    }
    output.push(value);
  }
  return output;
}

function ucs2encode(codePoints: readonly number[]): string {
  return String.fromCodePoint(...codePoints);
}

export const ucs2 = { decode: ucs2decode, encode: ucs2encode };

function basicToDigit(c: number): number {
  if (c >= 48 && c <= 57) return c - 48 + 26;
  if (c >= 65 && c <= 90) return c - 65;
  if (c >= 97 && c <= 122) return c - 97;
  throw new RangeError("Invalid input");
}

function digitToBasic(digit: number): string {
  return String.fromCharCode(digit < 26 ? digit + 97 : digit + 22);
}

function threshold(k: number, bias: number): number {
  return k <= bias ? tMin : k >= bias + tMax ? tMax : k - bias;
}

function adapt(delta: number, numPoints: number, firstTime: boolean): number {
  delta = firstTime ? Math.floor(delta / damp) : delta >> 1;
  delta += Math.floor(delta / numPoints);
  let k = 0;
  while (delta > (baseMinusTMin * tMax >> 1)) {
    delta = Math.floor(delta / baseMinusTMin);
    k += base;
  }
  return k + Math.floor(base * delta / (delta + skew));
}

export function decode(input: string): string {
  const output: number[] = [];
  const inputLength = input.length;
  let i = 0;
  let n = initialN;
  let bias = initialBias;
  const basic = Math.max(0, input.lastIndexOf(delimiter));
  for (let j = 0; j < basic; j++) {
    const c = input.charCodeAt(j);
    if (c >= initialN) throw new RangeError("Illegal input >= 0x80 (not a basic code point)");
    output.push(c);
  }

  let index = basic > 0 ? basic + 1 : 0;
  while (index < inputLength) {
    const oldi = i;
    let w = 1;
    for (let k = base; ; k += base) {
      if (index >= inputLength) throw new RangeError("Invalid input");
      const digit = basicToDigit(input.charCodeAt(index++));
      if (digit > Math.floor((maxInt - i) / w)) throw new RangeError(overflow);
      i += digit * w;
      const t = threshold(k, bias);
      if (digit < t) break;
      if (w > Math.floor(maxInt / (base - t))) throw new RangeError(overflow);
      w *= base - t;
    }

    const out = output.length + 1;
    bias = adapt(i - oldi, out, oldi === 0);
    const step = Math.floor(i / out);
    if (step > maxInt - n) throw new RangeError(overflow);
    n += step;
    i %= out;
    output.splice(i, 0, n);
    i++;
  }
  return ucs2encode(output);
}

export function encode(input: string): string {
  const points = ucs2decode(input);
  const output: string[] = [];
  let n = initialN;
  let delta = 0;
  let bias = initialBias;
  for (const point of points) {
    if (point < initialN) output.push(String.fromCharCode(point));
  }
  const basicLength = output.length;
  let handled = basicLength;
  if (basicLength) output.push(delimiter);

  while (handled < points.length) {
    let m = maxInt;
    for (const point of points) {
      if (point >= n && point < m) m = point;
    }
    // Node's 2.1.0 keeps the same width when a code point occurs more than once.
    const width = handled + 1;
    if (m - n > Math.floor((maxInt - delta) / width)) throw new RangeError(overflow);
    delta += (m - n) * width;
    n = m;
    for (const point of points) {
      if (point < n && ++delta > maxInt) throw new RangeError(overflow);
      if (point !== n) continue;
      let q = delta;
      for (let k = base; ; k += base) {
        const t = threshold(k, bias);
        if (q < t) break;
        output.push(digitToBasic(t + (q - t) % (base - t)));
        q = Math.floor((q - t) / (base - t));
      }
      output.push(digitToBasic(q));
      bias = adapt(delta, width, handled === basicLength);
      delta = 0;
      handled++;
    }
    delta++;
    n++;
  }
  return output.join("");
}

function mapDomain(domain: string, convert: (label: string) => string): string {
  const parts = domain.split("@");
  const prefix = parts.length > 1 ? parts[0] + "@" : "";
  if (parts.length > 1) domain = parts[1];
  const labels = domain.replace(/[\u3002\uff0e\uff61]/g, ".").split(".");
  // Conversion order determines which malformed label raises the first error.
  for (let i = labels.length - 1; i >= 0; i--) labels[i] = convert(labels[i]);
  return prefix + labels.join(".");
}

export function toASCII(input: string): string {
  return mapDomain(input, label => /[^\x00-\x7f]/.test(label) ? "xn--" + encode(label) : label);
}

export function toUnicode(input: string): string {
  return mapDomain(input, label => label.startsWith("xn--") ? decode(label.slice(4).toLowerCase()) : label);
}

export default { version, ucs2, decode, encode, toASCII, toUnicode };
