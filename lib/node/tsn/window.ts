// tsn:window — one native window whose content the program draws itself (pair it with tsn:gpu), and its input.
// macOS (AppKit) so far. tsn's event loop stays in charge: the native side ticks a descriptor the loop watches, and on
// each tick this module lets the system handle its events, hands the queued input to onEvent and, when a frame was
// asked for, calls onFrame.
/// <reference path="./window.d.ts" />

declare function __tsn2_win_open(width: number, height: number, title: string): number;
declare function __tsn2_win_fd(): number;
declare function __tsn2_win_pump(): number;
declare function __tsn2_win_event(out: unknown): number;
declare function __tsn2_win_event_text(): string;
declare function __tsn2_win_size(out: unknown): void;
declare function __tsn2_win_set_title(title: string): void;
declare function __tsn2_win_set_cursor(kind: number): void;
declare function __tsn2_win_copy(text: string): void;
declare function __tsn2_win_pick(folders: boolean, files: boolean): string;
declare function __tsn2_win_menus(spec: string): void;
declare function __tsn2_win_close(): void;
declare function __tsn2_win_move_by(dx: number, dy: number): void;
declare function __tsn2_win_dark(): boolean;
declare function __tsn2_win_set_appearance(mode: number): void;
declare function __tsn2_win_text_input(on: boolean, x: number, y: number, w: number, h: number): void;
declare function __tsn2_win_image(path: string, maxSide: number): ArrayBuffer | undefined;
declare function __tsn2_io_watch(fd: number, events: number, cb: (events: number) => void): number;
declare function __tsn2_io_unwatch(h: number): void;

export interface MenuItem { title: string; key?: string; id: number; checked?: boolean }
export interface Menu { title: string; items: Array<MenuItem | null> }

export type WindowEvent =
  | { type: "pointer"; kind: "move" | "down" | "up" | "leave"; x: number; y: number; button: number; clicks: number; mods: number }
  | { type: "wheel"; x: number; y: number; dx: number; dy: number; mods: number }
  | { type: "key"; key: string; mods: number; repeat: boolean }
  | { type: "menu"; id: number }
  | { type: "resize"; width: number; height: number; scale: number }
  | { type: "open"; path: string }
  | { type: "drop"; over: boolean }
  | { type: "appearance"; dark: boolean }
  | { type: "text"; text: string }
  | { type: "compose"; text: string; caret: number }
  | { type: "close" };

const POINTER_KINDS = ["move", "down", "up", "leave"] as const;
const CURSORS: Record<string, number> = { default: 0, pointer: 1, "col-resize": 2, text: 3, "row-resize": 4 };

let current: Window | null = null;

export class Window {
  /** The native layer to hand to tsn:gpu's open(). */
  readonly layer: number;
  /** Content size in pixels, and pixels per point. */
  width = 0;
  height = 0;
  scale = 1;
  /** Called for every input event; a frame is requested after each one. */
  onEvent: ((e: WindowEvent) => void) | null = null;
  /** Called when a frame was requested, with the time in milliseconds. */
  onFrame: ((timeMs: number) => void) | null = null;

  private watch = -1;
  private wantFrame = true;
  private readonly buf = new Float64Array(6);

  constructor(layer: number) {
    this.layer = layer;
    const size = new Float64Array(3);
    __tsn2_win_size(size);
    this.width = size[0]; this.height = size[1]; this.scale = size[2];
    this.watch = __tsn2_io_watch(__tsn2_win_fd(), 1, () => this.tick());
  }

  /** Ask for onFrame on the next tick. */
  requestFrame(): void { this.wantFrame = true; }
  setTitle(title: string): void { __tsn2_win_set_title(title); }
  /** Move the window by a number of points (dy grows downwards). */
  moveBy(dx: number, dy: number): void { __tsn2_win_move_by(dx, dy); }
  /** Whether the window is drawn dark: the system's setting, or what setAppearance chose. */
  get dark(): boolean { return __tsn2_win_dark(); }
  /** "auto" follows the system. A change arrives as an "appearance" event. */
  setAppearance(mode: "auto" | "light" | "dark"): void { __tsn2_win_set_appearance(mode === "light" ? 1 : mode === "dark" ? 2 : 0); }
  /**
   * Say where the program takes text now (the caret's box, in pixels), or null when it takes none. While it does, keys
   * pass through the system's input methods: what they produce arrives as "text", what is still being composed as
   * "compose" (an empty text ends it), and only the keys they leave alone as "key".
   */
  setTextInput(caret: { x: number; y: number; width: number; height: number } | null): void {
    if (caret) __tsn2_win_text_input(true, caret.x, caret.y, caret.width, caret.height);
    else __tsn2_win_text_input(false, 0, 0, 0, 0);
  }
  setCursor(name: string): void { __tsn2_win_set_cursor(CURSORS[name] ?? 0); }
  setMenus(menus: Menu[]): void {
    let spec = "";
    for (const m of menus) {
      spec += m.title + "\n";
      for (const it of m.items) spec += it ? `\t${it.title}\t${it.key ?? ""}\t${it.id}\t${it.checked ? 1 : 0}\n` : "\t\t\t0\n";
    }
    __tsn2_win_menus(spec);
  }
  /** Close the window; the program ends when nothing else keeps it running. */
  close(): void {
    if (this.watch >= 0) { __tsn2_io_unwatch(this.watch); this.watch = -1; }
    __tsn2_win_close();
    if (current === this) current = null;
  }

  private tick(): void {
    __tsn2_win_pump();
    const v = this.buf;
    for (;;) {
      const kind = __tsn2_win_event(v);
      if (kind === 0) break;
      let e: WindowEvent;
      if (kind === 1) e = { type: "pointer", kind: POINTER_KINDS[v[0]] ?? "move", x: v[1], y: v[2], button: v[3], clicks: v[4], mods: v[5] };
      else if (kind === 2) e = { type: "wheel", x: v[0], y: v[1], dx: v[2], dy: v[3], mods: v[4] };
      else if (kind === 3) e = { type: "key", key: __tsn2_win_event_text(), mods: v[0], repeat: v[1] !== 0 };
      else if (kind === 4) e = { type: "menu", id: v[0] };
      else if (kind === 5) { this.width = v[0]; this.height = v[1]; this.scale = v[2]; e = { type: "resize", width: v[0], height: v[1], scale: v[2] }; }
      else if (kind === 6) e = { type: "open", path: __tsn2_win_event_text() };
      else if (kind === 8) e = { type: "drop", over: v[0] !== 0 };
      else if (kind === 9) e = { type: "appearance", dark: v[0] !== 0 };
      else if (kind === 10) e = { type: "text", text: __tsn2_win_event_text() };
      else if (kind === 11) e = { type: "compose", text: __tsn2_win_event_text(), caret: v[0] };
      else e = { type: "close" };
      this.wantFrame = true;
      if (this.onEvent) this.onEvent(e);
      else if (e.type === "close") { this.close(); return; }
      if (this.watch < 0) return;
    }
    if (this.wantFrame && this.onFrame) {
      this.wantFrame = false;
      this.onFrame(performance.now());
    }
  }
}

/** Open the program's window (one per program so far). Sizes are in points. */
export function createWindow(init: { width: number; height: number; title?: string; menus?: Menu[] }): Window {
  if (current) return current;
  const layer = __tsn2_win_open(init.width, init.height, init.title ?? "");
  if (layer === 0) throw new Error("tsn:window: could not open a window");
  current = new Window(layer);
  if (init.menus) current.setMenus(init.menus);
  return current;
}

/** Put text on the clipboard. */
export function copyText(text: string): void { __tsn2_win_copy(text); }

/** The system's open panel; null when cancelled. */
export function pickPath(what: { folders?: boolean; files?: boolean } = {}): string | null {
  const p = __tsn2_win_pick(what.folders ?? true, what.files ?? true);
  return p === "" ? null : p;
}

export interface Image { width: number; height: number; pixels: Uint8Array }

/**
 * Decode an image file with the system's decoders (PNG, JPEG, GIF, WebP, HEIC, ...): premultiplied RGBA8, rows top
 * first, scaled down so neither side exceeds maxSide. Null when the file is not an image the system can read.
 */
export function readImage(path: string, maxSide = 4096): Image | null {
  const ab = __tsn2_win_image(path, maxSide);
  if (!ab) return null;
  const dv = new DataView(ab);
  const width = dv.getUint32(0, true), height = dv.getUint32(4, true);
  return { width, height, pixels: new Uint8Array(ab, 8, width * height * 4) };
}
