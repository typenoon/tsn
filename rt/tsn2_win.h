// tsn2_win.h — natives of tsn:window and tsn:text (lib/node/tsn/window.ts, text.ts) over win/'s libtsn_win.a (AppKit and
// CoreText). Included by tsn2_node.h when the program's link set has "win" (src/lir_opt.rs: it calls a __tsn2_win_ or
// __tsn2_text_ native). No native here calls back into the script: input is queued natively and the script drains it.
#ifndef TSN2_WIN_H
#define TSN2_WIN_H

extern void *tsn_win_open(double width, double height, const char *title);
extern int tsn_win_fd(void);
extern int tsn_win_pump(void);
extern int tsn_win_event(double v[6], const char **text);
extern void tsn_win_size(double v[3]);
extern void tsn_win_set_title(const char *title);
extern void tsn_win_set_cursor(int kind);
extern void tsn_win_copy(const char *text);
extern char *tsn_win_pick(bool folders, bool files);
extern void tsn_win_menus(const char *spec);
extern void tsn_win_close(void);
extern void tsn_win_move_by(double dx, double dy);
extern bool tsn_win_dark(void);
extern void tsn_win_set_appearance(int mode);
extern void tsn_win_text_input(bool on, double x, double y, double w, double h);
extern uint8_t *tsn_win_image(const char *path, int maxSide, int *width, int *height);
extern bool tsn_text_font(int font, int kind, double px);
extern double tsn_text_metric(int font, int which);
extern uint8_t *tsn_text_glyph(int font, uint32_t codepoint, double *advance, int *width, int *height);

TSN2_VAR const char *tsn2_win_text;   // the text of the event taken last (owned by the library)

// the window's Metal layer as a number (0: no window)
TSN2_FN TsnV __tsn2_win_open(TsnV w, TsnV h, TsnV title) {
  char *t = tsn2_node_cstr(title);
  void *layer = tsn_win_open(tsn2_tonum(w), tsn2_tonum(h), t);
  free(t);
  return tsn2_num((double)(uintptr_t)layer);
}
TSN2_FN TsnV __tsn2_win_fd(void) { return tsn2_num((double)tsn_win_fd()); }
TSN2_FN TsnV __tsn2_win_pump(void) { return tsn2_num((double)tsn_win_pump()); }
// the oldest event: its kind (0: none); out is a Float64Array of at least 6 elements
TSN2_FN TsnV __tsn2_win_event(TsnV out) {
  double v[6] = {0};
  int kind = tsn_win_event(v, &tsn2_win_text);
  if (tsn2_is_bytes(out) && tsn2_ta_bytes(tsn2_ta(out)) >= sizeof v) memcpy(tsn2_ta_ptr(tsn2_ta(out)), v, sizeof v);
  return tsn2_num((double)kind);
}
TSN2_FN TsnV __tsn2_win_event_text(void) { return tsn2_win_text ? tsn2_node_str(tsn2_win_text) : tsn2_node_str(""); }
TSN2_FN TsnV __tsn2_win_size(TsnV out) {
  double v[3]; tsn_win_size(v);
  if (tsn2_is_bytes(out) && tsn2_ta_bytes(tsn2_ta(out)) >= sizeof v) memcpy(tsn2_ta_ptr(tsn2_ta(out)), v, sizeof v);
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_win_set_title(TsnV s) { char *t = tsn2_node_cstr(s); tsn_win_set_title(t); free(t); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_win_set_cursor(TsnV k) { tsn_win_set_cursor(tsn2_node_int(k)); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_win_copy(TsnV s) { char *t = tsn2_node_cstr(s); tsn_win_copy(t); free(t); return TSN2_UNDEF; }
// a path, or "" when the panel was cancelled
TSN2_FN TsnV __tsn2_win_pick(TsnV folders, TsnV files) {
  char *p = tsn_win_pick(tsn2_truthy(folders), tsn2_truthy(files));
  TsnV r = tsn2_node_str(p ? p : "");
  free(p);
  return r;
}
TSN2_FN TsnV __tsn2_win_menus(TsnV s) { char *t = tsn2_node_cstr(s); tsn_win_menus(t); free(t); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_win_close(void) { tsn_win_close(); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_win_move_by(TsnV dx, TsnV dy) { tsn_win_move_by(tsn2_tonum(dx), tsn2_tonum(dy)); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_win_dark(void) { return tsn2_bool(tsn_win_dark()); }
TSN2_FN TsnV __tsn2_win_text_input(TsnV on, TsnV x, TsnV y, TsnV w, TsnV h) {
  tsn_win_text_input(tsn2_truthy(on), tsn2_tonum(x), tsn2_tonum(y), tsn2_tonum(w), tsn2_tonum(h));
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_win_set_appearance(TsnV mode) { tsn_win_set_appearance(tsn2_node_int(mode)); return TSN2_UNDEF; }
// an image file: an ArrayBuffer of an 8-byte header (u32 width, u32 height) and width * height RGBA8 pixels
TSN2_FN TsnV __tsn2_win_image(TsnV path, TsnV maxSide) {
  char *p = tsn2_node_cstr(path);
  int w = 0, h = 0;
  uint8_t *px = tsn_win_image(p, tsn2_node_int(maxSide), &w, &h);
  free(p);
  if (!px) return TSN2_UNDEF;
  size_t n = (size_t)w * (size_t)h * 4;
  TsnV ab = tsn2_abuf_new(NULL, n + 8);
  if (tsn2_is_abuf(ab)) {
    uint8_t *q = tsn2_abuf(ab)->p; uint32_t uw = (uint32_t)w, uh = (uint32_t)h;
    memcpy(q, &uw, 4); memcpy(q + 4, &uh, 4); memcpy(q + 8, px, n);
  }
  free(px);
  return ab;
}

TSN2_FN TsnV __tsn2_text_font(TsnV font, TsnV kind, TsnV px) { return tsn2_bool(tsn_text_font(tsn2_node_int(font), tsn2_node_int(kind), tsn2_tonum(px))); }
TSN2_FN TsnV __tsn2_text_metric(TsnV font, TsnV which) { return tsn2_num(tsn_text_metric(tsn2_node_int(font), tsn2_node_int(which))); }
// one glyph: an ArrayBuffer of a 16-byte header (f64 advance, u32 width, u32 height) and width * height RGBA8 pixels
TSN2_FN TsnV __tsn2_text_glyph(TsnV font, TsnV cp) {
  double adv = 0; int w = 0, h = 0;
  uint8_t *px = tsn_text_glyph(tsn2_node_int(font), (uint32_t)tsn2_tonum(cp), &adv, &w, &h);
  if (!px) return TSN2_UNDEF;
  size_t n = (size_t)w * (size_t)h * 4;
  TsnV ab = tsn2_abuf_new(NULL, n + 16);
  if (tsn2_is_abuf(ab)) {
    uint8_t *p = tsn2_abuf(ab)->p; uint32_t uw = (uint32_t)w, uh = (uint32_t)h;
    memcpy(p, &adv, 8); memcpy(p + 8, &uw, 4); memcpy(p + 12, &uh, 4); memcpy(p + 16, px, n);
  }
  free(px);
  return ab;
}
#endif
