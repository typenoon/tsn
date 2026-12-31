declare module "tsn:window" {
  /** A checked item shows a check mark. */
  export interface MenuItem { title: string; key?: string; id: number; checked?: boolean }
  export interface Menu { title: string; items: Array<MenuItem | null> }
  /** Positions are in pixels of the content; mods: 1 shift, 2 control, 4 option, 8 command. */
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
  export class Window {
    /** The native layer to hand to tsn:gpu's open(). */
    readonly layer: number;
    width: number;
    height: number;
    scale: number;
    onEvent: ((e: WindowEvent) => void) | null;
    onFrame: ((timeMs: number) => void) | null;
    requestFrame(): void;
    setTitle(title: string): void;
    /** Move the window by a number of points (dy grows downwards). */
    moveBy(dx: number, dy: number): void;
    /** "default", "pointer", "text", "col-resize", "row-resize". */
    setCursor(name: string): void;
    setMenus(menus: Menu[]): void;
    /** Whether the window is drawn dark: the system's setting, or what setAppearance chose. */
    readonly dark: boolean;
    /** "auto" follows the system. A change arrives as an "appearance" event. */
    setAppearance(mode: "auto" | "light" | "dark"): void;
    /**
     * Where the program takes text now (the caret's box, in pixels), or null when it takes none. While it does, keys
     * pass through the system's input methods: what they produce arrives as "text", what is still being composed as
     * "compose" (caret: the place inside it, in UTF-16 units; an empty text ends it), and only the keys they leave
     * alone as "key".
     */
    setTextInput(caret: { x: number; y: number; width: number; height: number } | null): void;
    close(): void;
  }
  export function createWindow(init: { width: number; height: number; title?: string; menus?: Menu[] }): Window;
  export function copyText(text: string): void;
  export interface Image { width: number; height: number; pixels: Uint8Array }
  /** Decode an image file with the system's decoders: premultiplied RGBA8, rows top first, no side above maxSide (default 4096). Null when it is not a readable image. */
  export function readImage(path: string, maxSide?: number): Image | null;
  export function pickPath(what?: { folders?: boolean; files?: boolean }): string | null;
}
