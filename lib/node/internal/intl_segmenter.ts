// Intl.Segmenter: loaded when a program's text names `Segmenter` (src/nodelib.rs ON_DEMAND), because its natives
// (rt/tsn2_icuseg.h, v1's rules and tables) link icu's word dictionaries. Ported from v1's lib/classes/segmenter.ts.
// Supported: granularity "grapheme" (default) and "word" (isWordLike); segment(s) is iterable (for...of, spread,
// Array.from) and has containing(i); resolvedOptions. Refused: "sentence"; locales other than en / en-US (ICU tailors
// words for a few languages).
import { Intl, resolveLocale, optionsOf, stringOption } from "./intl.ts";

declare function __tsn2_unsupported(what: string): never;
declare function __tsn2_icuseg_marks(s: string, mode: number): number[];

declare function __tsn2_icuseg_iter(next: unknown, step: unknown): void;

const SG = "Intl.Segmenter";

class Segmenter {
  __locale: string;
  __word: boolean;
  constructor(locales?: unknown, options?: unknown) {
    this.__locale = resolveLocale(locales, SG);
    const o = optionsOf(options);
    stringOption(o, "localeMatcher", ["lookup", "best fit"], "best fit", SG);
    const g = stringOption(o, "granularity", ["grapheme", "word", "sentence"], "grapheme", SG);
    if (g === "sentence") __tsn2_unsupported(SG + ' with granularity "sentence"');
    this.__word = g === "word";
  }
  segment(input: unknown): Segments {
    return new Segments(String(input), this.__word);
  }
  resolvedOptions(): Record<string, unknown> {
    return { locale: this.__locale, granularity: this.__word ? "word" : "grapheme" };
  }
}

// marks: each segment's start (code units) * 2, + 1 when word-like; the last is the length * 2
function marksOf(input: string, word: boolean): number[] {
  const m = __tsn2_icuseg_marks(input, word ? 1 : 0);
  if (m.length === 1 && m[0] === -1) __tsn2_unsupported(SG + ": a dictionary engine for this text in word mode");
  return m;
}
function dataAt(input: string, word: boolean, m: number[], k: number, project: boolean): Record<string, unknown> | string {
  const a = Math.floor(m[k] / 2);
  const b = Math.floor(m[k + 1] / 2);
  const segment = input.slice(a, b);
  // Preserve the extra marks read even when the caller uses only the text.
  const isWordLike = word && m[k] % 2 === 1;
  if (project && typeof segment === "string") return segment;
  if (word) return { segment, index: a, input, isWordLike };
  return { segment, index: a, input };
}

class Segments {
  __input: string;
  __word: boolean;
  __m: number[];
  constructor(input: string, word: boolean) {
    this.__input = input;
    this.__word = word;
    this.__m = marksOf(input, word);
  }
  containing(codeUnitIndex?: unknown): Record<string, unknown> | undefined {
    const n = codeUnitIndex === undefined ? 0 : Math.trunc(Number(codeUnitIndex));
    const i = n !== n ? 0 : n;
    if (!(i >= 0 && i < this.__input.length)) return undefined;
    const m = this.__m;
    let lo = 0;
    let hi = m.length - 1; // m[lo] / 2 <= i < m[hi] / 2
    while (hi - lo > 1) {
      const mid = (lo + hi) >> 1;
      if (Math.floor(m[mid] / 2) <= i) lo = mid;
      else hi = mid;
    }
    return dataAt(this.__input, this.__word, m, lo, false) as Record<string, unknown>;
  }
  [Symbol.iterator](): SegmentIterator {
    return new SegmentIterator(this.__input, this.__word, this.__m);
  }
}

class SegmentIterator {
  __input: string;
  __word: boolean;
  __m: number[];
  __k: number;
  constructor(input: string, word: boolean, m: number[]) {
    this.__input = input;
    this.__word = word;
    this.__m = m;
    this.__k = 0;
  }
  next(): IteratorResult<Record<string, unknown>, undefined> {
    const d = stepSegment(this, false) as Record<string, unknown> | undefined;
    if (d === undefined) return { value: undefined, done: true };
    return { value: d, done: false };
  }
  [Symbol.iterator](): SegmentIterator {
    return this;
  }
}

// The runtime can skip the public result wrapper when it consumes next itself.
// Only undefined means done, including when a modified input.slice returns
// undefined (in that case dataAt still builds a record).
function stepSegment(it: SegmentIterator, project: boolean): Record<string, unknown> | string | undefined {
  if (it.__k + 1 >= it.__m.length) return undefined;
  const d = dataAt(it.__input, it.__word, it.__m, it.__k, project);
  it.__k++;
  return d;
}
__tsn2_icuseg_iter(SegmentIterator.prototype.next, stepSegment);

Object.defineProperty(Segmenter, "name", { value: "Segmenter" });
Object.defineProperty(Segmenter.prototype, Symbol.toStringTag, { value: SG, writable: false, enumerable: false, configurable: true });
Object.defineProperty(SegmentIterator.prototype, Symbol.toStringTag, { value: "Segmenter String Iterator", writable: false, enumerable: false, configurable: true });
Object.defineProperty(Intl, "Segmenter", { value: Segmenter, writable: true, enumerable: false, configurable: true });
