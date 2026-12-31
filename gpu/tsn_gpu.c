// wgpu-native behind the ids that the TypeScript GPU device hands out (see src/gpu.ts).
#include "tsn_gpu.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "webgpu/webgpu.h"
#include "webgpu/wgpu.h"

enum { K_NONE = 0, K_BUFFER, K_TEXTURE, K_VIEW, K_SAMPLER, K_SHADER, K_BGL, K_LAYOUT, K_PIPELINE, K_BIND_GROUP };

static void **gObj = NULL;
static uint8_t *gKind = NULL;
static size_t gCap = 0;

static WGPUInstance gInstance;
static WGPUSurface gSurface;
static WGPUAdapter gAdapter;
static WGPUDevice gDevice;
static WGPUQueue gQueue;
static uint32_t gWidth = 1, gHeight = 1;
static WGPUTexture gOffscreen;      // snapshot mode only
static bool gHaveSurface = false;

static const WGPUTextureFormat kSurfaceFormat = WGPUTextureFormat_BGRA8Unorm;

static WGPUStringView sv(const char *s, size_t n) {
  WGPUStringView v = { s, n };
  return v;
}

static void put(uint32_t id, uint8_t kind, void *obj) {
  if (id >= gCap) {
    size_t cap = gCap ? gCap : 256;
    while (cap <= id) cap *= 2;
    gObj = realloc(gObj, cap * sizeof(void *));
    gKind = realloc(gKind, cap);
    memset(gObj + gCap, 0, (cap - gCap) * sizeof(void *));
    memset(gKind + gCap, 0, cap - gCap);
    gCap = cap;
  }
  gObj[id] = obj;
  gKind[id] = kind;
}

static void *get(uint32_t id, uint8_t kind) {
  if (id >= gCap || gKind[id] != kind) return NULL;
  return gObj[id];
}

static void on_adapter(WGPURequestAdapterStatus status, WGPUAdapter adapter, WGPUStringView msg, void *u1, void *u2) {
  (void)u1; (void)u2;
  if (status == WGPURequestAdapterStatus_Success) gAdapter = adapter;
  else fprintf(stderr, "tsn gpu: no GPU adapter: %.*s\n", (int)msg.length, msg.data ? msg.data : "");
}

static void on_device(WGPURequestDeviceStatus status, WGPUDevice device, WGPUStringView msg, void *u1, void *u2) {
  (void)u1; (void)u2;
  if (status == WGPURequestDeviceStatus_Success) gDevice = device;
  else fprintf(stderr, "tsn gpu: no GPU device: %.*s\n", (int)msg.length, msg.data ? msg.data : "");
}

static void on_error(WGPUDevice const *device, WGPUErrorType type, WGPUStringView msg, void *u1, void *u2) {
  (void)device; (void)u1; (void)u2;
  fprintf(stderr, "tsn gpu: GPU error %d: %.*s\n", (int)type, (int)msg.length, msg.data ? msg.data : "");
}

static void configure_surface(void) {
  if (!gHaveSurface) return;
  WGPUSurfaceConfiguration c = {0};
  c.device = gDevice;
  c.format = kSurfaceFormat;
  c.usage = WGPUTextureUsage_RenderAttachment;
  c.width = gWidth;
  c.height = gHeight;
  c.alphaMode = WGPUCompositeAlphaMode_Opaque;
  c.presentMode = WGPUPresentMode_Fifo;
  wgpuSurfaceConfigure(gSurface, &c);
}

static void make_offscreen(void) {
  if (gOffscreen) wgpuTextureRelease(gOffscreen);
  WGPUTextureDescriptor d = {0};
  d.usage = WGPUTextureUsage_RenderAttachment | WGPUTextureUsage_CopySrc;
  d.dimension = WGPUTextureDimension_2D;
  d.size = (WGPUExtent3D){ gWidth, gHeight, 1 };
  d.format = kSurfaceFormat;
  d.mipLevelCount = 1;
  d.sampleCount = 1;
  gOffscreen = wgpuDeviceCreateTexture(gDevice, &d);
}

bool tsn_gpu_start(void *metalLayer, uint32_t width, uint32_t height) {
  gWidth = width ? width : 1;
  gHeight = height ? height : 1;
  gInstance = wgpuCreateInstance(NULL);
  if (!gInstance) return false;

  if (metalLayer) {
    WGPUSurfaceSourceMetalLayer src = {0};
    src.chain.sType = WGPUSType_SurfaceSourceMetalLayer;
    src.layer = metalLayer;
    WGPUSurfaceDescriptor sd = {0};
    sd.nextInChain = &src.chain;
    gSurface = wgpuInstanceCreateSurface(gInstance, &sd);
    gHaveSurface = gSurface != NULL;
  }

  WGPURequestAdapterOptions opts = {0};
  opts.compatibleSurface = gSurface;
  WGPURequestAdapterCallbackInfo acb = {0};
  acb.mode = WGPUCallbackMode_AllowSpontaneous;
  acb.callback = on_adapter;
  wgpuInstanceRequestAdapter(gInstance, &opts, acb);
  if (!gAdapter) return false;

  WGPUDeviceDescriptor dd = {0};
  dd.uncapturedErrorCallbackInfo.callback = on_error;
  WGPURequestDeviceCallbackInfo dcb = {0};
  dcb.mode = WGPUCallbackMode_AllowSpontaneous;
  dcb.callback = on_device;
  wgpuAdapterRequestDevice(gAdapter, &dd, dcb);
  if (!gDevice) return false;
  gQueue = wgpuDeviceGetQueue(gDevice);

  if (gHaveSurface) configure_surface();
  else make_offscreen();
  return true;
}

void tsn_gpu_resize(uint32_t width, uint32_t height) {
  if (!gDevice) return;
  gWidth = width ? width : 1;
  gHeight = height ? height : 1;
  if (gHaveSurface) configure_surface();
  else make_offscreen();
}

int tsn_gpu_create_buffer(void *ud, uint32_t id, double size, double usage) {
  (void)ud;
  WGPUBufferDescriptor d = {0};
  d.usage = (WGPUBufferUsage)usage;
  d.size = ((uint64_t)size + 3) & ~(uint64_t)3;
  put(id, K_BUFFER, wgpuDeviceCreateBuffer(gDevice, &d));
  return 0;
}

int tsn_gpu_write_buffer(void *ud, uint32_t id, double offset, const uint8_t *data, size_t n) {
  (void)ud;
  WGPUBuffer b = get(id, K_BUFFER);
  if (!b) return 1;
  if (n == 0) return 0;
  if ((n & 3) == 0) {
    wgpuQueueWriteBuffer(gQueue, b, (uint64_t)offset, data, n);
  } else {
    // WebGPU wants a multiple of four bytes; pad the tail with zeros.
    size_t padded = (n + 3) & ~(size_t)3;
    uint8_t *tmp = calloc(1, padded);
    memcpy(tmp, data, n);
    wgpuQueueWriteBuffer(gQueue, b, (uint64_t)offset, tmp, padded);
    free(tmp);
  }
  return 0;
}

int tsn_gpu_create_texture(void *ud, uint32_t id, double width, double height, double format, double usage) {
  (void)ud;
  WGPUTextureDescriptor d = {0};
  d.usage = (WGPUTextureUsage)usage;
  d.dimension = WGPUTextureDimension_2D;
  d.size = (WGPUExtent3D){ (uint32_t)width, (uint32_t)height, 1 };
  d.format = (WGPUTextureFormat)format;
  d.mipLevelCount = 1;
  d.sampleCount = 1;
  put(id, K_TEXTURE, wgpuDeviceCreateTexture(gDevice, &d));
  return 0;
}

int tsn_gpu_write_texture(void *ud, uint32_t id, double width, double height, double bytesPerRow, const uint8_t *data, size_t n) {
  (void)ud;
  WGPUTexture t = get(id, K_TEXTURE);
  if (!t) return 1;
  WGPUTexelCopyTextureInfo dst = {0};
  dst.texture = t;
  dst.aspect = WGPUTextureAspect_All;
  WGPUTexelCopyBufferLayout layout = { 0, (uint32_t)bytesPerRow, (uint32_t)height };
  WGPUExtent3D size = { (uint32_t)width, (uint32_t)height, 1 };
  wgpuQueueWriteTexture(gQueue, &dst, data, n, &layout, &size);
  return 0;
}

int tsn_gpu_create_view(void *ud, uint32_t id, uint32_t texture) {
  (void)ud;
  WGPUTexture t = get(texture, K_TEXTURE);
  if (!t) return 1;
  put(id, K_VIEW, wgpuTextureCreateView(t, NULL));
  return 0;
}

int tsn_gpu_create_sampler(void *ud, uint32_t id, uint8_t linear, uint8_t repeat) {
  (void)ud;
  WGPUSamplerDescriptor d = {0};
  WGPUAddressMode mode = repeat ? WGPUAddressMode_Repeat : WGPUAddressMode_ClampToEdge;
  d.addressModeU = d.addressModeV = d.addressModeW = mode;
  d.magFilter = d.minFilter = linear ? WGPUFilterMode_Linear : WGPUFilterMode_Nearest;
  d.mipmapFilter = WGPUMipmapFilterMode_Nearest;
  d.lodMaxClamp = 32.0f;
  d.maxAnisotropy = 1;
  put(id, K_SAMPLER, wgpuDeviceCreateSampler(gDevice, &d));
  return 0;
}

int tsn_gpu_create_shader(void *ud, uint32_t id, const uint8_t *code, size_t n) {
  (void)ud;
  WGPUShaderSourceWGSL src = {0};
  src.chain.sType = WGPUSType_ShaderSourceWGSL;
  src.code = sv((const char *)code, n);
  WGPUShaderModuleDescriptor d = {0};
  d.nextInChain = &src.chain;
  put(id, K_SHADER, wgpuDeviceCreateShaderModule(gDevice, &d));
  return 0;
}

int tsn_gpu_create_bind_group_layout(void *ud, uint32_t id, const uint32_t *e, size_t n) {
  (void)ud;
  size_t count = n / 3;
  WGPUBindGroupLayoutEntry *entries = calloc(count ? count : 1, sizeof(*entries));
  for (size_t i = 0; i < count; i++) {
    entries[i].binding = e[i * 3];
    entries[i].visibility = (WGPUShaderStage)e[i * 3 + 1];
    uint32_t kind = e[i * 3 + 2];
    if (kind == 0) entries[i].buffer.type = WGPUBufferBindingType_Uniform;
    else if (kind == 1) entries[i].sampler.type = WGPUSamplerBindingType_Filtering;
    else {
      entries[i].texture.sampleType = WGPUTextureSampleType_Float;
      entries[i].texture.viewDimension = WGPUTextureViewDimension_2D;
    }
  }
  WGPUBindGroupLayoutDescriptor d = {0};
  d.entryCount = count;
  d.entries = entries;
  put(id, K_BGL, wgpuDeviceCreateBindGroupLayout(gDevice, &d));
  free(entries);
  return 0;
}

int tsn_gpu_create_pipeline_layout(void *ud, uint32_t id, const uint32_t *layouts, size_t n) {
  (void)ud;
  WGPUBindGroupLayout *ls = calloc(n ? n : 1, sizeof(*ls));
  for (size_t i = 0; i < n; i++) ls[i] = get(layouts[i], K_BGL);
  WGPUPipelineLayoutDescriptor d = {0};
  d.bindGroupLayoutCount = n;
  d.bindGroupLayouts = ls;
  put(id, K_LAYOUT, wgpuDeviceCreatePipelineLayout(gDevice, &d));
  free(ls);
  return 0;
}

int tsn_gpu_create_pipeline(void *ud, uint32_t id, const uint32_t *p, size_t n, const uint8_t *vs, size_t vsn, const uint8_t *fs, size_t fsn) {
  (void)ud;
  if (n < 9) return 1;
  WGPUBlendState blend = {
    .color = { WGPUBlendOperation_Add, (WGPUBlendFactor)p[4], (WGPUBlendFactor)p[5] },
    .alpha = { WGPUBlendOperation_Add, (WGPUBlendFactor)p[6], (WGPUBlendFactor)p[7] },
  };
  WGPUColorTargetState target = {0};
  target.format = (WGPUTextureFormat)p[3];
  target.blend = &blend;
  target.writeMask = WGPUColorWriteMask_All;

  uint32_t bufferCount = p[8];
  WGPUVertexBufferLayout buffers[8] = {0};
  WGPUVertexAttribute attrs[32] = {0};
  size_t at = 9, attrAt = 0;
  if (bufferCount > 8) return 1;
  for (uint32_t b = 0; b < bufferCount; b++) {
    if (at + 3 > n) return 1;
    buffers[b].arrayStride = p[at];
    buffers[b].stepMode = (WGPUVertexStepMode)p[at + 1];
    uint32_t count = p[at + 2];
    at += 3;
    if (attrAt + count > 32 || at + count * 3 > n) return 1;
    buffers[b].attributeCount = count;
    buffers[b].attributes = &attrs[attrAt];
    for (uint32_t a = 0; a < count; a++, at += 3, attrAt++) {
      attrs[attrAt].shaderLocation = p[at];
      attrs[attrAt].offset = p[at + 1];
      attrs[attrAt].format = (WGPUVertexFormat)p[at + 2];
    }
  }

  WGPUFragmentState frag = {0};
  frag.module = get(p[2], K_SHADER);
  frag.entryPoint = sv((const char *)fs, fsn);
  frag.targetCount = 1;
  frag.targets = &target;

  WGPURenderPipelineDescriptor d = {0};
  d.layout = get(p[0], K_LAYOUT);
  d.vertex.module = get(p[1], K_SHADER);
  d.vertex.entryPoint = sv((const char *)vs, vsn);
  d.vertex.bufferCount = bufferCount;
  d.vertex.buffers = buffers;
  d.primitive.topology = WGPUPrimitiveTopology_TriangleList;
  d.primitive.frontFace = WGPUFrontFace_CCW;
  d.primitive.cullMode = WGPUCullMode_None;
  d.multisample.count = 1;
  d.multisample.mask = 0xffffffff;
  d.fragment = &frag;
  put(id, K_PIPELINE, wgpuDeviceCreateRenderPipeline(gDevice, &d));
  return 0;
}

int tsn_gpu_create_bind_group(void *ud, uint32_t id, const uint32_t *p, size_t n) {
  (void)ud;
  if (n < 2) return 1;
  uint32_t count = p[1];
  if (n < 2 + (size_t)count * 3) return 1;
  WGPUBindGroupEntry *entries = calloc(count ? count : 1, sizeof(*entries));
  for (uint32_t i = 0; i < count; i++) {
    const uint32_t *e = p + 2 + i * 3;
    entries[i].binding = e[0];
    if (e[1] == 0) {
      entries[i].buffer = get(e[2], K_BUFFER);
      entries[i].size = WGPU_WHOLE_SIZE;
    } else if (e[1] == 1) {
      entries[i].sampler = get(e[2], K_SAMPLER);
    } else {
      entries[i].textureView = get(e[2], K_VIEW);
    }
  }
  WGPUBindGroupDescriptor d = {0};
  d.layout = get(p[0], K_BGL);
  d.entryCount = count;
  d.entries = entries;
  put(id, K_BIND_GROUP, wgpuDeviceCreateBindGroup(gDevice, &d));
  free(entries);
  return 0;
}

int tsn_gpu_destroy(void *ud, uint32_t id) {
  (void)ud;
  if (id >= gCap || !gObj[id]) return 0;
  if (gKind[id] == K_BUFFER) wgpuBufferRelease(gObj[id]);
  else if (gKind[id] == K_TEXTURE) wgpuTextureRelease(gObj[id]);
  gObj[id] = NULL;
  gKind[id] = K_NONE;
  return 0;
}

int tsn_gpu_render_pass(void *ud, uint32_t target, const float *clear, size_t nclear, const uint32_t *c, size_t n) {
  (void)ud;
  WGPUSurfaceTexture st = {0};
  WGPUTextureView view = NULL;
  bool toSurface = target == 0 && gHaveSurface;
  bool ownView = false;

  if (target == 0) {
    if (gHaveSurface) {
      wgpuSurfaceGetCurrentTexture(gSurface, &st);
      if (st.status != WGPUSurfaceGetCurrentTextureStatus_SuccessOptimal &&
          st.status != WGPUSurfaceGetCurrentTextureStatus_SuccessSuboptimal) {
        if (st.texture) wgpuTextureRelease(st.texture);
        configure_surface();   // the window changed under us; the next frame draws
        return 0;
      }
      view = wgpuTextureCreateView(st.texture, NULL);
    } else {
      view = wgpuTextureCreateView(gOffscreen, NULL);
    }
    ownView = true;
  } else {
    view = get(target, K_VIEW);
    if (!view) return 1;
  }

  WGPURenderPassColorAttachment att = {0};
  att.view = view;
  att.depthSlice = WGPU_DEPTH_SLICE_UNDEFINED;
  att.loadOp = WGPULoadOp_Clear;
  att.storeOp = WGPUStoreOp_Store;
  if (nclear >= 4) att.clearValue = (WGPUColor){ clear[0], clear[1], clear[2], clear[3] };
  WGPURenderPassDescriptor rp = {0};
  rp.colorAttachmentCount = 1;
  rp.colorAttachments = &att;

  WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(gDevice, NULL);
  WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(enc, &rp);
  size_t i = 0;
  while (i < n) {
    uint32_t op = c[i];
    if (op == 1 && i + 1 < n) {
      WGPURenderPipeline p = get(c[i + 1], K_PIPELINE);
      if (p) wgpuRenderPassEncoderSetPipeline(pass, p);
      i += 2;
    } else if (op == 2 && i + 2 < n) {
      WGPUBindGroup g = get(c[i + 2], K_BIND_GROUP);
      if (g) wgpuRenderPassEncoderSetBindGroup(pass, c[i + 1], g, 0, NULL);
      i += 3;
    } else if (op == 3 && i + 2 < n) {
      WGPUBuffer b = get(c[i + 2], K_BUFFER);
      if (b) wgpuRenderPassEncoderSetVertexBuffer(pass, c[i + 1], b, 0, WGPU_WHOLE_SIZE);
      i += 3;
    } else if (op == 4 && i + 2 < n) {
      WGPUBuffer b = get(c[i + 1], K_BUFFER);
      if (b) wgpuRenderPassEncoderSetIndexBuffer(pass, b, (WGPUIndexFormat)c[i + 2], 0, WGPU_WHOLE_SIZE);
      i += 3;
    } else if (op == 5 && i + 5 < n) {
      wgpuRenderPassEncoderDrawIndexed(pass, c[i + 1], c[i + 2], c[i + 3], (int32_t)c[i + 4], c[i + 5]);
      i += 6;
    } else if (op == 6 && i + 4 < n) {
      uint32_t x = c[i + 1], y = c[i + 2], w = c[i + 3], h = c[i + 4];
      uint32_t tw = target == 0 ? gWidth : UINT32_MAX, th = target == 0 ? gHeight : UINT32_MAX;
      if (x > tw) x = tw;
      if (y > th) y = th;
      if (w > tw - x) w = tw - x;
      if (h > th - y) h = th - y;
      wgpuRenderPassEncoderSetScissorRect(pass, x, y, w, h);
      i += 5;
    } else if (op == 7 && i + 4 < n) {
      wgpuRenderPassEncoderDraw(pass, c[i + 1], c[i + 2], c[i + 3], c[i + 4]);
      i += 5;
    } else {
      break;
    }
  }
  wgpuRenderPassEncoderEnd(pass);
  wgpuRenderPassEncoderRelease(pass);
  WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, NULL);
  wgpuQueueSubmit(gQueue, 1, &cb);
  wgpuCommandBufferRelease(cb);
  wgpuCommandEncoderRelease(enc);

  if (toSurface) wgpuSurfacePresent(gSurface);
  if (ownView) wgpuTextureViewRelease(view);
  if (st.texture) wgpuTextureRelease(st.texture);
  return 0;
}

static bool gMapped = false;
static void on_map(WGPUMapAsyncStatus status, WGPUStringView msg, void *u1, void *u2) {
  (void)msg; (void)u1; (void)u2;
  gMapped = status == WGPUMapAsyncStatus_Success;
}

uint8_t *tsn_gpu_read_frame(uint32_t *width, uint32_t *height) {
  if (!gOffscreen) return NULL;
  uint32_t stride = (gWidth * 4 + 255) & ~255u;
  WGPUBufferDescriptor bd = {0};
  bd.usage = WGPUBufferUsage_CopyDst | WGPUBufferUsage_MapRead;
  bd.size = (uint64_t)stride * gHeight;
  WGPUBuffer buf = wgpuDeviceCreateBuffer(gDevice, &bd);

  WGPUCommandEncoder enc = wgpuDeviceCreateCommandEncoder(gDevice, NULL);
  WGPUTexelCopyTextureInfo src = {0};
  src.texture = gOffscreen;
  src.aspect = WGPUTextureAspect_All;
  WGPUTexelCopyBufferInfo dst = {0};
  dst.buffer = buf;
  dst.layout = (WGPUTexelCopyBufferLayout){ 0, stride, gHeight };
  WGPUExtent3D size = { gWidth, gHeight, 1 };
  wgpuCommandEncoderCopyTextureToBuffer(enc, &src, &dst, &size);
  WGPUCommandBuffer cb = wgpuCommandEncoderFinish(enc, NULL);
  wgpuQueueSubmit(gQueue, 1, &cb);
  wgpuCommandBufferRelease(cb);
  wgpuCommandEncoderRelease(enc);

  WGPUBufferMapCallbackInfo mcb = {0};
  mcb.mode = WGPUCallbackMode_AllowSpontaneous;
  mcb.callback = on_map;
  gMapped = false;
  wgpuBufferMapAsync(buf, WGPUMapMode_Read, 0, bd.size, mcb);
  wgpuDevicePoll(gDevice, true, NULL);
  if (!gMapped) { wgpuBufferRelease(buf); return NULL; }

  const uint8_t *mapped = wgpuBufferGetConstMappedRange(buf, 0, bd.size);
  uint8_t *out = malloc((size_t)gWidth * gHeight * 4);
  for (uint32_t y = 0; y < gHeight; y++) memcpy(out + (size_t)y * gWidth * 4, mapped + (size_t)y * stride, gWidth * 4);
  wgpuBufferUnmap(buf);
  wgpuBufferRelease(buf);
  *width = gWidth;
  *height = gHeight;
  return out;
}
