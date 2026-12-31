# Native apps: `tsn:gpu`, `tsn:window`, `tsn:text`

Three built-in modules let a tsn program open a window and draw into it with the GPU, with no host program and no
web view. They are tsn's own (not Node's), so only the `tsn:` spelling names them. A program that does not import them
links none of their code. macOS only so far.

Build the two native libraries once (they are not part of `cargo build`):

```sh
gpu/build.sh   # libtsn_gpu.a + wgpu-native (fetched into gpu/vendor/, or set WGPU_NATIVE to an unpacked release)
win/build.sh   # libtsn_win.a (AppKit, CoreText)
```

## `tsn:gpu`

A GPU device with the WebGPU interface, drawing through wgpu-native (Metal on macOS).

```ts
import { open, createCanvas, readPixels, resize } from "tsn:gpu";

const { device, context, format } = open({ layer: win.layer, width, height });   // a window's surface
const offscreen = open({ width: 640, height: 360 });                              // no layer: an offscreen image
const { width, height, data } = readPixels();                                     // offscreen only: RGBA8, top row first
```

Importing the module also installs `navigator.gpu`, so code written for the browser works unchanged:

```ts
const canvas = createCanvas({ layer: win.layer, width, height });
const adapter = await navigator.gpu.requestAdapter();
const device = await adapter.requestDevice();
const context = canvas.getContext("webgpu");
```

Covered: buffers, 2D textures (`rgba8unorm`, `bgra8unorm`), samplers, WGSL shader modules, bind group layouts and bind
groups (uniform buffer, sampler, texture), render pipelines with blending and vertex / instance buffers, render passes
with one colour attachment (scissor, indexed and non-indexed draws), `queue.writeBuffer` / `writeTexture` / `submit`.
Not yet: compute, depth / stencil, multisampling, several colour attachments, buffer mapping, storage buffers and
textures, error scopes, more than one surface.

## `tsn:window`

One native window whose content the program draws itself, and its input.

```ts
import { createWindow, copyText, pickPath } from "tsn:window";

const win = createWindow({ width: 1180, height: 760, title: "App", menus: [
  { title: "App", items: [] },
  { title: "File", items: [{ title: "Open…", key: "o", id: 1 }] },
] });
win.onEvent = (e) => { /* pointer, wheel, key, menu, resize, drop (files dragged over or away), open (dropped or opened path), close */ };
win.onFrame = (timeMs) => { /* draw */ };
```

`win.width` / `height` are pixels of the content and `win.scale` the pixels per point; event positions are in pixels.

`win.dark` tells whether the window is drawn dark; it follows the system until `win.setAppearance("light" | "dark" |
"auto")` says otherwise, and a change arrives as an `appearance` event. A menu item with `checked: true` shows a check
mark; call `win.setMenus()` again to change it.

Text input: call `win.setTextInput({ x, y, width, height })` with the caret's box while a field of yours has the
focus, and `win.setTextInput(null)` when none has. In between, keys pass through the system's input methods (Chinese,
Japanese, accents, emoji): finished text arrives as a `text` event, text still being composed as `compose` (draw it
at the caret, underlined; an empty one ends it), and the keys the input method leaves alone (arrows, Enter, Escape,
Backspace) as `key` as before. Keys held with Command are always `key`, and so are keys held with Control unless a
composition is under way.

`readImage(path, maxSide?)` decodes an image file with the system's decoders to RGBA8 pixels (null when it is not an
image).

A frame is requested after every event; call `win.requestFrame()` to ask for another (an animation asks again from
`onFrame`). tsn's event loop stays in charge, so timers, promises and I/O work as usual; no script code runs from
inside the system's event handling. Without an `onEvent` handler, closing the window ends the program.

Known gaps: the content is not redrawn while the window's edge is being dragged (only when the drag ends); one window
per program.

## `tsn:text`

Glyphs from the system's fonts, one at a time, for programs that lay out and draw their own text.

```ts
import { setFont, rasterize } from "tsn:text";

const m = setFont(0, "mono", 26);          // slot 0..15; kinds: mono, ui, ui-semibold, mono-semibold, ui-italic; size in pixels
const g = rasterize(0, "A".codePointAt(0)!);
// g.pixels: premultiplied white RGBA8, g.width x g.height, rows top first; the box is m.ascent + m.descent high with
// m.padding on every side, and the pen is at x = m.padding. Tint the pixels to colour the text.
```

## How it is wired

Each module is a TypeScript file under `lib/node/tsn/` calling natives (`__tsn2_gpu_*`, `__tsn2_win_*`,
`__tsn2_text_*`) defined in `rt/tsn2_gpu.h` and `rt/tsn2_win.h`; the link sets `gpu` and `win` (src/lir_opt.rs
`LINK_LIBS`) add the archives and system frameworks (tools/v2-libs.sh). Not available with `--staticlib`.
