// Rust owns the surface. TypeScript keeps the sprite position across frames.
type TsnHandle = number;
declare function drawSprite(surface: TsnHandle, xy: Float32Array, moved: boolean): void;

const position = new Float32Array([80, 48]);

// Keep the entire sprite inside the host's 160 x 96 framebuffer.
export function frame(surface: TsnHandle, w: boolean, a: boolean, s: boolean, d: boolean): void {
    const x = position[0];
    const y = position[1];
    const dx = (d ? 8 : 0) - (a ? 8 : 0);
    const dy = (s ? 8 : 0) - (w ? 8 : 0);
    position[0] = Math.max(8, Math.min(152, x + dx));
    position[1] = Math.max(8, Math.min(88, y + dy));
    drawSprite(surface, position, position[0] !== x || position[1] !== y);
}
