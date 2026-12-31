// The GPU half of the host: a table of wgpu-native objects addressed by the ids the TypeScript side allocates.
#ifndef TSN_GPU_H
#define TSN_GPU_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/** Start wgpu. `metalLayer` is a CAMetalLayer, or NULL to draw into an offscreen image (snapshot mode). */
bool tsn_gpu_start(void *metalLayer, uint32_t width, uint32_t height);
void tsn_gpu_resize(uint32_t width, uint32_t height);
/** Snapshot mode: copy the last frame as tightly packed BGRA8 rows. The caller frees the result. */
uint8_t *tsn_gpu_read_frame(uint32_t *width, uint32_t *height);

int tsn_gpu_create_buffer(void *ud, uint32_t id, double size, double usage);
int tsn_gpu_write_buffer(void *ud, uint32_t id, double offset, const uint8_t *data, size_t n);
int tsn_gpu_create_texture(void *ud, uint32_t id, double width, double height, double format, double usage);
int tsn_gpu_write_texture(void *ud, uint32_t id, double width, double height, double bytesPerRow, const uint8_t *data, size_t n);
int tsn_gpu_create_view(void *ud, uint32_t id, uint32_t texture);
int tsn_gpu_create_sampler(void *ud, uint32_t id, uint8_t linear, uint8_t repeat);
int tsn_gpu_create_shader(void *ud, uint32_t id, const uint8_t *code, size_t n);
int tsn_gpu_create_bind_group_layout(void *ud, uint32_t id, const uint32_t *entries, size_t n);
int tsn_gpu_create_pipeline_layout(void *ud, uint32_t id, const uint32_t *layouts, size_t n);
int tsn_gpu_create_pipeline(void *ud, uint32_t id, const uint32_t *desc, size_t n, const uint8_t *vs, size_t vsn, const uint8_t *fs, size_t fsn);
int tsn_gpu_create_bind_group(void *ud, uint32_t id, const uint32_t *desc, size_t n);
int tsn_gpu_destroy(void *ud, uint32_t id);
int tsn_gpu_render_pass(void *ud, uint32_t target, const float *clear, size_t nclear, const uint32_t *cmds, size_t n);

#endif
