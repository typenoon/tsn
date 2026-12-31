declare module "tsn:gpu" {
  /** A surface the device draws to: a native layer handle from tsn:window, or none for an offscreen image. */
  export interface SurfaceInit { layer?: number; width: number; height: number }
  /** Bring the GPU up for one surface: a WebGPU device, the context that presents to the surface, and its format. */
  export function open(init: SurfaceInit): { device: any; context: any; format: string };
  /** A canvas for code written against the browser: `getContext("webgpu")` presents to the surface. */
  export function createCanvas(init: SurfaceInit): any;
  /** The standard entry point (`requestAdapter`, `getPreferredCanvasFormat`); importing this module also installs it as `navigator.gpu`. */
  export const gpu: { requestAdapter(options?: unknown): Promise<any>; getPreferredCanvasFormat(): string };
  export function resize(width: number, height: number): void;
  /** Offscreen surfaces only: the last frame as RGBA8 rows, top row first. */
  export function readPixels(): { width: number; height: number; data: Uint8Array };
  export const GPUBufferUsage: Record<string, number>;
  export const GPUTextureUsage: Record<string, number>;
  export const GPUShaderStage: Record<string, number>;
}
