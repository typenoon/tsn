// tsn2_fetchnet.h — fetch's transport natives (lib/node/internal/fetch_net.ts) over v1's Rust HTTP client
// (net/, libtsn_net.a: tokio + hyper + rustls on its own thread; its C interface is described at the top of
// net/src/lib.rs). Compiled only when the program's link set has net (TSN2_NET, src/lir_opt.rs link_set: the program
// calls a __tsn2_net_ native); tools/v2-libs.sh then links net/target/release/libtsn_net.a -lpthread -ldl.
//
// Threads and the heap: the Rust side never sees a JS value. Requests go in as malloc'd / stack bytes (copied by Rust
// before tsn_net_start returns); events come back as Rust-owned buffers that this file copies into JS values on the
// main thread and frees. Rust signals new events on an eventfd (tsn_net_fd); fetch_net.ts watches it with the loop's
// __tsn2_io_watch (ref'd while a request waits for an event, so a pending fetch keeps the process alive), then drains
// the queue with __tsn2_net_poll. Nothing here blocks.
//
// Event access: __tsn2_net_poll() takes the next event (its kind, 0 when none) and keeps it as the current one until
// the next poll; __tsn2_net_ev_* read its fields.
#ifndef TSN2_FETCHNET_H
#define TSN2_FETCHNET_H

typedef struct { uint64_t id; int32_t kind, status, redirected; uint8_t *data; size_t len; } TsnNetEvent2;
typedef struct { const char *method; size_t method_len; const char *url; size_t url_len; const char *headers; size_t headers_len;
                 const char *body; size_t body_len; int32_t has_body, redirect; } TsnNetRequest2;
extern int tsn_net_fd(void);
extern uint64_t tsn_net_start(const TsnNetRequest2 *req);
extern int tsn_net_poll(TsnNetEvent2 *out);
extern void tsn_net_free(uint8_t *data, size_t len);
extern void tsn_net_consumed(uint64_t id, size_t n);
extern void tsn_net_cancel(uint64_t id);
extern uint8_t *tsn_net_idna(const char *domain, size_t len, int32_t unicode, size_t *out_len);

// Synchronous conversion for node:url. This only uses the HTTP client's IDNA tables.
TSN2_FN TsnV __tsn2_net_idna(TsnV domain, TsnV unicode) {
  size_t len, out_len;
  char *input = tsn2_node_utf8(domain, &len);
  uint8_t *out = tsn_net_idna(input, len, tsn2_truthy(unicode), &out_len);
  free(input);
  if (!out) return tsn2_node_str("");
  TsnV result = tsn2_node_from_utf8((const char *)out, out_len);
  tsn_net_free(out, out_len);
  return result;
}

TSN2_VAR TsnNetEvent2 tsn2_netev;  // the current event (its data is Rust's until the next poll)

// the eventfd (starts the client's thread on first use)
TSN2_FN TsnV __tsn2_net_fd(void) { return tsn2_num((double)tsn_net_fd()); }

// Start a request: method, url, headers "name\nvalue\n..." (strings; values are byte strings, one char per byte), body
// (a Uint8Array, or null for none), redirect 0 follow / 1 error / 2 manual. The request id (>= 1).
TSN2_FN TsnV __tsn2_net_start(TsnV method, TsnV url, TsnV headers, TsnV body, TsnV redirect) {
  TsnBuf2 m = {0}, u = {0}, h = {0};
  tsn2_str_utf8out(&m, tsn2_s(method));
  tsn2_str_utf8out(&u, tsn2_s(url));
  tsn2_str_utf8out(&h, tsn2_s(headers));
  const char *bp = NULL; size_t bn = 0; int has = 0;
  if (tsn2_is_bytes(body)) { TsnTA2 *t = tsn2_ta(body); bp = (const char *)tsn2_ta_ptr(t); bn = tsn2_ta_bytes(t); has = 1; }
  TsnNetRequest2 req = { m.p, m.n, u.p, u.n, h.p, h.n, bp, bn, has, (int32_t)tsn2_tonum(redirect) };
  uint64_t id = tsn_net_start(&req);
  free(m.p); free(u.p); free(h.p);
  return tsn2_num((double)id);
}

// Drain the eventfd's counter (or self-pipe on macOS) after a readiness callback; the queue is then emptied with __tsn2_net_poll.
TSN2_FN TsnV __tsn2_net_drain(void) {
#ifdef __APPLE__
  char buf[64]; while (read(tsn_net_fd(), buf, sizeof buf) > 0) {}
#else
  uint64_t n; ssize_t r = read(tsn_net_fd(), &n, sizeof n); (void)r;
#endif
  return TSN2_UNDEF;
}

// Take the next event: 1 head, 2 body chunk, 3 end, 4 error; 0 when the queue is empty.
TSN2_FN TsnV __tsn2_net_poll(void) {
  if (tsn2_netev.data) { tsn_net_free(tsn2_netev.data, tsn2_netev.len); tsn2_netev.data = NULL; tsn2_netev.len = 0; }
  if (!tsn_net_poll(&tsn2_netev)) { tsn2_netev.kind = 0; return tsn2_num(0); }
  return tsn2_num((double)tsn2_netev.kind);
}
TSN2_FN TsnV __tsn2_net_ev_id(void) { return tsn2_num((double)tsn2_netev.id); }
TSN2_FN TsnV __tsn2_net_ev_status(void) { return tsn2_num((double)tsn2_netev.status); }
TSN2_FN TsnV __tsn2_net_ev_redirected(void) { return tsn2_bool(tsn2_netev.redirected != 0); }
TSN2_FN TsnV __tsn2_net_ev_len(void) { return tsn2_num((double)tsn2_netev.len); }
// head / error events: the text (UTF-8; lines separated by \n, see net/src/lib.rs TsnNetEvent)
TSN2_FN TsnV __tsn2_net_ev_text(void) { return tsn2_sv(tsn2_str_utf8((const char *)tsn2_netev.data, tsn2_netev.len)); }
// chunk events: copy the bytes into the Uint8Array u8 (of __tsn2_net_ev_len() bytes)
TSN2_FN TsnV __tsn2_net_ev_copy(TsnV u8) {
  if (!tsn2_is_bytes(u8)) return tsn2_ta_need(u8);
  TsnTA2 *t = tsn2_ta(u8);
  size_t n = tsn2_ta_bytes(t) < tsn2_netev.len ? tsn2_ta_bytes(t) : tsn2_netev.len;
  if (n) memcpy(tsn2_ta_ptr(t), tsn2_netev.data, n);
  return TSN2_UNDEF;
}
// the reader took n bytes of request id's body (flow control: Rust pauses reading past 8 MB unconsumed)
TSN2_FN TsnV __tsn2_net_consumed(TsnV id, TsnV n) { tsn_net_consumed((uint64_t)tsn2_tonum(id), (size_t)tsn2_tonum(n)); return TSN2_UNDEF; }
// abort request id: no more events for it
TSN2_FN TsnV __tsn2_net_cancel(TsnV id) { tsn_net_cancel((uint64_t)tsn2_tonum(id)); return TSN2_UNDEF; }
#endif
