// tsn:gpu — a GPU device with the WebGPU interface, drawing through wgpu-native (Metal on macOS).
// The native side (rt/tsn2_gpu.h, gpu/) keeps the real GPU objects in a table; this side only allocates ids and packs
// descriptors into typed arrays. It covers the part of WebGPU a 2D renderer uses (buffers, textures, samplers, shader
// modules, bind groups, render pipelines with blending, one colour attachment per pass); the rest is still to come.
/// <reference path="./gpu.d.ts" />

declare function __tsn2_gpu_start(layer: number, width: number, height: number): boolean;
declare function __tsn2_gpu_resize(width: number, height: number): void;
declare function __tsn2_gpu_read_frame(): ArrayBuffer | undefined;
declare function __tsn2_gpu_create_buffer(id: number, size: number, usage: number): void;
declare function __tsn2_gpu_write_buffer(id: number, offset: number, data: unknown): void;
declare function __tsn2_gpu_create_texture(id: number, width: number, height: number, format: number, usage: number): void;
declare function __tsn2_gpu_write_texture(id: number, width: number, height: number, bytesPerRow: number, data: unknown): void;
declare function __tsn2_gpu_create_view(id: number, texture: number): void;
declare function __tsn2_gpu_create_sampler(id: number, linear: boolean, repeat: boolean): void;
declare function __tsn2_gpu_create_shader(id: number, code: string): void;
declare function __tsn2_gpu_create_bind_group_layout(id: number, entries: unknown): void;
declare function __tsn2_gpu_create_pipeline_layout(id: number, layouts: unknown): void;
declare function __tsn2_gpu_create_pipeline(id: number, desc: unknown, vsEntry: string, fsEntry: string): void;
declare function __tsn2_gpu_create_bind_group(id: number, desc: unknown): void;
declare function __tsn2_gpu_destroy(id: number): void;
declare function __tsn2_gpu_render_pass(target: number, clear: unknown, cmds: unknown): void;

// (natives are called, never passed around as values)
const host = {
  createBuffer: (id: number, size: number, usage: number) => (ensure(), __tsn2_gpu_create_buffer(id, size, usage)),
  writeBuffer: (id: number, offset: number, data: Uint8Array) => (ensure(), __tsn2_gpu_write_buffer(id, offset, data)),
  createTexture: (id: number, w: number, h: number, format: number, usage: number) => (ensure(), __tsn2_gpu_create_texture(id, w, h, format, usage)),
  writeTexture: (id: number, w: number, h: number, bytesPerRow: number, data: Uint8Array) => (ensure(), __tsn2_gpu_write_texture(id, w, h, bytesPerRow, data)),
  createView: (id: number, texture: number) => (ensure(), __tsn2_gpu_create_view(id, texture)),
  createSampler: (id: number, linear: boolean, repeat: boolean) => (ensure(), __tsn2_gpu_create_sampler(id, linear, repeat)),
  createShader: (id: number, code: string) => (ensure(), __tsn2_gpu_create_shader(id, code)),
  createBindGroupLayout: (id: number, entries: Uint32Array) => (ensure(), __tsn2_gpu_create_bind_group_layout(id, entries)),
  createPipelineLayout: (id: number, layouts: Uint32Array) => (ensure(), __tsn2_gpu_create_pipeline_layout(id, layouts)),
  createPipeline: (id: number, desc: Uint32Array, vs: string, fs: string) => (ensure(), __tsn2_gpu_create_pipeline(id, desc, vs, fs)),
  createBindGroup: (id: number, desc: Uint32Array) => (ensure(), __tsn2_gpu_create_bind_group(id, desc)),
  destroy: (id: number) => (ensure(), __tsn2_gpu_destroy(id)),
  renderPass: (target: number, clear: Float32Array, cmds: Uint32Array) => (ensure(), __tsn2_gpu_render_pass(target, clear, cmds)),
};

const FORMAT: Record<string, number> = { bgra8unorm: 0x1b, rgba8unorm: 0x16 };
const VERTEX_FORMAT: Record<string, number> = {
  float32: 0x1c, float32x2: 0x1d, float32x3: 0x1e, float32x4: 0x1f,
  uint32: 0x20, uint32x2: 0x21, uint32x3: 0x22, uint32x4: 0x23,
};
const BLEND_FACTOR: Record<string, number> = {
  zero: 1, one: 2, src: 3, 'one-minus-src': 4, 'src-alpha': 5, 'one-minus-src-alpha': 6,
  dst: 7, 'one-minus-dst': 8, 'dst-alpha': 9, 'one-minus-dst-alpha': 0xa,
};

/** The id of the view that stands for "the surface's next frame". */
const SURFACE_VIEW = 0;

const OP_PIPELINE = 1;
const OP_BIND_GROUP = 2;
const OP_VERTEX_BUFFER = 3;
const OP_INDEX_BUFFER = 4;
const OP_DRAW_INDEXED = 5;
const OP_SCISSOR = 6;
const OP_DRAW = 7;

interface Obj { readonly id: number }

function bytesOf(data: any, dataOffset?: number, size?: number): Uint8Array {
  if (data instanceof ArrayBuffer) {
    return new Uint8Array(data, dataOffset ?? 0, size ?? data.byteLength - (dataOffset ?? 0));
  }
  const per: number = data.BYTES_PER_ELEMENT ?? 1;
  const start = data.byteOffset + (dataOffset ?? 0) * per;
  const len = size !== undefined ? size * per : data.byteLength - (dataOffset ?? 0) * per;
  return new Uint8Array(data.buffer, start, len);
}

function sizeOf(size: any): [number, number] {
  if (Array.isArray(size)) return [size[0] ?? 1, size[1] ?? 1];
  return [size.width ?? 1, size.height ?? 1];
}

function createDevice(): { device: any; context: any } {
  let nextId = 1;
  const alloc = (): number => nextId++;
  const destroyable = (id: number): any => ({ id, destroy() { host.destroy(id); } });

  class PassEncoder {
    readonly cmds: number[] = [];
    setPipeline(p: Obj) { this.cmds.push(OP_PIPELINE, p.id); }
    setBindGroup(index: number, g: Obj) { this.cmds.push(OP_BIND_GROUP, index, g.id); }
    setVertexBuffer(slot: number, b: Obj) { this.cmds.push(OP_VERTEX_BUFFER, slot, b.id); }
    setIndexBuffer(b: Obj, format: string) { this.cmds.push(OP_INDEX_BUFFER, b.id, format === 'uint16' ? 1 : 2); }
    setScissorRect(x: number, y: number, w: number, h: number) {
      this.cmds.push(OP_SCISSOR, Math.max(0, x | 0), Math.max(0, y | 0), Math.max(0, w | 0), Math.max(0, h | 0));
    }
    setViewport() {}
    drawIndexed(count: number, instances = 1, firstIndex = 0, baseVertex = 0, firstInstance = 0) {
      this.cmds.push(OP_DRAW_INDEXED, count, instances, firstIndex, baseVertex, firstInstance);
    }
    draw(count: number, instances = 1, first = 0, firstInstance = 0) {
      this.cmds.push(OP_DRAW, count, instances, first, firstInstance);
    }
    end() {}
  }

  interface PendingPass { target: number; clear: Float32Array; pass: PassEncoder }

  const device = {
    features: new Set<string>(),
    limits: {},
    queue: {
      writeBuffer(buffer: Obj, offset: number, data: any, dataOffset?: number, size?: number) {
        host.writeBuffer(buffer.id, offset, bytesOf(data, dataOffset, size));
      },
      writeTexture(dest: { texture: Obj }, data: any, layout: { bytesPerRow: number }, size: any) {
        const [w, h] = sizeOf(size);
        host.writeTexture(dest.texture.id, w, h, layout.bytesPerRow, bytesOf(data));
      },
      submit(buffers: Array<{ passes: PendingPass[] }>) {
        for (const b of buffers) {
          for (const p of b.passes) host.renderPass(p.target, p.clear, new Uint32Array(p.pass.cmds));
        }
      },
    },
    createBuffer(d: { size: number; usage: number }) {
      const id = alloc();
      host.createBuffer(id, d.size, d.usage);
      return destroyable(id);
    },
    createTexture(d: { size: any; format: string; usage: number }) {
      const id = alloc();
      const [w, h] = sizeOf(d.size);
      host.createTexture(id, w, h, FORMAT[d.format] ?? FORMAT.rgba8unorm, d.usage);
      const tex = destroyable(id);
      tex.createView = () => {
        const vid = alloc();
        host.createView(vid, id);
        return { id: vid };
      };
      return tex;
    },
    createSampler(d: any = {}) {
      const id = alloc();
      host.createSampler(id, d.magFilter === 'linear', d.addressModeU === 'repeat');
      return { id };
    },
    createShaderModule(d: { code: string }) {
      const id = alloc();
      host.createShader(id, d.code);
      return { id };
    },
    createBindGroupLayout(d: { entries: any[] }) {
      const id = alloc();
      const out: number[] = [];
      for (const e of d.entries) out.push(e.binding, e.visibility, e.buffer ? 0 : e.sampler ? 1 : 2);
      host.createBindGroupLayout(id, new Uint32Array(out));
      return { id };
    },
    createPipelineLayout(d: { bindGroupLayouts: Obj[] }) {
      const id = alloc();
      host.createPipelineLayout(id, new Uint32Array(d.bindGroupLayouts.map((l) => l.id)));
      return { id };
    },
    createRenderPipeline(d: any) {
      const id = alloc();
      const target = d.fragment.targets[0];
      const b = target.blend;
      const out: number[] = [
        d.layout.id, d.vertex.module.id, d.fragment.module.id, FORMAT[target.format] ?? FORMAT.bgra8unorm,
        BLEND_FACTOR[b.color.srcFactor], BLEND_FACTOR[b.color.dstFactor],
        BLEND_FACTOR[b.alpha.srcFactor], BLEND_FACTOR[b.alpha.dstFactor],
        d.vertex.buffers.length,
      ];
      for (const vb of d.vertex.buffers) {
        out.push(vb.arrayStride, vb.stepMode === 'instance' ? 2 : 1, vb.attributes.length);
        for (const a of vb.attributes) out.push(a.shaderLocation, a.offset, VERTEX_FORMAT[a.format]);
      }
      host.createPipeline(id, new Uint32Array(out), d.vertex.entryPoint, d.fragment.entryPoint);
      return { id };
    },
    createBindGroup(d: { layout: Obj; entries: any[] }) {
      const id = alloc();
      const out: number[] = [d.layout.id, d.entries.length];
      for (const e of d.entries) {
        const r = e.resource;
        if (r && r.buffer) out.push(e.binding, 0, r.buffer.id);
        else if (r && r.__sampler) out.push(e.binding, 1, r.id);
        else out.push(e.binding, 2, r.id);
      }
      host.createBindGroup(id, new Uint32Array(out));
      return { id };
    },
    createCommandEncoder() {
      const passes: PendingPass[] = [];
      return {
        beginRenderPass(d: any) {
          const a = d.colorAttachments[0];
          const c = a.clearValue ?? { r: 0, g: 0, b: 0, a: 1 };
          const pass = new PassEncoder();
          passes.push({ target: a.view.id, clear: new Float32Array([c.r, c.g, c.b, c.a]), pass });
          return pass;
        },
        copyTextureToBuffer() {},
        finish() { return { passes }; },
      };
    },
  };

  // Samplers must be told apart from texture views inside createBindGroup.
  const plainCreateSampler = device.createSampler;
  device.createSampler = (d?: any) => ({ ...plainCreateSampler(d), __sampler: true });

  const context = {
    configure() {},
    getCurrentTexture() {
      return { createView: () => ({ id: SURFACE_VIEW }) };
    },
  };
  return { device, context };
}

let live: { device: any; context: any } | null = null;
let native = false;
let surfaceW = 0, surfaceH = 0;

/** A surface the device draws to: a native layer handle from tsn:window, or 0 for an offscreen image. */
export interface SurfaceInit { layer?: number; width: number; height: number }

function objects(): { device: any; context: any } {
  if (!live) live = createDevice();
  return live;
}
// The native device comes up with its surface: at open() / getContext("webgpu"), or offscreen at the first GPU call.
function startNative(init: SurfaceInit): void {
  if (native) { __tsn2_gpu_resize(init.width, init.height); }
  else if (!__tsn2_gpu_start(init.layer ?? 0, init.width, init.height)) throw new Error("tsn:gpu: no GPU device available");
  native = true;
  surfaceW = init.width; surfaceH = init.height;
}
function ensure(): void {
  if (!native) startNative({ width: 1, height: 1 });
}

/** Bring the GPU up for one surface. Returns the WebGPU device and the canvas context that presents to the surface. */
export function open(init: SurfaceInit): { device: any; context: any; format: string } {
  startNative(init);
  const o = objects();
  return { device: o.device, context: o.context, format: "bgra8unorm" };
}

/** A canvas for code written against the browser: `getContext("webgpu")` presents to the surface. */
export function createCanvas(init: SurfaceInit): any {
  return {
    width: init.width,
    height: init.height,
    style: {},
    getContext(kind: string): any {
      if (kind !== "webgpu") return null;
      startNative({ layer: init.layer, width: this.width, height: this.height });
      return objects().context;
    },
    addEventListener() {},
    removeEventListener() {},
    getBoundingClientRect() { return { left: 0, top: 0, x: 0, y: 0, width: this.width, height: this.height }; },
  };
}

const adapter = {
  features: new Set<string>(),
  limits: {},
  info: { vendor: "", architecture: "", device: "", description: "wgpu-native" },
  isFallbackAdapter: false,
  requestDevice: async (): Promise<any> => objects().device,
};
/** The standard entry point, also installed as `navigator.gpu` by importing this module. */
export const gpu = {
  requestAdapter: async (): Promise<any> => adapter,
  getPreferredCanvasFormat: (): string => "bgra8unorm",
  wgslLanguageFeatures: new Set<string>(),
};
Object.defineProperty(navigator, "gpu", { value: gpu, configurable: true, enumerable: true });

/** Tell the surface its new size in pixels. */
export function resize(width: number, height: number): void {
  surfaceW = width; surfaceH = height;
  __tsn2_gpu_resize(width, height);
}

/** Offscreen surfaces only: the last frame as RGBA8 rows, top row first. */
export function readPixels(): { width: number; height: number; data: Uint8Array } {
  const ab = __tsn2_gpu_read_frame();
  if (!ab) throw new Error("tsn:gpu: no frame to read (readPixels needs an offscreen surface)");
  const head = new Uint32Array(ab, 0, 2);
  const width = head[0], height = head[1];
  const data = new Uint8Array(ab, 8, width * height * 4);
  for (let i = 0; i < data.length; i += 4) { const b = data[i]; data[i] = data[i + 2]; data[i + 2] = b; data[i + 3] = 255; }
  return { width, height, data };
}

export const GPUBufferUsage = { MAP_READ: 1, MAP_WRITE: 2, COPY_SRC: 4, COPY_DST: 8, INDEX: 16, VERTEX: 32, UNIFORM: 64, STORAGE: 128, INDIRECT: 256, QUERY_RESOLVE: 512 };
export const GPUTextureUsage = { COPY_SRC: 1, COPY_DST: 2, TEXTURE_BINDING: 4, STORAGE_BINDING: 8, RENDER_ATTACHMENT: 16 };
export const GPUShaderStage = { VERTEX: 1, FRAGMENT: 2, COMPUTE: 4 };
