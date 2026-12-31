declare module "tsn:text" {
  export type FontKind = "mono" | "ui" | "ui-semibold" | "mono-semibold" | "ui-italic";
  export interface FontMetrics { ascent: number; descent: number; cell: number; padding: number }
  export interface Glyph { advance: number; width: number; height: number; pixels: Uint8Array }
  /** Bind a slot (0..15) to a system font at a size in pixels. */
  export function setFont(slot: number, kind: FontKind, px: number): FontMetrics;
  /** One glyph: premultiplied white RGBA8, rows top first. */
  export function rasterize(slot: number, codepoint: number): Glyph;
}
