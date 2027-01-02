// The `Intl` global and the locale-sensitive methods that need CLDR data (String.prototype.localeCompare with any
// arguments or non-ASCII text, Number.prototype.toLocaleString with locales / options). Loaded when a program mentions
// `Intl` (src/nodelib.rs GLOBALS) or one of these method names (ON_DEMAND); its __tsn2_icu_ natives put icu into the
// program's link set (src/lir_opt.rs), so the program links icu/'s static library (icu4x, en data: the same library
// v1 uses, rt/tsn2_icu.h). Ported from v1's lib/classes/{numfmt,locale}.ts; errors and wording follow Node 24.
// Languages: the default language (LC_ALL / LC_MESSAGES / LANG) must be en-US, and a given locale must be "en" or
// "en-US" (any case): only en data is shipped; anything else is refused (exit 70), never formatted in another language.
// Beyond that: ./intl_numx.ts (NumberFormat's currency / unit styles and notations, NumberFormat and PluralRules in other
// locales), ./intl_rel.ts (ListFormat, RelativeTimeFormat), ./intl_segmenter.ts, ./datefmt_en_gb.ts, ./datefmt_iso.ts:
// each loaded only when the program text names what it adds (src/nodelib.rs ON_DEMAND_BY), so pi does not carry them.
import { defineEcmaGlobal } from "./globals.ts";
import { DateFormat, makeDateFormat, checkDateLocale, formatDate, timeOf, resolvedDateOptions } from "./datefmt.ts";

declare function __tsn2_unsupported(what: string): never;
declare function __tsn2_icu_default_en_us(): boolean;
declare function __tsn2_icu_number(x: number, opt: number[]): string;
declare function __tsn2_icu_locale(op: number, s: string): string;
declare function __tsn2_icu_collate(a: string, b: string, strength: number): number;

// ---- locales ----
// The locale a constructor resolves to: undefined → the default (en-US), "en" / "en-US" (any case) → itself, a list →
// its first element. what: the API name for the refusal message.
export function resolveLocale(locales: unknown, what: string): string {
  let l: unknown = locales;
  if (Array.isArray(l)) {
    if (l.length === 0) l = undefined;
    else if (l.length === 1) l = l[0];
    else return __tsn2_unsupported(what + " with a list of several locales");
  }
  if (l === undefined) {
    if (!__tsn2_icu_default_en_us()) __tsn2_unsupported(what + " in a default language other than en-US (LC_ALL / LC_MESSAGES / LANG): only en data is shipped");
    return "en-US";
  }
  if (typeof l !== "string") {
    if (l === null) throw new TypeError("Cannot convert undefined or null to object");
    return __tsn2_unsupported(what + " with a locale that is not a string");
  }
  const low = l.toLowerCase();
  if (low === "en-us") return "en-US";
  if (low === "en") return "en";
  // a well-formed tag whose language is a 5-8 letter subtag ("generic", fast-levenshtein): no such language has data, so the
  // default locale answers (as in Node)
  if (l.length >= 5 && l.length <= 8) {
    let alpha = true;
    for (let i = 0; i < l.length; i++) {
      const c = low.charCodeAt(i);
      if (c < 97 || c > 122) alpha = false;
    }
    if (alpha) {
      if (!__tsn2_icu_default_en_us()) __tsn2_unsupported(what + " in a default language other than en-US (LC_ALL / LC_MESSAGES / LANG): only en data is shipped");
      return "en-US";
    }
  }
  if (canon(l, 0) === "") throw new RangeError("Incorrect locale information provided");
  return __tsn2_unsupported(what + ' for the locale "' + l + '": only en data is shipped (en, en-US)');
}

// options argument: undefined → {}, null → TypeError, a primitive → its wrapper (no own options)
export function optionsOf(options: unknown): Record<string, unknown> {
  if (options === undefined) return {};
  if (options === null) throw new TypeError("Cannot convert undefined or null to object");
  if (typeof options !== "object" && typeof options !== "function") return {};
  return options as Record<string, unknown>;
}

// GetOption for a string option: undefined → def; otherwise ToString, which must be one of names
export function stringOption(o: Record<string, unknown>, prop: string, names: string[], def: string, ctor: string): string {
  const v = o[prop];
  if (v === undefined) return def;
  const s = String(v);
  if (names.indexOf(s) < 0) throw new RangeError("Value " + s + " out of range for " + ctor + " options property " + prop);
  return s;
}
// GetNumberOption: undefined → def; otherwise ToNumber in lo..hi (floor), else RangeError
export function numberOption(o: Record<string, unknown>, prop: string, lo: number, hi: number, def: number): number {
  const v = o[prop];
  if (v === undefined) return def;
  const n = Number(v);
  if (!(n >= lo && n <= hi)) throw new RangeError(prop + " value is out of range.");
  return Math.floor(n);
}
function booleanOption(o: Record<string, unknown>, prop: string): boolean | undefined {
  const v = o[prop];
  return v === undefined ? undefined : !!v;
}

// A built-in Intl constructor that can also be called without `new` (Intl.NumberFormat(...), as in Node): the class
// holds the implementation, the returned function makes its instances and shares its prototype.
function callableCtor(name: string, make: (a: unknown, b: unknown) => object, proto: object): Function {
  const f = function (this: unknown, a?: unknown, b?: unknown): object { return make(a, b); };
  Object.defineProperty(f, "name", { value: name });
  Object.defineProperty(f, "length", { value: 0 });
  (f as unknown as { prototype: object }).prototype = proto;
  Object.defineProperty(proto, "constructor", { value: f, writable: true, enumerable: false, configurable: true });
  Object.defineProperty(proto, Symbol.toStringTag, { value: "Intl." + name, writable: false, enumerable: false, configurable: true });
  return f;
}

// ---- Intl.NumberFormat ----
// Option checking, defaults and resolvedOptions follow ECMA-402; rounding and formatting are icu4x's (fixed_decimal +
// icu_decimal, en data). Supported: style "decimal" / "percent"; minimumIntegerDigits, minimum/maximumFractionDigits,
// minimum/maximumSignificantDigits, roundingMode (nine kinds), useGrouping, signDisplay, trailingZeroDisplay; format,
// resolvedOptions. Refused: "currency" / "unit" styles, notation other than "standard", roundingPriority other than
// "auto", roundingIncrement other than 1, numberingSystem other than "latn"; formatToParts / formatRange; formatting
// BigInts and numeric strings.
export const ROUNDING: string[] = ["ceil", "floor", "expand", "trunc", "halfCeil", "halfFloor", "halfExpand", "halfTrunc", "halfEven"];
export const SIGNS: string[] = ["auto", "always", "exceptZero", "negative", "never"];
const NF = "Intl.NumberFormat";

// ./intl_numx.ts, when loaded, makes and formats every NumberFormat (numx: its constructor, format and resolvedOptions)
export type NumX = {
  init: (nf: NumberFormatImpl, locales: unknown, options: unknown) => void;
  format: (nf: NumberFormatImpl, x: number) => string;
  resolved: (nf: NumberFormatImpl) => Record<string, unknown>;
};
let numx: NumX | undefined = undefined;
export function setNumX(x: NumX): void {
  numx = x;
}

export class NumberFormatImpl {
  __locale: string;
  __style: string;
  __minInt: number;
  __minFrac: number;
  __maxFrac: number;
  __minSig: number; // 0: fraction digits decide
  __maxSig: number;
  __grouping: string; // "always" | "auto" | "min2" | "" (no grouping)
  __sign: string;
  __rounding: string;
  __tzd: string;
  __opt: number[];
  __bound: ((x?: unknown) => string) | undefined;
  __x: unknown; // ./intl_numx.ts's own state (undefined: an en decimal / percent formatter made here)

  constructor(locales: unknown, options: unknown) {
    this.__x = undefined;
    if (numx !== undefined) {
      numx.init(this, locales, options);
      this.__bound = undefined;
      return;
    }
    this.__locale = resolveLocale(locales, NF);
    const o = optionsOf(options);
    stringOption(o, "localeMatcher", ["lookup", "best fit"], "best fit", NF);
    const ns = o.numberingSystem;
    if (ns !== undefined && String(ns) !== "latn") __tsn2_unsupported(NF + ' with numberingSystem "' + String(ns) + '" (only latn)');
    const style = stringOption(o, "style", ["decimal", "percent", "currency", "unit"], "decimal", NF);
    if (style === "currency") {
      if (o.currency === undefined) throw new TypeError("Currency code is required with currency style.");
      __tsn2_unsupported(NF + ' with style "currency"');
    }
    if (style === "unit") {
      if (o.unit === undefined) throw new TypeError("Unit is required with unit style.");
      __tsn2_unsupported(NF + ' with style "unit"');
    }
    this.__style = style;
    const notation = stringOption(o, "notation", ["standard", "scientific", "engineering", "compact"], "standard", NF);
    if (notation !== "standard") __tsn2_unsupported(NF + ' with notation "' + notation + '" (only standard)');
    // digit options (ECMA-402 SetNumberFormatDigitOptions; notation standard)
    const minInt = numberOption(o, "minimumIntegerDigits", 1, 21, 1);
    const ri = o.roundingIncrement;
    if (ri !== undefined && Number(ri) !== 1) __tsn2_unsupported(NF + " with roundingIncrement other than 1");
    this.__rounding = stringOption(o, "roundingMode", ROUNDING, "halfExpand", NF);
    const rp = stringOption(o, "roundingPriority", ["auto", "morePrecision", "lessPrecision"], "auto", NF);
    if (rp !== "auto") __tsn2_unsupported(NF + ' with roundingPriority "' + rp + '" (only auto)');
    this.__tzd = stringOption(o, "trailingZeroDisplay", ["auto", "stripIfInteger"], "auto", NF);
    const defMax = style === "percent" ? 0 : 3;
    this.__minInt = minInt;
    this.__minSig = 0;
    this.__maxSig = 0;
    this.__minFrac = 0;
    this.__maxFrac = defMax;
    if (o.minimumSignificantDigits !== undefined || o.maximumSignificantDigits !== undefined) {
      const lo = numberOption(o, "minimumSignificantDigits", 1, 21, 1);
      const hi = numberOption(o, "maximumSignificantDigits", lo, 21, 21);
      this.__minSig = lo;
      this.__maxSig = hi;
    } else if (o.minimumFractionDigits !== undefined || o.maximumFractionDigits !== undefined) {
      let lo = numberOption(o, "minimumFractionDigits", 0, 100, -1);
      let hi = numberOption(o, "maximumFractionDigits", 0, 100, -1);
      if (lo < 0) lo = Math.min(0, hi);
      else if (hi < 0) hi = Math.max(defMax, lo);
      else if (lo > hi) throw new RangeError("maximumFractionDigits value is out of range.");
      this.__minFrac = lo;
      this.__maxFrac = hi;
    }
    // useGrouping: true → "always", a falsy value → none; "true" / "false" count as not given (ECMA-402 2023)
    const ug = o.useGrouping;
    let g = "auto";
    if (ug === true) g = "always";
    else if (ug !== undefined && !ug) g = "";   // (false, and every other falsy value: 0, null, "", NaN)
    else if (ug === "always" || ug === "auto" || ug === "min2") g = ug;
    else if (ug !== undefined && ug !== "true" && ug !== "false") throw new RangeError("Value " + String(ug) + " out of range for " + NF + " options property useGrouping");
    this.__grouping = g;
    this.__sign = stringOption(o, "signDisplay", SIGNS, "auto", NF);
    const ridx = ROUNDING.indexOf(this.__rounding);
    const sidx = SIGNS.indexOf(this.__sign);
    const gidx = g === "always" ? 0 : g === "min2" ? 1 : g === "" ? 2 : 3;
    // the order of NOPT in icu/src/lib.rs
    this.__opt = [minInt, this.__minFrac, this.__maxFrac, this.__minSig, this.__maxSig, ridx, gidx, sidx, style === "percent" ? 2 : 0, this.__tzd === "stripIfInteger" ? 1 : 0];
    this.__bound = undefined;
  }

  __format(value: unknown): string {
    if (typeof value === "bigint") return __tsn2_unsupported(NF + ".prototype.format of a BigInt");
    if (typeof value === "string") return __tsn2_unsupported(NF + ".prototype.format of a string (exact decimal)");
    const x = value === undefined ? NaN : Number(value);
    if (this.__x !== undefined) return numx!.format(this, x);
    const s = __tsn2_icu_number(x, this.__opt);
    return this.__style === "percent" ? s + "%" : s;
  }

  // a getter returning a function bound to this formatter (arr.map(nf.format) works, as in Node)
  get format(): (x?: unknown) => string {
    if (!(this instanceof NumberFormatImpl)) throw new TypeError("Method get Intl.NumberFormat.prototype.format called on incompatible receiver " + String(this));
    if (this.__bound === undefined) {
      const self = this;
      this.__bound = (x?: unknown): string => self.__format(x);
    }
    return this.__bound;
  }

  formatToParts(_value?: unknown): unknown {
    return __tsn2_unsupported(NF + ".prototype.formatToParts");
  }

  // field order as in Node; absent fields are left out
  resolvedOptions(): Record<string, unknown> {
    if (this.__x !== undefined) return numx!.resolved(this);
    const sig = this.__maxSig > 0;
    const g = this.__grouping;
    const r: Record<string, unknown> = {
      locale: this.__locale,
      numberingSystem: "latn",
      style: this.__style,
      minimumIntegerDigits: this.__minInt,
    };
    if (sig) {
      r.minimumSignificantDigits = this.__minSig;
      r.maximumSignificantDigits = this.__maxSig;
    } else {
      r.minimumFractionDigits = this.__minFrac;
      r.maximumFractionDigits = this.__maxFrac;
    }
    r.useGrouping = g === "always" ? "always" : g === "min2" ? "min2" : g === "" ? false : "auto";
    r.notation = "standard";
    r.signDisplay = this.__sign;
    r.roundingIncrement = 1;
    r.roundingMode = this.__rounding;
    r.roundingPriority = "auto";
    r.trailingZeroDisplay = this.__tzd;
    return r;
  }
}
const NumberFormat = callableCtor("NumberFormat", (a, b) => new NumberFormatImpl(a, b), NumberFormatImpl.prototype);

// ---- Intl.Collator (and localeCompare's arguments) ----
// The root collation (CLDR "en" has no tailoring) at the strength the sensitivity asks for: base 1, accent 2, variant 3.
// numeric: digit runs compare by their value (icu4x's numeric ordering).
// Refused: sensitivity "case" (a case level without accents), usage "search", caseFirst, ignorePunctuation.
const CO = "Intl.Collator";
class CollatorImpl {
  __locale: string;
  __sensitivity: string;
  __strength: number;
  __numeric: boolean;
  __bound: ((a: unknown, b: unknown) => number) | undefined;
  constructor(locales: unknown, options: unknown) {
    this.__locale = resolveLocale(locales, CO);
    const o = optionsOf(options);
    const usage = stringOption(o, "usage", ["sort", "search"], "sort", CO);
    if (usage !== "sort") __tsn2_unsupported(CO + ' with usage "search"');
    stringOption(o, "localeMatcher", ["lookup", "best fit"], "best fit", CO);
    const col = o.collation;
    if (col !== undefined && String(col) !== "default") __tsn2_unsupported(CO + ' with collation "' + String(col) + '"');
    this.__numeric = booleanOption(o, "numeric") === true;
    const cf = stringOption(o, "caseFirst", ["upper", "lower", "false"], "false", CO);
    if (cf !== "false") __tsn2_unsupported(CO + ' with caseFirst "' + cf + '"');
    this.__sensitivity = stringOption(o, "sensitivity", ["base", "accent", "case", "variant"], "variant", CO);
    if (this.__sensitivity === "case") __tsn2_unsupported(CO + ' with sensitivity "case"');
    if (booleanOption(o, "ignorePunctuation") === true) __tsn2_unsupported(CO + " with ignorePunctuation: true");
    this.__strength = this.__sensitivity === "base" ? 1 : this.__sensitivity === "accent" ? 2 : 3;
    this.__bound = undefined;
  }
  get compare(): (a: unknown, b: unknown) => number {
    if (!(this instanceof CollatorImpl)) throw new TypeError("Method get Intl.Collator.prototype.compare called on incompatible receiver " + String(this));
    if (this.__bound === undefined) {
      const st = this.__strength + (this.__numeric ? 16 : 0);
      this.__bound = (a: unknown, b: unknown): number => __tsn2_icu_collate(String(a), String(b), st);
    }
    return this.__bound;
  }
  resolvedOptions(): Record<string, unknown> {
    return { locale: this.__locale, usage: "sort", sensitivity: this.__sensitivity, ignorePunctuation: false, collation: "default", numeric: this.__numeric, caseFirst: "false" };
  }
}
const Collator = callableCtor("Collator", (a, b) => new CollatorImpl(a, b), CollatorImpl.prototype);

// ---- Intl.PluralRules (en: the plural categories are the same for every en locale) ----
// The operands come from the number as the digit options round and show it (a NumberFormat without grouping): cardinal
// "one" when the integer part is 1 and no fraction digit is shown, else "other"; ordinal one / two / few for n % 10 = 1 / 2 / 3
// but not n % 100 = 11 / 12 / 13. Every en plural range is "other". Other languages are refused (no data).
const PR = "Intl.PluralRules";
export const DIGIT_OPTIONS = ["minimumIntegerDigits", "minimumFractionDigits", "maximumFractionDigits", "minimumSignificantDigits", "maximumSignificantDigits", "roundingIncrement", "roundingMode", "roundingPriority", "trailingZeroDisplay"];
export function enOnly(locales: unknown, what: string): string {
  if (locales === undefined) return resolveLocale(undefined, what);
  for (const t of getCanonicalLocales(locales)) {
    if (t === "en" || t.startsWith("en-")) return "en";
    return __tsn2_unsupported(what + ' for the locale "' + t + '": only en data is shipped');
  }
  return resolveLocale(undefined, what);
}
class PluralRulesImpl {
  __locale: string;
  __type: string;
  __nf: NumberFormatImpl;
  constructor(locales: unknown, options: unknown) {
    this.__locale = enOnly(locales, PR);
    const o = optionsOf(options);
    stringOption(o, "localeMatcher", ["lookup", "best fit"], "best fit", PR);
    this.__type = stringOption(o, "type", ["cardinal", "ordinal"], "cardinal", PR);
    stringOption(o, "roundingMode", ROUNDING, "halfExpand", PR);
    stringOption(o, "roundingPriority", ["auto", "morePrecision", "lessPrecision"], "auto", PR);
    stringOption(o, "trailingZeroDisplay", ["auto", "stripIfInteger"], "auto", PR);
    const d: Record<string, unknown> = { useGrouping: false };
    for (const k of DIGIT_OPTIONS) if (o[k] !== undefined) d[k] = o[k];
    this.__nf = new NumberFormatImpl("en", d);
  }
  resolvedOptions(): Record<string, unknown> {
    const n = this.__nf.resolvedOptions();
    const r: Record<string, unknown> = { locale: this.__locale, type: this.__type, minimumIntegerDigits: n.minimumIntegerDigits };
    if (n.minimumSignificantDigits !== undefined) {
      r.minimumSignificantDigits = n.minimumSignificantDigits;
      r.maximumSignificantDigits = n.maximumSignificantDigits;
    } else {
      r.minimumFractionDigits = n.minimumFractionDigits;
      r.maximumFractionDigits = n.maximumFractionDigits;
    }
    r.pluralCategories = this.__type === "cardinal" ? ["one", "other"] : ["one", "two", "few", "other"];
    r.roundingIncrement = n.roundingIncrement;
    r.roundingMode = n.roundingMode;
    r.roundingPriority = n.roundingPriority;
    r.trailingZeroDisplay = n.trailingZeroDisplay;
    return r;
  }
  select(value?: unknown): string {
    if (!(this instanceof PluralRulesImpl)) throw new TypeError("Method Intl.PluralRules.prototype.select called on incompatible receiver " + String(this));
    if (typeof value === "bigint") throw new TypeError("Cannot convert a BigInt value to a number");
    const x = Number(value);
    if (!isFinite(x)) return "other";
    let s = this.__nf.__format(x);
    if (s.charCodeAt(0) === 45) s = s.slice(1);   // "-"
    const dot = s.indexOf(".");
    const i = Number(dot < 0 ? s : s.slice(0, dot));
    const v = dot < 0 ? 0 : s.length - dot - 1;
    if (this.__type === "cardinal") return i === 1 && v === 0 ? "one" : "other";
    const n = Number(s);
    if (n % 10 === 1 && n % 100 !== 11) return "one";
    if (n % 10 === 2 && n % 100 !== 12) return "two";
    if (n % 10 === 3 && n % 100 !== 13) return "few";
    return "other";
  }
  selectRange(start: unknown, end: unknown): string {
    if (!(this instanceof PluralRulesImpl)) throw new TypeError("Method Intl.PluralRules.prototype.selectRange called on incompatible receiver " + String(this));
    if (start === undefined) throw new TypeError("Invalid startRange : undefined");
    if (end === undefined) throw new TypeError("Invalid endRange : undefined");
    const a = Number(start), b = Number(end);
    if (a !== a) throw new RangeError("Invalid startRange : NaN");
    if (b !== b) throw new RangeError("Invalid endRange : NaN");
    return "other";
  }
}
const PluralRules = function (this: unknown, a?: unknown, b?: unknown): object {
  if (new.target === undefined) throw new TypeError("Constructor Intl.PluralRules requires 'new'");
  return new PluralRulesImpl(a, b);
};
Object.defineProperty(PluralRules, "name", { value: "PluralRules" });
Object.defineProperty(PluralRules, "length", { value: 0 });
(PluralRules as unknown as { prototype: object }).prototype = PluralRulesImpl.prototype;
Object.defineProperty(PluralRulesImpl.prototype, "constructor", { value: PluralRules, writable: true, enumerable: false, configurable: true });
Object.defineProperty(PluralRulesImpl.prototype, Symbol.toStringTag, { value: "Intl.PluralRules", writable: false, enumerable: false, configurable: true });

// Intl.<constructor>.supportedLocalesOf(locales, options): the requested tags (canonical) that have data. Node (full ICU)
// has data for every CLDR language; here en has, any other language is refused (its answer would have to be Node's).
export function supportedLocalesOf(name: string): Function {
  const f = function (locales?: unknown, options?: unknown): string[] {
    const tags = getCanonicalLocales(locales);
    if (options !== undefined) stringOption(optionsOf(options), "localeMatcher", ["lookup", "best fit"], "best fit", "Intl." + name + ".supportedLocalesOf");
    for (const t of tags) {
      if (t !== "en" && !t.startsWith("en-")) __tsn2_unsupported("Intl." + name + '.supportedLocalesOf of the locale "' + t + '": only en data is shipped');
    }
    return tags;
  };
  Object.defineProperty(f, "name", { value: "supportedLocalesOf" });
  Object.defineProperty(f, "length", { value: 1 });
  return f;
}

// ---- Intl.Locale, Intl.getCanonicalLocales ----
// Parsing, canonicalization (aliases, iw → he, en-US-POSIX → en-US-u-va-posix, ...) and maximize / minimize (likely
// subtags) are icu4x's (CLDR data); each property is read off the canonical tag. Refused: the options argument, and the
// few tags where icu4x and ICU4C differ.
export function canon(tag: string, op: number): string {
  const c = __tsn2_icu_locale(op, tag);
  if (c === "?") __tsn2_unsupported("Intl.Locale: " + (op === 0 ? "canonicalizing" : op === 1 ? "maximize of" : "minimize of") + ' the tag "' + tag + '" (icu4x and ICU differ: -t- extension, -u-tz, und with script / region)');
  return c;
}
function canonOrThrow(tag: string, op: number): string {
  const c = canon(tag, op);
  if (c === "") throw new RangeError("Incorrect locale information provided");
  return c;
}
// the length of the base part (language-script-region-variants) of a canonical tag: up to the first singleton
function baseLen(tag: string): number {
  let i = 0;
  while (true) {
    const j = tag.indexOf("-", i);
    const end = j < 0 ? tag.length : j;
    if (end - i === 1 && i > 0) return i - 1;
    if (j < 0) return tag.length;
    i = j + 1;
  }
}
// the value of a -u- keyword: undefined when absent, "" when present without a value
function keyword(tag: string, key: string): string | undefined {
  const parts = tag.split("-");
  let inU = false;
  for (let i = 0; i < parts.length; i++) {
    const p = parts[i];
    if (p.length === 1) {
      if (inU) return undefined;
      inU = p === "u";
      if (p === "x") return undefined;
      continue;
    }
    if (inU && p === key) {
      const vals: string[] = [];
      for (let k = i + 1; k < parts.length && parts[k].length > 2; k++) vals.push(parts[k]);
      return vals.join("-");
    }
  }
  return undefined;
}

class LocaleImpl {
  __tag: string;
  constructor(tag: unknown, options: unknown) {
    if (options !== undefined) __tsn2_unsupported("new Intl.Locale with options");
    if (tag instanceof LocaleImpl) { this.__tag = tag.__tag; return; }
    if (typeof tag !== "string" && (typeof tag !== "object" || tag === null)) throw new TypeError("First argument to Intl.Locale constructor can't be empty or missing");
    const s = String(tag);
    if (s === "") throw new RangeError("First argument to Intl.Locale constructor can't be empty or missing");
    this.__tag = canonOrThrow(s, 0);
  }
  toString(): string { return this.__tag; }
  toJSON(): string { return this.__tag; }
  // Node (V8 + ICU) writes the POSIX variant of baseName as -u-va-posix
  get baseName(): string {
    const b = this.__tag.slice(0, baseLen(this.__tag));
    return keyword(this.__tag, "va") === "posix" ? b + "-u-va-posix" : b;
  }
  get language(): string | undefined {
    const l = this.__tag.split("-")[0];
    return l === "und" ? undefined : l;
  }
  get script(): string | undefined {
    const ps = this.__tag.slice(0, baseLen(this.__tag)).split("-");
    for (let i = 1; i < ps.length; i++) if (ps[i].length === 4 && !(ps[i].charCodeAt(0) >= 48 && ps[i].charCodeAt(0) <= 57)) return ps[i];
    return undefined;
  }
  get region(): string | undefined {
    const ps = this.__tag.slice(0, baseLen(this.__tag)).split("-");
    for (let i = 1; i < ps.length && i <= 2; i++) {
      const p = ps[i];
      if (p.length === 2 || (p.length === 3 && p.charCodeAt(0) >= 48 && p.charCodeAt(0) <= 57)) return p;
    }
    return undefined;
  }
  get calendar(): string | undefined { return keyword(this.__tag, "ca"); }
  get collation(): string | undefined { return keyword(this.__tag, "co"); }
  get hourCycle(): string | undefined { return keyword(this.__tag, "hc"); }
  get caseFirst(): string | undefined { return keyword(this.__tag, "kf"); }
  get numberingSystem(): string | undefined { return keyword(this.__tag, "nu"); }
  get numeric(): boolean {
    const v = keyword(this.__tag, "kn");
    return v === "" || v === "true";
  }
  maximize(): LocaleImpl { return new LocaleImpl(canonOrThrow(this.__tag, 1), undefined); }
  minimize(): LocaleImpl { return new LocaleImpl(canonOrThrow(this.__tag, 2), undefined); }
}
Object.defineProperty(LocaleImpl.prototype, Symbol.toStringTag, { value: "Intl.Locale", writable: false, enumerable: false, configurable: true });
Object.defineProperty(LocaleImpl, "name", { value: "Locale" });

export function getCanonicalLocales(locales?: unknown): string[] {
  if (locales === undefined) return [];
  const list: unknown[] = typeof locales === "string" || locales instanceof LocaleImpl ? [locales] : Array.from(optionsOf(locales) as unknown as ArrayLike<unknown>);
  const out: string[] = [];
  for (const l of list) {
    if (typeof l !== "string" && (typeof l !== "object" || l === null)) throw new TypeError("Language ID should be string or object.");
    const c = l instanceof LocaleImpl ? l.__tag : canonOrThrow(String(l), 0);
    if (out.indexOf(c) < 0) out.push(c);
  }
  return out;
}

// ---- Intl.DateTimeFormat (en-US; ./datefmt.ts) ----
class DateTimeFormatImpl {
  __f: DateFormat;
  __bound: ((d?: unknown) => string) | undefined;
  constructor(locales: unknown, options: unknown) {
    this.__f = makeDateFormat(locales, options, 0, 1);
    this.__bound = undefined;
  }
  get format(): (d?: unknown) => string {
    if (!(this instanceof DateTimeFormatImpl)) throw new TypeError("Method get Intl.DateTimeFormat.prototype.format called on incompatible receiver " + String(this));
    if (this.__bound === undefined) {
      const f = this.__f;
      this.__bound = (d?: unknown): string => {
        checkDateLocale(f);
        return formatDate(f, timeOf(d), null);
      };
    }
    return this.__bound;
  }
  formatToParts(d?: unknown): { type: string; value: string }[] {
    checkDateLocale(this.__f);
    const flat: string[] = [];
    formatDate(this.__f, timeOf(d), flat);
    const out: { type: string; value: string }[] = [];
    for (let i = 0; i < flat.length; i += 2) out.push({ type: flat[i], value: flat[i + 1] });
    return out;
  }
  formatRange(_a?: unknown, _b?: unknown): string {
    if (this instanceof DateTimeFormatImpl) checkDateLocale(this.__f);
    return __tsn2_unsupported("Intl.DateTimeFormat.prototype.formatRange");
  }
  formatRangeToParts(_a?: unknown, _b?: unknown): { type: string; value: string; source: string }[] {
    if (this instanceof DateTimeFormatImpl) checkDateLocale(this.__f);
    return __tsn2_unsupported("Intl.DateTimeFormat.prototype.formatRangeToParts");
  }
  resolvedOptions(): Record<string, unknown> {
    return resolvedDateOptions(this.__f);
  }
}
const DateTimeFormat = callableCtor("DateTimeFormat", (a, b) => new DateTimeFormatImpl(a, b), DateTimeFormatImpl.prototype);

// ---- what is not implemented yet: refused when used. Intl.Segmenter is replaced by internal/intl_segmenter.ts, loaded
// when the program text names Segmenter (it links the word dictionaries) ----
function notYet(name: string): Function {
  const f = function (): never { return __tsn2_unsupported("Intl." + name); };
  Object.defineProperty(f, "name", { value: name });
  return f;
}

export const Intl: Record<string, unknown> = {};
for (const [k, v] of [
  ["NumberFormat", NumberFormat], ["Collator", Collator], ["Locale", LocaleImpl], ["getCanonicalLocales", getCanonicalLocales],
  ["DateTimeFormat", DateTimeFormat], ["Segmenter", notYet("Segmenter (reached without the name Segmenter in the program text)")], ["PluralRules", PluralRules],
  ["RelativeTimeFormat", notYet("RelativeTimeFormat")], ["ListFormat", notYet("ListFormat")], ["DisplayNames", notYet("DisplayNames")],
  ["DurationFormat", notYet("DurationFormat")], ["supportedValuesOf", notYet("supportedValuesOf")],
] as [string, unknown][]) {
  Object.defineProperty(Intl, k, { value: v, writable: true, enumerable: false, configurable: true });
}
for (const [k, v] of [["NumberFormat", NumberFormat], ["Collator", Collator], ["DateTimeFormat", DateTimeFormat], ["PluralRules", PluralRules]] as [string, Function][]) {
  Object.defineProperty(v, "supportedLocalesOf", { value: supportedLocalesOf(k), writable: true, enumerable: false, configurable: true });
}
Object.defineProperty(Intl, Symbol.toStringTag, { value: "Intl", writable: false, enumerable: false, configurable: true });
defineEcmaGlobal("Intl", Intl);

// ---- the locale-sensitive methods with arguments: through the same data ----
const numberToLocale = Number.prototype.toLocaleString;   // the built-in en-US default (rt/tsn2_lib2.h)
const dateToLocale = [Date.prototype.toLocaleString, Date.prototype.toLocaleDateString, Date.prototype.toLocaleTimeString];   // rt/tsn2_date.h
// Date.prototype.toLocale{,Date,Time}String(locales, options): kind 0 / 1 / 2 (ECMA-402: required any / date / time,
// defaults all / date / time); without arguments the built-in en-US default
function dateLocale(d: unknown, kind: number, locales: unknown, options: unknown): string {
  if (!(d instanceof Date)) throw new TypeError("this is not a Date object.");
  if (locales === undefined && options === undefined) return dateToLocale[kind].call(d);
  const t = d.getTime();
  if (t !== t) return "Invalid Date";
  return formatDate(makeDateFormat(locales, options, kind, kind === 0 ? 3 : kind), t, null);
}
const dateMethods = {
  toLocaleString(this: unknown, locales?: unknown, options?: unknown): string { return dateLocale(this, 0, locales, options); },
  toLocaleDateString(this: unknown, locales?: unknown, options?: unknown): string { return dateLocale(this, 1, locales, options); },
  toLocaleTimeString(this: unknown, locales?: unknown, options?: unknown): string { return dateLocale(this, 2, locales, options); },
};
// (named reads, direct calls: defineProperty on a function read by a computed key is an unknown target for the solver)
function defDateMethod(k: string, fn: Function): void {
  Object.defineProperty(fn, "length", { value: 0 });
  Object.defineProperty(Date.prototype, k, { value: fn, writable: true, enumerable: false, configurable: true });
}
defDateMethod("toLocaleString", dateMethods.toLocaleString);
defDateMethod("toLocaleDateString", dateMethods.toLocaleDateString);
defDateMethod("toLocaleTimeString", dateMethods.toLocaleTimeString);
const methods = {
  localeCompare(this: unknown, that: unknown, locales?: unknown, options?: unknown): number {
    if (this === undefined || this === null) throw new TypeError("String.prototype.localeCompare called on null or undefined");
    const a = String(this), b = String(that);
    if (locales === undefined && options === undefined) return __tsn2_icu_collate(a, b, 3);
    return new CollatorImpl(locales, options).compare(a, b);
  },
  toLocaleString(this: unknown, locales?: unknown, options?: unknown): string {
    if (locales === undefined && options === undefined) return numberToLocale.call(this);
    let x: unknown = this;
    if (typeof x !== "number") {
      if (x instanceof Number) x = x.valueOf();
      else throw new TypeError("Number.prototype.toLocaleString requires that 'this' be a Number");
    }
    return new NumberFormatImpl(locales, options).__format(x);
  },
};
Object.defineProperty(methods.localeCompare, "length", { value: 1 });
Object.defineProperty(methods.toLocaleString, "length", { value: 0 });
Object.defineProperty(String.prototype, "localeCompare", { value: methods.localeCompare, writable: true, enumerable: false, configurable: true });
Object.defineProperty(Number.prototype, "toLocaleString", { value: methods.toLocaleString, writable: true, enumerable: false, configurable: true });
