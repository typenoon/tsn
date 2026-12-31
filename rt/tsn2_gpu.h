// tsn2_gpu.h — natives of tsn:gpu (lib/node/tsn/gpu.ts) over gpu/'s libtsn_gpu.a (wgpu-native behind a table of objects
// addressed by ids the TypeScript side allocates). Included by tsn2_node.h when the program's link set has "gpu"
// (src/lir_opt.rs: it calls a __tsn2_gpu_ native). Every native is flat: numbers, strings and typed arrays in, a number
// or an ArrayBuffer out; descriptors are packed into Uint32Arrays by the TypeScript side.
#ifndef TSN2_GPU_H
#define TSN2_GPU_H

extern bool tsn_gpu_start(void *metalLayer, uint32_t width, uint32_t height);
extern void tsn_gpu_resize(uint32_t width, uint32_t height);
extern uint8_t *tsn_gpu_read_frame(uint32_t *width, uint32_t *height);
extern int tsn_gpu_create_buffer(void *ud, uint32_t id, double size, double usage);
extern int tsn_gpu_write_buffer(void *ud, uint32_t id, double offset, const uint8_t *data, size_t n);
extern int tsn_gpu_create_texture(void *ud, uint32_t id, double width, double height, double format, double usage);
extern int tsn_gpu_write_texture(void *ud, uint32_t id, double width, double height, double bytesPerRow, const uint8_t *data, size_t n);
extern int tsn_gpu_create_view(void *ud, uint32_t id, uint32_t texture);
extern int tsn_gpu_create_sampler(void *ud, uint32_t id, uint8_t linear, uint8_t repeat);
extern int tsn_gpu_create_shader(void *ud, uint32_t id, const uint8_t *code, size_t n);
extern int tsn_gpu_create_bind_group_layout(void *ud, uint32_t id, const uint32_t *entries, size_t n);
extern int tsn_gpu_create_pipeline_layout(void *ud, uint32_t id, const uint32_t *layouts, size_t n);
extern int tsn_gpu_create_pipeline(void *ud, uint32_t id, const uint32_t *desc, size_t n, const uint8_t *vs, size_t vsn, const uint8_t *fs, size_t fsn);
extern int tsn_gpu_create_bind_group(void *ud, uint32_t id, const uint32_t *desc, size_t n);
extern int tsn_gpu_destroy(void *ud, uint32_t id);
extern int tsn_gpu_render_pass(void *ud, uint32_t target, const float *clear, size_t nclear, const uint32_t *cmds, size_t n);

// a typed-array argument as bytes (NULL / 0 for anything else)
TSN2_FN const uint8_t *tsn2_gpu_bytes(TsnV v, size_t *n) {
  if (!tsn2_is_bytes(v)) { *n = 0; return NULL; }
  TsnTA2 *t = tsn2_ta(v); *n = tsn2_ta_bytes(t); return tsn2_ta_ptr(t);
}
#define TSN2_GPU_ID(v) ((uint32_t)tsn2_tonum(v))

// layer: a CAMetalLayer address from tsn:window (0: draw into an offscreen image). true when a device came up
TSN2_FN TsnV __tsn2_gpu_start(TsnV layer, TsnV w, TsnV h) {
  return tsn2_bool(tsn_gpu_start((void *)(uintptr_t)tsn2_tonum(layer), (uint32_t)tsn2_tonum(w), (uint32_t)tsn2_tonum(h)));
}
TSN2_FN TsnV __tsn2_gpu_resize(TsnV w, TsnV h) { tsn_gpu_resize((uint32_t)tsn2_tonum(w), (uint32_t)tsn2_tonum(h)); return TSN2_UNDEF; }
// the last offscreen frame: an ArrayBuffer of width * height BGRA8 pixels after an 8-byte header (u32 width, u32 height)
TSN2_FN TsnV __tsn2_gpu_read_frame(void) {
  uint32_t w = 0, h = 0; uint8_t *px = tsn_gpu_read_frame(&w, &h);
  if (!px) return TSN2_UNDEF;
  size_t n = (size_t)w * h * 4;
  TsnV ab = tsn2_abuf_new(NULL, n + 8);
  if (tsn2_is_abuf(ab)) { uint8_t *p = tsn2_abuf(ab)->p; memcpy(p, &w, 4); memcpy(p + 4, &h, 4); memcpy(p + 8, px, n); }
  free(px);
  return ab;
}
TSN2_FN TsnV __tsn2_gpu_create_buffer(TsnV id, TsnV size, TsnV usage) { tsn_gpu_create_buffer(NULL, TSN2_GPU_ID(id), tsn2_tonum(size), tsn2_tonum(usage)); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_gpu_write_buffer(TsnV id, TsnV off, TsnV data) {
  size_t n; const uint8_t *p = tsn2_gpu_bytes(data, &n);
  tsn_gpu_write_buffer(NULL, TSN2_GPU_ID(id), tsn2_tonum(off), p, n); return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_gpu_create_texture(TsnV id, TsnV w, TsnV h, TsnV format, TsnV usage) {
  tsn_gpu_create_texture(NULL, TSN2_GPU_ID(id), tsn2_tonum(w), tsn2_tonum(h), tsn2_tonum(format), tsn2_tonum(usage)); return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_gpu_write_texture(TsnV id, TsnV w, TsnV h, TsnV bpr, TsnV data) {
  size_t n; const uint8_t *p = tsn2_gpu_bytes(data, &n);
  tsn_gpu_write_texture(NULL, TSN2_GPU_ID(id), tsn2_tonum(w), tsn2_tonum(h), tsn2_tonum(bpr), p, n); return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_gpu_create_view(TsnV id, TsnV tex) { tsn_gpu_create_view(NULL, TSN2_GPU_ID(id), TSN2_GPU_ID(tex)); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_gpu_create_sampler(TsnV id, TsnV linear, TsnV repeat) {
  tsn_gpu_create_sampler(NULL, TSN2_GPU_ID(id), tsn2_truthy(linear), tsn2_truthy(repeat)); return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_gpu_create_shader(TsnV id, TsnV code) {
  size_t n; char *s = tsn2_node_utf8(code, &n);
  tsn_gpu_create_shader(NULL, TSN2_GPU_ID(id), (const uint8_t *)s, n); free(s); return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_gpu_create_bind_group_layout(TsnV id, TsnV entries) {
  size_t n; const uint8_t *p = tsn2_gpu_bytes(entries, &n);
  tsn_gpu_create_bind_group_layout(NULL, TSN2_GPU_ID(id), (const uint32_t *)p, n / 4); return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_gpu_create_pipeline_layout(TsnV id, TsnV layouts) {
  size_t n; const uint8_t *p = tsn2_gpu_bytes(layouts, &n);
  tsn_gpu_create_pipeline_layout(NULL, TSN2_GPU_ID(id), (const uint32_t *)p, n / 4); return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_gpu_create_pipeline(TsnV id, TsnV desc, TsnV vs, TsnV fs) {
  size_t n, vn, fn; const uint8_t *p = tsn2_gpu_bytes(desc, &n);
  char *v = tsn2_node_utf8(vs, &vn), *f = tsn2_node_utf8(fs, &fn);
  tsn_gpu_create_pipeline(NULL, TSN2_GPU_ID(id), (const uint32_t *)p, n / 4, (const uint8_t *)v, vn, (const uint8_t *)f, fn);
  free(v); free(f); return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_gpu_create_bind_group(TsnV id, TsnV desc) {
  size_t n; const uint8_t *p = tsn2_gpu_bytes(desc, &n);
  tsn_gpu_create_bind_group(NULL, TSN2_GPU_ID(id), (const uint32_t *)p, n / 4); return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_gpu_destroy(TsnV id) { tsn_gpu_destroy(NULL, TSN2_GPU_ID(id)); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_gpu_render_pass(TsnV target, TsnV clear, TsnV cmds) {
  size_t nc, n; const uint8_t *c = tsn2_gpu_bytes(clear, &nc), *p = tsn2_gpu_bytes(cmds, &n);
  tsn_gpu_render_pass(NULL, TSN2_GPU_ID(target), (const float *)c, nc / 4, (const uint32_t *)p, n / 4); return TSN2_UNDEF;
}
#endif
