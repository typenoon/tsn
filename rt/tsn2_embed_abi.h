#ifndef TSN2_EMBED_ABI_H
#define TSN2_EMBED_ABI_H
#if TSN2_RT_UNIT
// Included only after the generated host declarations in a single-TU library.
TSN2_VAR tsn_host tsn2_host_api;
TSN2_VAR TsnV tsn2_exports[TSN2_EXPORT_COUNT];
TSN2_VAR __thread char tsn2_embed_message[1024];

const char *tsn_embed_last_error(void) { return tsn2_embed_message; }

TSN2_FN int tsn2_embed_reject(int status, const char *why) {
  snprintf(tsn2_embed_message, sizeof(tsn2_embed_message), "%s", why);
  return status;
}
TSN2_FN int tsn2_embed_finish(int status, bool closing) {
  if (closing) {
    memset(&tsn2_host_api, 0, sizeof(tsn2_host_api));
    memset(tsn2_exports, 0, sizeof(tsn2_exports));
  }
  tsn2_embed_leave(closing);
  return status;
}
TSN2_FN int tsn2_embed_done(bool closing) {
  tsn2_embed_message[0] = 0;
  return tsn2_embed_finish(TSN_OK, closing);
}
TSN2_FN int tsn2_embed_fail(int status, const char *why, bool closing) {
  snprintf(tsn2_embed_message, sizeof(tsn2_embed_message), "%s", why);
  return tsn2_embed_finish(status, closing);
}
TSN2_FN int tsn2_embed_exception(bool closing) {
  TsnV exc = tsn2_catch();
  TsnV text = tsn2_tostr(exc);
  if (tsn2_pend || !tsn2_isstr(text))
    return tsn2_embed_fail(TSN_ERR_EXCEPTION, "exception (string conversion failed)", closing);
  char *str = tsn2_node_utf8(text, NULL);
  snprintf(tsn2_embed_message, sizeof(tsn2_embed_message), "%s", str);
  free(str);
  return tsn2_embed_finish(TSN_ERR_EXCEPTION, closing);
}
TSN2_FN bool tsn2_embed_handle(TsnV x) {
  return tsn2_isnum(x) && tsn2_d(x) >= 0.0 && tsn2_d(x) <= UINT32_MAX && tsn2_d(x) == (double)(uint32_t)tsn2_d(x);
}
TSN2_FN TsnV __tsn2_embed_capture(TsnV index, TsnV f) {
  if (!tsn2_embed_handle(index) || tsn2_d(index) >= TSN2_EXPORT_COUNT) {
    tsn2_raise(TSN2_E_TYPE, "invalid export index");
    return TSN2_UNDEF;
  }
  tsn2_exports[(size_t)tsn2_d(index)] = f;
  return TSN2_UNDEF;
}
TSN2_FN int tsn2_embed_ready(void) {
  if (tsn2_pend) return tsn2_embed_exception(true);
  for (size_t i = 0; i < TSN2_EXPORT_COUNT; ++i)
    if (!tsn2_iscallable(tsn2_exports[i]))
      return tsn2_embed_fail(TSN_ERR_RESULT, "uninitialized export", true);
  return tsn2_embed_done(false);
}

// UTF-8 bytes bound the resulting UTF-16 unit count. Reject oversize spans
// before reading them, keeping the decoder below tsn2_salloc{1,2}'s limit.
TSN2_FN bool tsn2_embed_decode(const uint8_t *src, size_t n, TsnV *out) {
  if ((!src && n) || n > (1u << 29) - 24) return false;
  TsnStr2 *s = n ? tsn2_utf8_decode(src, n, true) : tsn2_str_empty();
  if (!s) return false;
  *out = tsn2_sv(s);
  return true;
}

typedef struct { const uint8_t *p; size_t n; char *owned; } TsnEmbedText2;
// All string arguments are already flat or slices. From here to the return
// of the synchronous callback there is no further GC or JS execution.
TSN2_FN TsnEmbedText2 tsn2_embed_utf8(TsnV x) {
  TsnStr2 *s = tsn2_s(x);
  uint32_t off;
  TsnStr2 *f = tsn2_flat_at(s, &off);
  if (f->kind == TSN2_S1) {
    const uint8_t *p = tsn2_s1p(f) + off;
    if (tsn2_ascii_run(p, 0, s->len) == s->len)
      return (TsnEmbedText2){p, s->len, NULL};
  }
  size_t n;
  char *p = tsn2_node_utf8(x, &n);
  return (TsnEmbedText2){(const uint8_t *)p, n, p};
}

#ifdef TSN2_EMBED_VIEWS
TSN2_FN bool tsn2_embed_view_ok(TsnV x, uint32_t ek) {
  if (!tsn2_is_bytes(x)) return false;
  TsnTA2 *v = tsn2_ta(x);
  if (v->ek != ek || !tsn2_is_abuf(v->ab)) return false;
  TsnAB2 *b = tsn2_abuf(v->ab);
  return !b->shared && !b->detached && v->off <= b->len &&
         v->len <= (b->len - v->off) / tsn2_ek_size[ek];
}
TSN2_VAR TsnHC2 *tsn2_embed_shapes[9];
TSN2_FN TsnV __tsn2_embed_views(void) {
  for (uint32_t ek = 0; ek < 9; ++ek) {
    TsnV ctor = tsn2_getc(tsn2_ov(tsn2_global), tsn2_ek_name[ek]);
    if (tsn2_pend) return TSN2_UNDEF;
    if (!tsn2_isfn(ctor)) {
      tsn2_raise(TSN2_E_TYPE, "missing typed array constructor");
      return TSN2_UNDEF;
    }
    tsn2_embed_shapes[ek] = tsn2_bytes_proto_h(ctor);
    if (tsn2_pend) return TSN2_UNDEF;
  }
  return TSN2_UNDEF;
}
// A TS function may keep its argument after returning to Rust. Never give
// the collector a view into a caller's stack or reclaimable host allocation.
TSN2_FN TsnV tsn2_embed_copy(const void *src, size_t count, uint32_t ek) {
  TsnV v = tsn2_ta_alloc(tsn2_embed_shapes[ek], ek, count);
  if (!tsn2_pend && count) memcpy(tsn2_ta_ptr(tsn2_ta(v)), src, count * tsn2_ek_size[ek]);
  return v;
}
#endif

int tsn_embed_step(int *pending) {
  if (!tsn2_embed_enter(__builtin_frame_address(0), false)) return tsn2_embed_reject(TSN_ERR_STATE, "runtime unavailable on this thread or in this state");
  if (!pending) return tsn2_embed_fail(TSN_ERR_ARGUMENT, "null pending pointer", false);
  bool more = tsn2_embed_step();
  if (tsn2_pend) return tsn2_embed_exception(false);
  *pending = more;
  return tsn2_embed_done(false);
}
int tsn_embed_close(void) {
  if (!tsn2_embed_enter(__builtin_frame_address(0), false)) return tsn2_embed_reject(TSN_ERR_STATE, "runtime unavailable on this thread or in this state");
  return tsn2_embed_done(true);
}
#endif
#endif
