// tsn:text — glyphs from the system's fonts, one at a time, for programs that lay out and draw their own text.
/// <reference path="./text.d.ts" />

declare function __tsn2_text_font(font: number, kind: number, px: number): boolean;
declare function __tsn2_text_metric(font: number, which: number): number;
declare function __tsn2_text_glyph(font: number, codepoint: number): ArrayBuffer | undefined;

export type FontKind = "mono" | "ui" | "ui-semibold" | "mono-semibold" | "ui-italic";
const KINDS: Record<string, number> = { mono: 0, ui: 1, "ui-semibold": 2, "mono-semibold": 3, "ui-italic": 4 };

export interface FontMetrics { ascent: number; descent: number; cell: number; padding: number }
export interface Glyph { advance: number; width: number; height: number; pixels: Uint8Array }

/** Bind a slot (0..15) to a system font at a size in pixels. */
export function setFont(slot: number, kind: FontKind, px: number): FontMetrics {
  if (!__tsn2_text_font(slot, KINDS[kind] ?? 0, px)) throw new RangeError("tsn:text: bad font slot or size");
  return {
    ascent: __tsn2_text_metric(slot, 0),
    descent: __tsn2_text_metric(slot, 1),
    cell: __tsn2_text_metric(slot, 2),
    padding: __tsn2_text_metric(slot, 3),
  };
}

/** One glyph: premultiplied white RGBA8, rows top first, in a box of ascent + descent plus the padding on every side. */
export function rasterize(slot: number, codepoint: number): Glyph {
  const ab = __tsn2_text_glyph(slot, codepoint);
  if (!ab) throw new RangeError("tsn:text: font slot not set");
  const dv = new DataView(ab);
  const width = dv.getUint32(8, true), height = dv.getUint32(12, true);
  return { advance: dv.getFloat64(0, true), width, height, pixels: new Uint8Array(ab, 16, width * height * 4) };
}
