// tsn2_bytes.h — ArrayBuffer / typed arrays / DataView / Buffer storage for v2 (natives of lib/node/internal/bytes.ts
// and lib/node/buffer.ts; included by tsn2_node.h). The classes and almost all their methods are TypeScript; this file
// holds the storage, element access, encodings and bulk byte operations.
//
// Layout: two built-in object kinds with internal fields after the header (like Map / Set): an ArrayBuffer (TSN2_K_ABUF)
// owns malloc'd bytes; a view (TSN2_K_BYTES: every typed array, Buffer, DataView) points at its ArrayBuffer object plus a
// byte offset, an element count and an element kind (EK_*; DataView is EK_DV and counts bytes). The one inline slot s0 holds
// the first named property (overflow from there), so user properties on a Buffer work as on any object.
// Integer-indexed [[Get]] / [[Set]] on a view go through tsn2_bytes_get / tsn2_bytes_set (called from the generic slow paths
// and the computed-key fast paths of tsn2_obj.h by kind).
//
// Not yet: BigInt64Array / BigUint64Array element access (no BigInt in v2 yet), resizable / detached buffers.
// The byte storage is a TSN2_GK_RAW block of the GC heap (non-moving), freed with its ArrayBuffer.
#ifndef TSN2_BYTES_H
#define TSN2_BYTES_H

enum { TSN2_EK_I8, TSN2_EK_U8, TSN2_EK_U8C, TSN2_EK_I16, TSN2_EK_U16, TSN2_EK_I32, TSN2_EK_U32, TSN2_EK_F32, TSN2_EK_F64, TSN2_EK_BI64, TSN2_EK_BU64, TSN2_EK_DV };
static const uint8_t tsn2_ek_size[12] = { 1, 1, 1, 2, 2, 4, 4, 4, 8, 8, 8, 1 };
static const char *const tsn2_ek_name[12] = { "Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array", "Uint16Array", "Int32Array", "Uint32Array", "Float32Array", "Float64Array", "BigInt64Array", "BigUint64Array", "DataView" };

// shared: a SharedArrayBuffer (same storage; one agent, so sharing changes no result: only the type checks differ)
// detached: a wasm memory's former buffer (tsn2_wasm.h); viewed: some view of it was made
typedef struct TsnAB2 { TsnHC2 *hc; TsnV s0; uint8_t *p; size_t len; uint8_t shared, detached, viewed; } TsnAB2;
typedef struct TsnTA2 { TsnHC2 *hc; TsnV s0; TsnV ab; size_t off, len; uint32_t ek; } TsnTA2;

// GC: the stack is scanned conservatively, so locals need no rooting (TSN2_B_ROOTS is a no-op kept for the call sites). The one GC pointer inside these objects (a
// view's `ab`) and the inline slot are traced by tsn2_bytes_trace (dispatched from the tracer by kind).
#ifdef TSN2_GC_H
#define TSN2_B_ROOTS(...) ((void)0)
TSN2_FN void *tsn2_bytes_obj(size_t n) { void *p = tsn2_alloc(TSN2_GK_OBJ, n); memset((char *)p + sizeof(TsnHC2 *), 0, n - sizeof(TsnHC2 *)); return p; }
#else
#define TSN2_B_ROOTS(...) ((void)0)
TSN2_FN void *tsn2_bytes_obj(size_t n) { void *p = calloc(1, n); if (!p) tsn2_oom(); return p; }
#endif

// ---- errors (Node-shaped; through the pending-exception flag once w-v2exc's tsn2_mk_error is there) ----
#ifdef TSN2_EXC_H
TSN2_FN TsnV tsn2_bytes_err(int kind, const char *code, const char *msg) {
  TsnV err = tsn2_mk_error(kind, tsn2_sv(tsn2_str_utf8(msg, strlen(msg))), TSN2_UNDEF, NULL);
  if (code) tsn2_put(tsn2_o(err), "code", tsn2_sv(tsn2_str_utf8(code, strlen(code))));
  tsn2_rethrow(err);
  return TSN2_UNDEF;
}
#define TSN2_B_TYPE TSN2_E_TYPE
#define TSN2_B_RANGE TSN2_E_RANGE
#else
TSN2_FN TsnV tsn2_bytes_err(int kind, const char *code, const char *msg) {
  tsn2_flush();
  fprintf(stderr, "%s%s%s%s: %s\n", kind ? "RangeError" : "TypeError", code ? " [" : "", code ? code : "", code ? "]" : "", msg);
  exit(1);
}
#define TSN2_B_TYPE 0
#define TSN2_B_RANGE 1
#endif

// ---- kinds, hidden classes ----
static inline bool tsn2_is_abuf(TsnV v) { return tsn2_isobj(v) && tsn2_o(v)->hc->kind == TSN2_K_ABUF; }
static inline bool tsn2_is_bytes(TsnV v) { return tsn2_isobj(v) && tsn2_o(v)->hc->kind == TSN2_K_BYTES; }
static inline TsnAB2 *tsn2_abuf(TsnV v) { return (TsnAB2 *)tsn2_o(v); }
static inline TsnTA2 *tsn2_ta(TsnV v) { return (TsnTA2 *)tsn2_o(v); }
static inline __attribute__((always_inline)) uint8_t *tsn2_ta_ptr(TsnTA2 *t) { return tsn2_abuf(t->ab)->p + t->off; }
static inline size_t tsn2_ta_bytes(TsnTA2 *t) { return t->len * tsn2_ek_size[t->ek]; }

// root hidden class per (prototype, kind): instances of each class (Uint8Array, Buffer, a user subclass) share one
TSN2_VAR struct { uint32_t kind; TsnHC2 *hc; } *tsn2_bytes_hcs;   // hidden classes only (not collected): no GC pointer
TSN2_VAR uint32_t tsn2_bytes_nhc; TSN2_VAR uint32_t tsn2_bytes_caphc;
TSN2_FN TsnHC2 *tsn2_bytes_root(TsnObj2 *proto, uint32_t kind) {
  for (uint32_t i = 0; i < tsn2_bytes_nhc; i++) if (tsn2_bytes_hcs[i].hc->proto == proto && tsn2_bytes_hcs[i].kind == kind) return tsn2_bytes_hcs[i].hc;
  if (tsn2_bytes_nhc == tsn2_bytes_caphc) { tsn2_bytes_caphc = tsn2_bytes_caphc ? 2 * tsn2_bytes_caphc : 8; tsn2_bytes_hcs = realloc(tsn2_bytes_hcs, sizeof *tsn2_bytes_hcs * tsn2_bytes_caphc); }
  TsnHC2 *h = tsn2_hc_newroot(1, kind, proto);
  tsn2_bytes_hcs[tsn2_bytes_nhc].kind = kind; tsn2_bytes_hcs[tsn2_bytes_nhc].hc = h; tsn2_bytes_nhc++;
  return h;
}
// the hidden class of views created with new.target nt (may run a getter: callers resolve it before holding values)
TSN2_FN TsnHC2 *tsn2_bytes_proto_h(TsnV nt);
// the prototype of instances created with new.target nt
TSN2_FN TsnObj2 *tsn2_bytes_proto(TsnV nt) {
  if (!tsn2_isobj(nt)) return tsn2_object_proto;
  TsnIC2 ic = {0};
  TsnV p = tsn2_get(nt, tsn2_k_prototype, &ic);
  return tsn2_isobj(p) ? tsn2_o(p) : tsn2_object_proto;
}
// ArrayBuffer.prototype, registered by bytes.ts at start (__tsn2_bytes_init): kept as the proto of ArrayBuffer's root class
TSN2_FN TsnHC2 *tsn2_bytes_proto_h(TsnV nt) { return tsn2_bytes_root(tsn2_bytes_proto(nt), TSN2_K_BYTES); }
TSN2_VAR TsnHC2 *tsn2_abuf_hc;
TSN2_VAR TsnHC2 *tsn2_dv_root;
static inline bool tsn2_isdv0(TsnV v) { return tsn2_isobj(v) && tsn2_o(v)->hc == tsn2_dv_root; }
// lib: a function lib implements in TypeScript that is a native intrinsic in V8 (ArrayBuffer, the typed arrays,
// DataView): Function.prototype.toString shows [native code] (tsn2_fnproto_tostring)
// Node's Buffer statics are properties assigned to a function, so enumerable: `for (k in Buffer) Safer[k] = Buffer[k]`
// (safer-buffer: asn1, iconv-lite) copies them. A class's static methods are not: redefined with the values they have
// (a pinned one stays pinned: the value is the same).
TSN2_FN TsnV __tsn2_statics_enum(TsnV c) {
  for (uint32_t i = 0; i < tsn2_o(c)->hc->nkeys; i++) {
    TsnObj2 *o = tsn2_o(c);
    TsnStr2 *k = o->hc->keys[i]; uint8_t a = tsn2_hc_attr(o->hc, i);
    if (!(a & TSN2_A_NOENUM) || (a & (TSN2_A_ACC | TSN2_A_NOCONF)) || tsn2_key_symbol(k) || tsn2_key_private(k) || k == tsn2_k_prototype || k == tsn2_k_name || k == tsn2_k_length) continue;
    tsn2_def_own(c, k, *tsn2_slot(o, i), (uint8_t)(a & ~(TSN2_A_NOENUM | TSN2_A_WATCH)));
  }
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_mark_native(TsnV f) { if (tsn2_isfn(f)) ((TsnFn2 *)tsn2_o(f))->flags |= TSN2_FN_BUILTIN; return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_bytes_init(TsnV ab_proto) { tsn2_abuf_hc = tsn2_bytes_root(tsn2_o(ab_proto), TSN2_K_ABUF); return TSN2_UNDEF; }
TSN2_FN TsnV __tsn2_dv_init(TsnV dv_proto) { tsn2_dv_root = tsn2_bytes_root(tsn2_o(dv_proto), TSN2_K_BYTES); return TSN2_UNDEF; }

#define TSN2_BYTES_MAX ((size_t)1 << 32)   // Node's kMaxLength is 2^53-1; here one buffer stays below 4 GiB
// zero: false when the caller writes all n bytes itself before the program sees them (a raw block is never read by the collector)
TSN2_FN TsnV tsn2_abuf_new_z(TsnHC2 *h, size_t n, bool zero) {
  if (!h) h = tsn2_abuf_hc ? tsn2_abuf_hc : tsn2_bytes_root(tsn2_object_proto, TSN2_K_ABUF);
#ifdef TSN2_GC_H
  uint8_t *p = (uint8_t *)(zero ? tsn2_alloc(TSN2_GK_RAW, n ? n : 1) : tsn2_alloc_noinit(TSN2_GK_RAW, n ? n : 1));
#else
  (void)zero;
  uint8_t *p = (uint8_t *)calloc(n ? n : 1, 1);
  if (!p) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_MEMORY_ALLOCATION_FAILED", "Array buffer allocation failed");
#endif
  TsnAB2 *a = (TsnAB2 *)tsn2_bytes_obj(sizeof(TsnAB2));
  a->hc = h; a->s0 = TSN2_UNDEF; a->p = p; a->len = n;
  return tsn2_ov((TsnObj2 *)a);
}
TSN2_FN TsnV tsn2_abuf_new(TsnHC2 *h, size_t n) { return tsn2_abuf_new_z(h, n, true); }
// a view of ab with hidden class h (tsn2_bytes_root(prototype, TSN2_K_BYTES))
TSN2_FN TsnV tsn2_view_new(TsnHC2 *h, uint32_t ek, TsnV ab, size_t off, size_t len) {
  TSN2_B_ROOTS(&ab);
  TsnTA2 *t = (TsnTA2 *)tsn2_bytes_obj(sizeof(TsnTA2));
  t->hc = h; t->s0 = TSN2_UNDEF; t->ab = ab; t->off = off; t->len = len; t->ek = ek;
  tsn2_abuf(ab)->viewed = 1;
  return tsn2_ov((TsnObj2 *)t);
}
TSN2_FN TsnV tsn2_ta_alloc(TsnHC2 *h, uint32_t ek, size_t len) {
  TsnV ab = tsn2_abuf_new(NULL, len * tsn2_ek_size[ek]);
  return tsn2_view_new(h, ek, ab, 0, len);
}
// bytes the caller fills: len bytes, not cleared
static inline TsnV tsn2_ta_alloc_u8_fill(TsnHC2 *h, size_t len) { return tsn2_view_new(h, TSN2_EK_U8, tsn2_abuf_new_z(NULL, len, false), 0, len); }

// ---- elements ----
TSN2_FN void tsn2_bytes_nobig(void) { tsn2_unsupported("BigInt64Array / BigUint64Array elements on this path"); }
static inline bool tsn2_ek_isbig(uint32_t ek) { return ek == TSN2_EK_BI64 || ek == TSN2_EK_BU64; }
static inline double tsn2_ek_load(const uint8_t *p, uint32_t ek) {
  switch (ek) {
    case TSN2_EK_I8: return (int8_t)p[0];
    case TSN2_EK_U8: case TSN2_EK_U8C: case TSN2_EK_DV: return p[0];
    case TSN2_EK_I16: { int16_t x; memcpy(&x, p, 2); return x; }
    case TSN2_EK_U16: { uint16_t x; memcpy(&x, p, 2); return x; }
    case TSN2_EK_I32: { int32_t x; memcpy(&x, p, 4); return x; }
    case TSN2_EK_U32: { uint32_t x; memcpy(&x, p, 4); return x; }
    case TSN2_EK_F32: { float x; memcpy(&x, p, 4); return x; }
    case TSN2_EK_F64: { double x; memcpy(&x, p, 8); return x; }
    default: tsn2_bytes_nobig(); return 0;
  }
}
// ToUint8Clamp: round half to even, NaN → 0
static inline uint8_t tsn2_u8clamp(double d) {
  if (!(d > 0)) return 0;
  if (d >= 255) return 255;
  double f = floor(d), r = d - f;
  if (r > 0.5) return (uint8_t)(f + 1);
  if (r < 0.5) return (uint8_t)f;
  return ((uint32_t)f & 1) ? (uint8_t)(f + 1) : (uint8_t)f;
}
static inline void tsn2_ek_store(uint8_t *p, uint32_t ek, double d) {
  switch (ek) {
    case TSN2_EK_I8: case TSN2_EK_U8: case TSN2_EK_DV: p[0] = (uint8_t)tsn2_toi32(d); return;
    case TSN2_EK_U8C: p[0] = tsn2_u8clamp(d); return;
    case TSN2_EK_I16: case TSN2_EK_U16: { uint16_t x = (uint16_t)tsn2_toi32(d); memcpy(p, &x, 2); return; }
    case TSN2_EK_I32: case TSN2_EK_U32: { int32_t x = tsn2_toi32(d); memcpy(p, &x, 4); return; }
    case TSN2_EK_F32: { float x = (float)d; memcpy(p, &x, 4); return; }
    case TSN2_EK_F64: memcpy(p, &d, 8); return;
    default: tsn2_bytes_nobig();
  }
}
// A canonical numeric string always terminates TypedArray property lookup.
// Map invalid numeric keys to an out-of-bounds index so [[Set]] still
// converts its value. Only ordinary keys (-1) may reach the prototype.
TSN2_FN int64_t tsn2_bytes_key(TsnObj2 *o, TsnStr2 *k) {
  TsnTA2 *t = (TsnTA2 *)o;
  if (o->hc->kind != TSN2_K_BYTES || t->ek == TSN2_EK_DV || !tsn2_maybe_numkey(k)) return -1;
  int64_t i = tsn2_index_key(k);
  if (i >= 0) return i;
  if (tsn2_str_is(k, "-0")) return INT64_MAX;
  double d = tsn2_tonum(tsn2_sv(k));   // CanonicalNumericIndexString: ToString(ToNumber(k)) is k
  if (d != d && !tsn2_str_is(k, "NaN")) return -1;
  return tsn2_str_eq(tsn2_s(tsn2_tostr(tsn2_num(d))), k) ? INT64_MAX : -1;
}
TSN2_FN int tsn2_bytes_has(TsnObj2 *o, TsnStr2 *k) {
  int64_t i = tsn2_bytes_key(o, k);
  return i < 0 ? -1 : i < (int64_t)((TsnTA2 *)o)->len;
}
TSN2_FN int64_t tsn2_bytes_len(TsnObj2 *o) { TsnTA2 *t = (TsnTA2 *)o; return t->ek == TSN2_EK_DV ? -1 : (int64_t)t->len; }
// BigInt elements (BigInt64Array / BigUint64Array, DataView get/setBig[U]Int64): 64 bits in two's complement
TSN2_FN TsnV tsn2_big_of64(uint64_t x, bool sgn) {
  bool neg = sgn && (int64_t)x < 0; uint64_t mag = neg ? (uint64_t)0 - x : x;
  return tsn2_big_new_w((const TsnBigW2 *)&mag, 1, neg);
}
// ToBigInt64 / ToBigUint64: the low 64 bits of ToBigInt(v) (V8's messages); false with an exception pending
TSN2_FN bool tsn2_to_big64(TsnV v, uint64_t *out) {
  if (tsn2_isobj(v)) { v = tsn2_toprim(v, 1); if (tsn2_pend) return false; }
  if (v == TSN2_TRUE || v == TSN2_FALSE) { *out = v == TSN2_TRUE; return true; }
  TsnBig2 *b; bool scratch = false;
  if (tsn2_isbig(v)) b = tsn2_b(v);
  else if (tsn2_isstr(v)) {
    if (!tsn2_str_to_big(tsn2_s(v), &b)) {
      char *c = tsn2_str_cstr(tsn2_s(v)); size_t n = strlen(c) + 40; char *m = (char *)malloc(n);
      snprintf(m, n, "Cannot convert %s to a BigInt", c); tsn2_raise(3 /* TSN2_E_SYNTAX */, m); free(m); free(c);
      return false;
    }
    scratch = true;
  } else {
    char *c = tsn2_str_cstr(tsn2_issym(v) ? tsn2_sym_text(tsn2_sym(v)) : tsn2_tostr_s(v));
    tsn2_throw_type_r("Cannot convert %s to a BigInt", c); free(c);
    return false;
  }
  uint64_t mag = (b->n > 0 ? b->l[0] : 0) | (b->n > 1 ? (uint64_t)b->l[1] << 32 : 0);
  *out = b->neg ? (uint64_t)0 - mag : mag;
  if (scratch) tsn2_big_free(b);
  return true;
}
// an element as a value (a BigInt for the 64-bit kinds: allocates)
TSN2_FN TsnV tsn2_ek_get(const uint8_t *p, uint32_t ek) {
  if (tsn2_ek_isbig(ek)) { uint64_t x; memcpy(&x, p, 8); return tsn2_big_of64(x, ek == TSN2_EK_BI64); }
  return tsn2_num(tsn2_ek_load(p, ek));
}
// a value converted for an element of kind ek (ToNumber or ToBigInt; may run user code): false with an exception pending
typedef struct { double d; uint64_t b; } TsnElv2;
TSN2_FN bool tsn2_ek_conv(TsnV v, uint32_t ek, TsnElv2 *e) {
  if (tsn2_ek_isbig(ek)) return tsn2_to_big64(v, &e->b);
  if (tsn2_isobj(v)) { v = tsn2_toprim(v, 1); if (tsn2_pend) return false; }
  if (tsn2_isbig(v)) { tsn2_throw_type_r("%s", "Cannot convert a BigInt value to a number"); return false; }
  e->d = tsn2_tonum(v);
  return !tsn2_pend;
}
TSN2_FN void tsn2_ek_put(uint8_t *p, uint32_t ek, TsnElv2 e) { if (tsn2_ek_isbig(ek)) memcpy(p, &e.b, 8); else tsn2_ek_store(p, ek, e.d); }
TSN2_FN bool tsn2_ek_mixed(uint32_t a, uint32_t b) {
  if (tsn2_ek_isbig(a) == tsn2_ek_isbig(b)) return false;
  tsn2_throw_type_r("%s", "Cannot mix BigInt and other types, use explicit conversions");
  return true;
}
// the GC tracer of both kinds: the inline slot (or its overflow pointer) and a view's ArrayBuffer
TSN2_FN void tsn2_bytes_trace(TsnObj2 *o) {
#ifdef TSN2_GC_H
  tsn2_visit_inline(o, 1);
  if (o->hc->kind == TSN2_K_BYTES) tsn2_visit_v(&((TsnTA2 *)o)->ab);
  else tsn2_visit_p((void **)(void *)&((TsnAB2 *)o)->p);
#else
  (void)o;
#endif
}
// computed keys: an integer number on a view (the fast path of tsn2_get_elem / tsn2_set_elem); false: the generic path
TSN2_FN bool tsn2_bytes_elem_get(TsnV o, TsnV k, TsnV *out) {
  if (!tsn2_isnum(k) || !tsn2_is_bytes(o)) return false;
  double d = tsn2_d(k);
  if (!(d >= 0 && d == (double)(int64_t)d && d < 4294967295.0)) {   // other numbers: canonical numeric keys, no prototype lookup
    if (tsn2_ta(o)->ek == TSN2_EK_DV) return false;
    *out = TSN2_UNDEF; return true;
  }
  return tsn2_bytes_get(tsn2_o(o), (int64_t)d, out);
}
// o[k], o a view and k a number
TSN2_FN __attribute__((noinline)) TsnV tsn2_ta_elem_slow(TsnV o, TsnV k) {
  TsnV r;
  if (tsn2_bytes_elem_get(o, k, &r)) return r;
  TsnStr2 *key = tsn2_key(k);
  TsnIC2 ic = {0}; return tsn2_get(o, key, &ic);
}
TSN2_FN __attribute__((noinline)) TsnV tsn2_ta_elem(TsnV o, TsnV k) {
  TsnTA2 *t = tsn2_ta(o);
  double d = tsn2_d(k);
  int64_t i = (int64_t)d;
  if (__builtin_expect((uint64_t)i < t->len && (double)i == d, 1)) {
    const uint8_t *p = tsn2_ta_ptr(t);
    switch (t->ek) {
      case TSN2_EK_U8: case TSN2_EK_U8C: return tsn2_numr(p[i]);
      case TSN2_EK_I8: return tsn2_numr(((const int8_t *)p)[i]);
      case TSN2_EK_U16: return tsn2_numr(tsn2_ek_load(p + i * 2, TSN2_EK_U16));
      case TSN2_EK_I16: return tsn2_numr(tsn2_ek_load(p + i * 2, TSN2_EK_I16));
      case TSN2_EK_U32: return tsn2_numr(tsn2_ek_load(p + i * 4, TSN2_EK_U32));
      case TSN2_EK_I32: return tsn2_numr(tsn2_ek_load(p + i * 4, TSN2_EK_I32));
      case TSN2_EK_F32: return tsn2_num(tsn2_ek_load(p + i * 4, TSN2_EK_F32));
      case TSN2_EK_F64: return tsn2_num(tsn2_ek_load(p + i * 8, TSN2_EK_F64));
    }
  }
  return tsn2_ta_elem_slow(o, k);
}
TSN2_FN bool tsn2_bytes_elem_set(TsnV o, TsnV k, TsnV v) {
  if (!tsn2_isnum(k) || !tsn2_is_bytes(o)) return false;
  double d = tsn2_d(k);
  if (__builtin_expect(tsn2_isnum(v), 1)) {
    TsnTA2 *t = tsn2_ta(o);
    int64_t i = (int64_t)d;
    if (__builtin_expect((uint64_t)i < t->len && (double)i == d && !tsn2_ek_isbig(t->ek) && t->ek != TSN2_EK_DV, 1)) {
      tsn2_ek_store(tsn2_ta_ptr(t) + (size_t)i * tsn2_ek_size[t->ek], t->ek, tsn2_d(v));
      return true;
    }
  }
  if (!(d >= 0 && d == (double)(int64_t)d && d < 4294967295.0)) {
    // any other number is a canonical numeric key: never an ordinary property of a typed array (the value is still converted)
    if (tsn2_ta(o)->ek == TSN2_EK_DV) return false;
    TsnElv2 e; tsn2_ek_conv(v, tsn2_ta(o)->ek, &e);
    return true;
  }
  return tsn2_bytes_set(o, (int64_t)d, v);
}
// integer-indexed [[Get]] / [[Set]] (i: a canonical array index). A DataView has no elements: false (ordinary lookup).
TSN2_FN bool tsn2_bytes_get(TsnObj2 *o, int64_t i, TsnV *out) {
  TsnTA2 *t = (TsnTA2 *)o;
  if (t->ek == TSN2_EK_DV) return false;
  *out = i < (int64_t)t->len ? tsn2_ek_get(tsn2_ta_ptr(t) + (size_t)i * tsn2_ek_size[t->ek], t->ek) : TSN2_UNDEF;
  return true;
}
TSN2_FN bool tsn2_bytes_set(TsnV ov, int64_t i, TsnV v) {
  TsnTA2 *t = tsn2_ta(ov);
  if (t->ek == TSN2_EK_DV) return false;
  if (tsn2_isnum(v) && !tsn2_ek_isbig(t->ek)) { if (i < (int64_t)t->len) tsn2_ek_store(tsn2_ta_ptr(t) + (size_t)i * tsn2_ek_size[t->ek], t->ek, tsn2_d(v)); return true; }
  TSN2_B_ROOTS(&ov);
  TsnElv2 e; if (!tsn2_ek_conv(v, t->ek, &e)) return true;  // may run user code (valueOf): reload t
  t = tsn2_ta(ov);
  if (i < (int64_t)t->len) tsn2_ek_put(tsn2_ta_ptr(t) + (size_t)i * tsn2_ek_size[t->ek], t->ek, e);
  return true;
}

// ---- element k of what is probably a typed array of element kind ek (src/predict_ta.rs; ek is a constant: no switch) ----
TSN2_FN __attribute__((noinline)) TsnV tsn2p_ta_get_slow(TsnV o, int64_t k) { return tsn2_get_elem(o, tsn2_num((double)k)); }
TSN2_FN __attribute__((noinline)) void tsn2p_ta_set_slow(TsnV o, int64_t k, double x) { tsn2_set_elem(o, tsn2_num((double)k), tsn2_num(x)); }
static inline __attribute__((always_inline)) bool tsn2p_is_ta(TsnV o, uint32_t ek) { return __builtin_expect(tsn2_is_bytes(o) && tsn2_ta(o)->ek == ek, 1); }
static inline __attribute__((always_inline)) double tsn2p_ta_load(TsnTA2 *t, int64_t k, uint32_t ek) {
  double d = tsn2_ek_load(tsn2_ta_ptr(t) + (size_t)k * tsn2_ek_size[ek], ek);
  return ek == TSN2_EK_F32 || ek == TSN2_EK_F64 ? tsn2_canon(d) : d;
}
static inline __attribute__((always_inline)) TsnV tsn2p_ta_get_i(TsnV o, int64_t k, uint32_t ek) {
  if (!tsn2p_is_ta(o, ek)) return tsn2p_ta_get_slow(o, k);
  TsnTA2 *t = tsn2_ta(o);
  return (uint64_t)k < t->len ? tsn2_numr(tsn2p_ta_load(t, k, ek)) : TSN2_UNDEF;
}
// IPred::TaI32 (src/predict_pspec.rs int_charcodes): ToInt32 of the element, read as an integer (past the end: undefined, 0)
static inline __attribute__((always_inline)) int32_t tsn2p_ta_geti32(TsnV o, int64_t k, uint32_t ek) {
  if (!tsn2p_is_ta(o, ek)) { TsnV v = tsn2p_ta_get_slow(o, k); return tsn2_toi32(tsn2_tonum(v)); }
  TsnTA2 *t = tsn2_ta(o);
  if ((uint64_t)k >= t->len) return 0;
  const uint8_t *p = tsn2_ta_ptr(t) + (size_t)k * tsn2_ek_size[ek];
  switch (ek) {
    case TSN2_EK_I8: return (int8_t)p[0];
    case TSN2_EK_U8: case TSN2_EK_U8C: return p[0];
    case TSN2_EK_I16: { int16_t x; memcpy(&x, p, 2); return x; }
    case TSN2_EK_U16: { uint16_t x; memcpy(&x, p, 2); return x; }
    case TSN2_EK_I32: case TSN2_EK_U32: { int32_t x; memcpy(&x, p, 4); return x; }
    default: return tsn2_toi32(tsn2_ek_load(p, ek));
  }
}
static inline __attribute__((always_inline)) double tsn2p_ta_getn_i(TsnV o, int64_t k, uint32_t ek) {
  if (!tsn2p_is_ta(o, ek)) { TsnV v = tsn2p_ta_get_slow(o, k); return tsn2_tonum(v); }
  TsnTA2 *t = tsn2_ta(o);
  return (uint64_t)k < t->len ? tsn2p_ta_load(t, k, ek) : NAN;
}
static inline __attribute__((always_inline)) void tsn2p_ek_store_fast(uint8_t *p, uint32_t ek, double d) {
  if (__builtin_constant_p(ek)) {
    switch (ek) {
      case TSN2_EK_I8: case TSN2_EK_U8: case TSN2_EK_DV: p[0] = (uint8_t)tsn2_toi32(d); return;
      case TSN2_EK_U8C: p[0] = tsn2_u8clamp(d); return;
      case TSN2_EK_I16: case TSN2_EK_U16: { uint16_t x = (uint16_t)tsn2_toi32(d); memcpy(p, &x, 2); return; }
      case TSN2_EK_I32: case TSN2_EK_U32: { int32_t x = tsn2_toi32(d); memcpy(p, &x, 4); return; }
      case TSN2_EK_F32: { float x = (float)d; memcpy(p, &x, 4); return; }
      case TSN2_EK_F64: memcpy(p, &d, 8); return;
      default: break;
    }
  }
  if (__builtin_expect(ek == TSN2_EK_U8, 1)) { p[0] = (uint8_t)tsn2_toi32(d); return; }
  tsn2_ek_store(p, ek, d);
}
static inline __attribute__((always_inline)) void tsn2p_ta_set_i(TsnV o, int64_t k, double x, uint32_t ek) {
  if (!tsn2p_is_ta(o, ek)) { tsn2p_ta_set_slow(o, k, x); return; }
  TsnTA2 *t = tsn2_ta(o);
  if ((uint64_t)k < t->len) tsn2p_ek_store_fast(tsn2_ta_ptr(t) + (size_t)k * tsn2_ek_size[ek], ek, x);
}
static inline __attribute__((always_inline)) void tsn2p_ta_set_ii(TsnV o, int64_t k, int64_t x, uint32_t ek);
static inline __attribute__((always_inline)) void tsn2p_ta_set_di(TsnV o, double k, int64_t x, uint32_t ek);
static inline __attribute__((always_inline)) void tsn2p_ta_set_iv(TsnV o, int64_t k, TsnV x, uint32_t ek);
static inline __attribute__((always_inline)) void tsn2p_ta_set_dv(TsnV o, double k, TsnV x, uint32_t ek);

// The same by an index that is a double (lir_opt.rs TaGet / TaSet whose key the range proof left a double: qrcode's
// `this.data[row * this.size + col]`): an integer key goes on as above; any other number (a fraction, NaN, beyond 2^63)
// takes the generic element access with the key itself.
static inline __attribute__((always_inline)) TsnV tsn2p_ta_get_d(TsnV o, double k, uint32_t ek) {
  int64_t j; if (__builtin_expect(tsn2p_index_of(k, &j), 1)) return tsn2p_ta_get_i(o, j, ek);
  return tsn2_get_elem(o, tsn2_num(k));
}
static inline __attribute__((always_inline)) double tsn2p_ta_getn_d(TsnV o, double k, uint32_t ek) {
  int64_t j; if (__builtin_expect(tsn2p_index_of(k, &j), 1)) return tsn2p_ta_getn_i(o, j, ek);
  return tsn2_tonum(tsn2_get_elem(o, tsn2_num(k)));
}
static inline __attribute__((always_inline)) void tsn2p_ta_set_d(TsnV o, double k, double x, uint32_t ek) {
  int64_t j; if (__builtin_expect(tsn2p_index_of(k, &j), 1)) { tsn2p_ta_set_i(o, j, x, ek); return; }
  tsn2_set_elem(o, tsn2_num(k), tsn2_num(x));
}

// (tagged-value keys: check number inline, else generic access)
static inline TsnV tsn2p_ta_get_v(TsnV o, TsnV k, uint32_t ek) {
  if (__builtin_expect(tsn2_isnum(k), 1)) return tsn2p_ta_get_d(o, tsn2_d(k), ek);
  return tsn2_get_elem(o, k);
}
static inline void tsn2p_ta_set_vi(TsnV o, TsnV k, int64_t x, uint32_t ek) {
  if (__builtin_expect(tsn2_isnum(k), 1)) { tsn2p_ta_set_di(o, tsn2_d(k), x, ek); return; }
  tsn2_set_elem(o, k, tsn2_numr((double)x));
}
static inline void tsn2p_ta_set_vd(TsnV o, TsnV k, double x, uint32_t ek) {
  if (__builtin_expect(tsn2_isnum(k), 1)) { tsn2p_ta_set_d(o, tsn2_d(k), x, ek); return; }
  tsn2_set_elem(o, k, tsn2_num(x));
}
static inline void tsn2p_ta_set_vv(TsnV o, TsnV k, TsnV x, uint32_t ek) {
  if (__builtin_expect(tsn2_isnum(k), 1)) { tsn2p_ta_set_dv(o, tsn2_d(k), x, ek); return; }
  tsn2_set_elem(o, k, x);
}

// (the generated code names these: the index's C type picks the form)
#define tsn2p_ta_get(o, k, ek) _Generic((k), double: tsn2p_ta_get_d, uint64_t: tsn2p_ta_get_v, default: tsn2p_ta_get_i)(o, k, ek)
#define tsn2p_ta_getn(o, k, ek) _Generic((k), double: tsn2p_ta_getn_d, default: tsn2p_ta_getn_i)(o, k, ek)
#define tsn2p_ta_set(o, k, x, ek) _Generic((k), double: _Generic((x), double: tsn2p_ta_set_d, int64_t: tsn2p_ta_set_di, default: tsn2p_ta_set_dv), uint64_t: _Generic((x), double: tsn2p_ta_set_vd, int64_t: tsn2p_ta_set_vi, default: tsn2p_ta_set_vv), default: _Generic((x), double: tsn2p_ta_set_i, int64_t: tsn2p_ta_set_ii, default: tsn2p_ta_set_iv))(o, k, x, ek)

// ---- what may be a typed array (src/lir_opt.rs OOp::GetElemN / SetElemN / GetLen; emit_c_fast.rs) ----
// element i (in range) of kind ek <= TSN2_EK_F64 at p, as a number; the store converts
static inline __attribute__((always_inline)) double tsn2p_tald(const uint8_t *p, int64_t i, uint32_t ek) {
  if (__builtin_expect(ek == TSN2_EK_U8, 1)) return p[i];
  switch (ek) {
    case TSN2_EK_I8: return (int8_t)p[i];
    case TSN2_EK_I16: { int16_t x; memcpy(&x, p + i * 2, 2); return x; }
    case TSN2_EK_U16: { uint16_t x; memcpy(&x, p + i * 2, 2); return x; }
    case TSN2_EK_I32: { int32_t x; memcpy(&x, p + i * 4, 4); return x; }
    case TSN2_EK_U32: { uint32_t x; memcpy(&x, p + i * 4, 4); return x; }
    case TSN2_EK_F32: { float x; memcpy(&x, p + i * 4, 4); return tsn2_canon(x); }
    case TSN2_EK_F64: { double x; memcpy(&x, p + i * 8, 8); return tsn2_canon(x); }
    default: return p[i];
  }
}
static inline __attribute__((always_inline)) void tsn2p_tast(uint8_t *p, int64_t i, uint32_t ek, double d) { tsn2p_ek_store_fast(p + (size_t)i * tsn2_ek_size[ek], ek, d); }
// the same for the integer kinds (element i), and a store of an integer (|v| < 2^53)
// ToInt32 of element i (in range) of kind ek <= TSN2_EK_F64 at p (TaGet's int32 form, src/emit_c_fast.rs)
static inline __attribute__((always_inline)) int32_t tsn2p_tali32(const uint8_t *p, int64_t i, uint32_t ek) {
  if (__builtin_expect(ek == TSN2_EK_U8, 1)) return p[i];
  switch (ek) {
    case TSN2_EK_I8: return (int8_t)p[i];
    case TSN2_EK_I16: { int16_t x; memcpy(&x, p + i * 2, 2); return x; }
    case TSN2_EK_U16: { uint16_t x; memcpy(&x, p + i * 2, 2); return x; }
    case TSN2_EK_I32: case TSN2_EK_U32: { int32_t x; memcpy(&x, p + i * 4, 4); return x; }
    case TSN2_EK_F32: { float x; memcpy(&x, p + i * 4, 4); return tsn2_toi32(x); }
    case TSN2_EK_F64: { double x; memcpy(&x, p + i * 8, 8); return tsn2_toi32(x); }
    default: return p[i];
  }
}
static inline __attribute__((always_inline)) int64_t tsn2p_tali(const uint8_t *p, int64_t i, uint32_t ek) {
  if (__builtin_expect(ek == TSN2_EK_U8, 1)) return p[i];
  switch (ek) {
    case TSN2_EK_I8: return (int8_t)p[i];
    case TSN2_EK_U8C: return p[i];
    case TSN2_EK_I16: { int16_t x; memcpy(&x, p + i * 2, 2); return x; }
    case TSN2_EK_U16: { uint16_t x; memcpy(&x, p + i * 2, 2); return x; }
    case TSN2_EK_I32: { int32_t x; memcpy(&x, p + i * 4, 4); return x; }
    default: { uint32_t x; memcpy(&x, p + i * 4, 4); return x; }
  }
}
static inline __attribute__((always_inline)) void tsn2p_tasti(uint8_t *p, int64_t i, uint32_t ek, int64_t v) {
  if (__builtin_expect(ek == TSN2_EK_U8, 1)) { p[i] = (uint8_t)v; return; }
  switch (ek) {
    case TSN2_EK_I8: p[i] = (uint8_t)v; break;
    case TSN2_EK_U8C: p[i] = v < 0 ? 0 : v > 255 ? 255 : (uint8_t)v; break;
    case TSN2_EK_I16: case TSN2_EK_U16: { uint16_t x = (uint16_t)v; memcpy(p + i * 2, &x, 2); break; }
    default: { uint32_t x = (uint32_t)v; memcpy(p + i * 4, &x, 4); break; }
  }
}
static inline __attribute__((always_inline)) void tsn2p_ta_set_ii(TsnV o, int64_t k, int64_t x, uint32_t ek) {
  if (!tsn2p_is_ta(o, ek)) { tsn2p_ta_set_slow(o, k, (double)x); return; }
  TsnTA2 *t = tsn2_ta(o);
  if ((uint64_t)k < t->len) tsn2p_tasti(tsn2_ta_ptr(t), k, ek, x);
}
static inline __attribute__((always_inline)) void tsn2p_ta_set_di(TsnV o, double k, int64_t x, uint32_t ek) {
  int64_t j; if (__builtin_expect(tsn2p_index_of(k, &j), 1)) { tsn2p_ta_set_ii(o, j, x, ek); return; }
  tsn2_set_elem(o, tsn2_num(k), tsn2_num((double)x));
}
static inline __attribute__((always_inline)) void tsn2p_ta_set_iv(TsnV o, int64_t k, TsnV x, uint32_t ek) {
  if (__builtin_expect(tsn2p_is_ta(o, ek) && tsn2_isnum(x), 1)) {
    TsnTA2 *t = tsn2_ta(o);
    if ((uint64_t)k < t->len) tsn2p_tast(tsn2_ta_ptr(t), k, ek, tsn2_d(x));
    return;
  }
  tsn2_set_elem(o, tsn2_num((double)k), x);
}
static inline __attribute__((always_inline)) void tsn2p_ta_set_dv(TsnV o, double k, TsnV x, uint32_t ek) {
  int64_t j;
  if (__builtin_expect(tsn2p_is_ta(o, ek) && tsn2_isnum(x) && tsn2p_index_of(k, &j), 1)) {
    TsnTA2 *t = tsn2_ta(o);
    if ((uint64_t)j < t->len) tsn2p_tast(tsn2_ta_ptr(t), j, ek, tsn2_d(x));
    return;
  }
  tsn2_set_elem(o, tsn2_num(k), x);
}
// DataView unaligned read at byte offset `off` (in range: off + es <= byteLength), little-endian host
static inline __attribute__((always_inline)) int64_t tsn2p_dvli(const uint8_t *p, int64_t off, uint32_t ek, bool le) {
  const uint8_t *q = p + off;
  switch (ek) {
    case TSN2_EK_I8: return (int8_t)*q;
    case TSN2_EK_U8: return *q;
    case TSN2_EK_I16: { uint16_t x; memcpy(&x, q, 2); if (!le) x = __builtin_bswap16(x); return (int16_t)x; }
    case TSN2_EK_U16: { uint16_t x; memcpy(&x, q, 2); if (!le) x = __builtin_bswap16(x); return x; }
    case TSN2_EK_I32: { uint32_t x; memcpy(&x, q, 4); if (!le) x = __builtin_bswap32(x); return (int32_t)x; }
    default: { uint32_t x; memcpy(&x, q, 4); if (!le) x = __builtin_bswap32(x); return x; }
  }
}
static inline __attribute__((always_inline)) int32_t tsn2p_dvli32(const uint8_t *p, int64_t off, uint32_t ek, bool le) {
  return (int32_t)tsn2p_dvli(p, off, ek, le);
}
static inline __attribute__((always_inline)) double tsn2p_dvld(const uint8_t *p, int64_t off, uint32_t ek, bool le) {
  const uint8_t *q = p + off;
  switch (ek) {
    case TSN2_EK_F32: { uint32_t u; memcpy(&u, q, 4); if (!le) u = __builtin_bswap32(u); float f; memcpy(&f, &u, 4); return tsn2_canon((double)f); }
    case TSN2_EK_F64: { uint64_t u; memcpy(&u, q, 8); if (!le) u = __builtin_bswap64(u); double d; memcpy(&d, &u, 8); return tsn2_canon(d); }
    default: return (double)tsn2p_dvli(p, off, ek, le);
  }
}
// IPred::TaW (src/predict_pspec.rs wrap_adds): the element of an integer kind as an integer, read for `a + b` / `a - b`
// whose only uses take ToInt32 (IPred::WAdd); past the end (undefined) TSN2P_W, whose low 32 bits are those of
// ToInt32(undefined) = 0, so a bitwise use of it truncates as for any element. The receiver is not a typed array of this
// kind only when it is undefined / null (the solve): the generic read throws, the result is unspecified.
#define TSN2P_W ((int64_t)1 << 40)
static inline __attribute__((always_inline)) int64_t tsn2p_ta_getw(TsnV o, int64_t k, uint32_t ek) {
  if (!tsn2p_is_ta(o, ek)) {
    TsnV v = tsn2p_ta_get_slow(o, k);
#ifdef TSN2_VERIFY
    if (!tsn2_pend && !(tsn2_isnum(v) && tsn2_d(v) == (double)(int64_t)tsn2_d(v) && tsn2_d(v) >= -2147483648.0 && tsn2_d(v) < 4294967296.0) && v != TSN2_UNDEF) tsn2p_pred_fail("integer element");
#endif
    return tsn2_isnum(v) && tsn2_d(v) >= -2147483648.0 && tsn2_d(v) < 4294967296.0 ? (int64_t)tsn2_d(v) : TSN2P_W;
  }
  TsnTA2 *t = tsn2_ta(o);
  if ((uint64_t)k >= t->len) return TSN2P_W;
  return tsn2p_tali(tsn2_ta_ptr(t), k, ek);
}
// IPred::WAdd: ToInt32(a + b) / ToInt32(a - b) of two int32-or-TSN2P_W operands (exact: |a ± b| < 2^33); TSN2P_W is NaN
static inline __attribute__((always_inline)) int32_t tsn2p_wadd(int64_t a, int64_t b) { return __builtin_expect(a == TSN2P_W || b == TSN2P_W, 0) ? 0 : (int32_t)(uint32_t)(uint64_t)(a + b); }
static inline __attribute__((always_inline)) int32_t tsn2p_wsub(int64_t a, int64_t b) { return __builtin_expect(a == TSN2P_W || b == TSN2P_W, 0) ? 0 : (int32_t)(uint32_t)(uint64_t)(a - b); }
static inline __attribute__((always_inline)) bool tsn2p_is_int_ta(TsnV o) { return tsn2_is_bytes(o) && tsn2_ta(o)->ek <= TSN2_EK_U32; }
#define TSN2P_ARR 255   // (a fast loop's array) an ordinary array, beside the element kinds
static inline __attribute__((always_inline)) bool tsn2p_is_num_ta(TsnV o) { return tsn2_is_bytes(o) && tsn2_ta(o)->ek <= TSN2_EK_F64; }
// o[k], k a number
static inline __attribute__((always_inline)) TsnV tsn2p_get_elemn(TsnV o, TsnV k) {
  if (tsn2p_is_num_ta(o)) {
    TsnTA2 *t = tsn2_ta(o); int64_t j;
    if (__builtin_expect(tsn2p_index_of(tsn2_d(k), &j) && (uint64_t)j < t->len, 1)) return tsn2_numr(tsn2p_tald(tsn2_ta_ptr(t), j, t->ek));
  }
  return tsn2_get_elem_num(o, tsn2_d(k));
}
static inline __attribute__((always_inline)) bool tsn2p_set_elemn(TsnV o, TsnV k, TsnV v) {
  if (!tsn2p_is_num_ta(o) || !tsn2_isnum(v)) return false;
  TsnTA2 *t = tsn2_ta(o); int64_t j;
  if (!__builtin_expect(tsn2p_index_of(tsn2_d(k), &j) && (uint64_t)j < t->len, 1)) return false;
  tsn2p_tast(tsn2_ta_ptr(t), j, t->ek, tsn2_d(v));
  return true;
}
// `length` of a typed array: the getter lib gives %TypedArray%.prototype (its C function: __tsn2_ta_len_init) returns the number of
// elements. A site's cache entry with p = &tsn2p_talen: for this class and prototype epoch, `length` is that getter.
TSN2_VAR TsnV tsn2p_talen;
TSN2_VAR TsnCode2 tsn2_ta_len_code;
TSN2_FN TsnV __tsn2_ta_len_init(TsnV f) { if (tsn2_isfn(f)) tsn2_ta_len_code = ((TsnFn2 *)tsn2_o(f))->code; return TSN2_UNDEF; }
static inline bool tsn2p_talen_hit(TsnV o, TsnPIC2 *c) {
  TsnHC2 *h = tsn2_o(o)->hc;
  return c && ((c->e[0].hc == h && c->e[0].p == &tsn2p_talen && c->e[0].ep == tsn2_proto_epoch) || (c->e[1].hc == h && c->e[1].p == &tsn2p_talen && c->e[1].ep == tsn2_proto_epoch));
}
TSN2_FN __attribute__((noinline)) TsnV tsn2p_talen_slow(TsnV o, TsnStr2 *k, TsnPIC2 **cp) {
  TsnHC2 *h = tsn2_o(o)->hc;
  if (tsn2_hc_find(h, k) < 0)
    for (TsnObj2 *q = h->proto; q; q = q->hc->proto) {
      if (!(q->hc->oflags & TSN2_HC_PROTO) || q->hc->kind == TSN2_K_PROXY) break;
      int j = tsn2_hc_find(q->hc, k);
      if (j < 0) continue;
      if (!(tsn2_hc_attr(q->hc, (uint32_t)j) & TSN2_A_ACC)) break;
      TsnV f = tsn2_acc(*tsn2_slot(q, (uint32_t)j))->get;
      if (!tsn2_isfn(f) || !tsn2_ta_len_code || ((TsnFn2 *)tsn2_o(f))->code != tsn2_ta_len_code) break;
      TsnPIC2 *c = *cp ? *cp : tsn2p_pic_new(cp);
      c->e[1] = c->e[0];
      c->e[0] = (TsnPICE2){ h, &tsn2p_talen, tsn2_proto_epoch, 0, 0 };
      return tsn2_num((double)tsn2_ta(o)->len);
    }
  TsnIC2 ic = {0}; return tsn2_get_slow(o, k, &ic);
}
// OOp::GetM of "length"
TSN2_FN TsnV tsn2p_getlen(TsnV o, TsnStr2 *k, TsnPIC2 **cp) {
  if (tsn2_isstr(o)) return tsn2_num(tsn2_s(o)->len);
  if (tsn2_isobj(o)) {
    if (tsn2_o(o)->hc->kind == TSN2_K_ARRAY) return tsn2_num(((TsnArr2 *)tsn2_o(o))->len);
    if (tsn2_o(o)->hc->kind == TSN2_K_BYTES) return tsn2p_talen_hit(o, *cp) ? tsn2_num((double)tsn2_ta(o)->len) : tsn2p_talen_slow(o, k, cp);
  }
  return tsn2p_getm_any(o, k, cp);
}
// `byteLength` of a typed array or DataView: same PIC + prototype-epoch check as `tsn2p_getlen`
TSN2_VAR TsnV tsn2p_blen;
TSN2_VAR TsnCode2 tsn2_ta_blen_code;
TSN2_VAR TsnCode2 tsn2_dv_blen_code;
TSN2_FN TsnV __tsn2_blen_init(TsnV taf, TsnV dvf) {
  if (tsn2_isfn(taf)) tsn2_ta_blen_code = ((TsnFn2 *)tsn2_o(taf))->code;
  if (tsn2_isfn(dvf)) tsn2_dv_blen_code = ((TsnFn2 *)tsn2_o(dvf))->code;
  return TSN2_UNDEF;
}
static inline bool tsn2p_blen_hit(TsnV o, TsnPIC2 *c) {
  TsnHC2 *h = tsn2_o(o)->hc;
  return c && ((c->e[0].hc == h && c->e[0].p == &tsn2p_blen && c->e[0].ep == tsn2_proto_epoch) || (c->e[1].hc == h && c->e[1].p == &tsn2p_blen && c->e[1].ep == tsn2_proto_epoch));
}
TSN2_FN __attribute__((noinline)) TsnV tsn2p_blen_slow(TsnV o, TsnStr2 *k, TsnPIC2 **cp) {
  TsnHC2 *h = tsn2_o(o)->hc;
  if (tsn2_hc_find(h, k) < 0)
    for (TsnObj2 *q = h->proto; q; q = q->hc->proto) {
      if (!(q->hc->oflags & TSN2_HC_PROTO) || q->hc->kind == TSN2_K_PROXY) break;
      int j = tsn2_hc_find(q->hc, k);
      if (j < 0) continue;
      if (!(tsn2_hc_attr(q->hc, (uint32_t)j) & TSN2_A_ACC)) break;
      TsnV f = tsn2_acc(*tsn2_slot(q, (uint32_t)j))->get;
      if (!tsn2_isfn(f)) break;
      TsnCode2 code = ((TsnFn2 *)tsn2_o(f))->code;
      TsnTA2 *t = tsn2_ta(o);
      bool ok = (t->ek == TSN2_EK_DV) ? (tsn2_dv_blen_code && code == tsn2_dv_blen_code) : (tsn2_ta_blen_code && code == tsn2_ta_blen_code);
      if (!ok) break;
      TsnPIC2 *c = *cp ? *cp : tsn2p_pic_new(cp);
      c->e[1] = c->e[0];
      c->e[0] = (TsnPICE2){ h, &tsn2p_blen, tsn2_proto_epoch, 0, 0 };
      return tsn2_num((double)tsn2_ta_bytes(t));
    }
  TsnIC2 ic = {0}; return tsn2_get_slow(o, k, &ic);
}
TSN2_FN TsnV tsn2p_getbytelen(TsnV o, TsnStr2 *k, TsnPIC2 **cp) {
  if (tsn2_isobj(o) && tsn2_o(o)->hc->kind == TSN2_K_BYTES)
    return tsn2p_blen_hit(o, *cp) ? tsn2_num((double)tsn2_ta_bytes(tsn2_ta(o))) : tsn2p_blen_slow(o, k, cp);
  return tsn2p_getm_any(o, k, cp);
}

// ---- ArrayBuffer natives ----
// ToIndex: undefined → 0; otherwise an integer in 0 .. 2^53-1, else RangeError (msg)
TSN2_FN bool tsn2_toindex(TsnV v, size_t *out) {
  if (v == TSN2_UNDEF) { *out = 0; return true; }
  double d = tsn2_toint(v);
  if (d < 0 || d > 9007199254740991.0) return false;
  *out = d >= (double)TSN2_BYTES_MAX ? TSN2_BYTES_MAX : (size_t)d;
  return true;
}
TSN2_FN TsnV __tsn2_ab_new(TsnV nt, TsnV len) {
  size_t n;
  if (!tsn2_toindex(len, &n)) return tsn2_bytes_err(TSN2_B_RANGE, NULL, "Invalid array buffer length");   // V8: negative / > 2^53 - 1
  if (n >= TSN2_BYTES_MAX) return tsn2_bytes_err(TSN2_B_RANGE, NULL, "Array buffer allocation failed");
  TsnObj2 *proto = tsn2_bytes_proto(nt);
  return tsn2_abuf_new(tsn2_bytes_root(proto, TSN2_K_ABUF), n);
}
TSN2_FN TsnV tsn2_bytes_incompat(const char *what) { char m[160]; snprintf(m, sizeof m, "Method %s called on incompatible receiver", what); return tsn2_bytes_err(TSN2_B_TYPE, NULL, m); }
TSN2_FN TsnV __tsn2_ab_len(TsnV ab) { return tsn2_is_abuf(ab) && !tsn2_abuf(ab)->shared ? tsn2_num((double)tsn2_abuf(ab)->len) : tsn2_bytes_incompat("ArrayBuffer.prototype.byteLength"); }
// SharedArrayBuffer (lib/node/internal/bytes.ts)
TSN2_FN TsnV __tsn2_sab_new(TsnV nt, TsnV len) {
  TsnV r = __tsn2_ab_new(nt, len);
  if (tsn2_is_abuf(r)) tsn2_abuf(r)->shared = 1;
  return r;
}
TSN2_FN TsnV __tsn2_sab_len(TsnV ab) { return tsn2_is_abuf(ab) && tsn2_abuf(ab)->shared ? tsn2_num((double)tsn2_abuf(ab)->len) : tsn2_bytes_incompat("SharedArrayBuffer.prototype.byteLength"); }
// the byte length of an ArrayBuffer or SharedArrayBuffer (DataView's buffer argument)
TSN2_FN TsnV __tsn2_anyab_len(TsnV ab) { return tsn2_is_abuf(ab) ? tsn2_num((double)tsn2_abuf(ab)->len) : tsn2_bytes_incompat("DataView"); }
TSN2_FN TsnV __tsn2_is_sab(TsnV v) { return tsn2_bool(tsn2_is_abuf(v) && tsn2_abuf(v)->shared); }
// Atomics.wait's timed wait on the only agent: block the thread for ms milliseconds (no one can notify)
TSN2_FN TsnV __tsn2_sleep_ms(TsnV msv) {
  double ms = tsn2_tonum(msv);
  if (ms > 0) {
    struct timespec ts = { (time_t)(ms / 1000), (long)(fmod(ms, 1000) * 1e6) };
    while (nanosleep(&ts, &ts) < 0 && errno == EINTR) {}
  }
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_ab_slice(TsnV ab, TsnV b, TsnV e) {
  if (!tsn2_is_abuf(ab)) return tsn2_bytes_incompat("ArrayBuffer.prototype.slice");
  if (tsn2_abuf(ab)->detached) return tsn2_bytes_err(TSN2_B_TYPE, NULL, "Cannot perform ArrayBuffer.prototype.slice on a detached ArrayBuffer");
  size_t x = (size_t)tsn2_tonum(b), y = (size_t)tsn2_tonum(e);
  TSN2_B_ROOTS(&ab);
  TsnV r = tsn2_abuf_new(tsn2_abuf(ab)->hc->kind == TSN2_K_ABUF ? tsn2_bytes_root(tsn2_abuf(ab)->hc->proto, TSN2_K_ABUF) : NULL, y - x);
  tsn2_abuf(r)->shared = tsn2_abuf(ab)->shared;
  memcpy(tsn2_abuf(r)->p, tsn2_abuf(ab)->p + x, y - x);
  return r;
}
TSN2_FN TsnV __tsn2_ab_detached(TsnV v) { return tsn2_is_abuf(v) ? tsn2_bool(tsn2_abuf(v)->detached) : tsn2_bytes_incompat("ArrayBuffer.prototype.detached"); }
TSN2_FN TsnV __tsn2_is_ab(TsnV v) { return tsn2_bool(tsn2_is_abuf(v)); }
TSN2_FN TsnV __tsn2_is_view(TsnV v) { return tsn2_bool(tsn2_is_bytes(v)); }

// Skip the values iterator only if both @@iterator and the generator's next
// are ordinary. Read the current data slot. Never invoke an accessor here.
TSN2_FN TsnV __tsn2_ta_plain_from(TsnV v, TsnV values) {
  if (!tsn2_is_bytes(v) || tsn2_ta(v)->ek > TSN2_EK_F64 || !tsn2_gen_iter_plain()) return TSN2_FALSE;
  TsnAB2 *ab = tsn2_abuf(tsn2_ta(v)->ab);
  if (ab->detached || ab->shared) return TSN2_FALSE;
  TsnGetE2 *e = tsn2_getc_find(v, tsn2_k_symiter);
  return tsn2_bool(e && e->what == TSN2_GC_PROTO && *e->p == values);
}

// ---- typed array natives ----
TSN2_FN TsnV tsn2_ta_badlen(TsnV v) {
  char m[96]; double d = tsn2_tonum(v);
  if (d == trunc(d) && fabs(d) < 1e21) snprintf(m, sizeof m, "Invalid typed array length: %.0f", d); else snprintf(m, sizeof m, "Invalid typed array length: %g", d);
  return tsn2_bytes_err(TSN2_B_RANGE, NULL, m);
}
// Buffer.allocUnsafeSlow / Buffer pool slab: uninitialized RAW bytes
#if defined(__GNUC__) && !defined(__clang__)
#define TSN2_B_O2 __attribute__((optimize("O2")))
#else
#define TSN2_B_O2
#endif
TSN2_FN TSN2_B_O2 TsnV __tsn2_ta_alloc_unsafe(TsnV nt, TsnV sizev) {
  size_t n;
  if (!tsn2_toindex(sizev, &n) || n >= TSN2_BYTES_MAX) return tsn2_ta_badlen(sizev);
  return tsn2_ta_alloc_u8_fill(tsn2_bytes_proto_h(nt), n);
}
TSN2_FN TSN2_B_O2 TsnV __tsn2_ab_alloc_unsafe(TsnV sizev) {
  size_t n;
  if (!tsn2_toindex(sizev, &n) || n >= TSN2_BYTES_MAX) return tsn2_bytes_err(TSN2_B_RANGE, NULL, "Invalid array buffer length");
  return tsn2_abuf_new_z(NULL, n, false);
}
// new %TypedArray%(a, b, c) for element kind ek: a length, an ArrayBuffer (+ byteOffset, length), a typed array, or an
// array-like (iterables were turned into arrays by the TypeScript constructor)
TSN2_FN TsnV __tsn2_ta_new(TsnV nt, TsnV ekv, TsnV a, TsnV b, TsnV c) {
  uint32_t ek = (uint32_t)tsn2_tonum(ekv);
  size_t es = tsn2_ek_size[ek];
  TSN2_B_ROOTS(&a, &b, &c);
  TsnHC2 *vh = tsn2_bytes_proto_h(nt);
  if (!tsn2_isobj(a)) {
    size_t n;
    if (!tsn2_toindex(a, &n) || n * es >= TSN2_BYTES_MAX) return tsn2_ta_badlen(a);
    return tsn2_ta_alloc(vh, ek, n);
  }
  if (tsn2_is_abuf(a)) {
    if (tsn2_abuf(a)->detached) return tsn2_bytes_err(TSN2_B_TYPE, NULL, "Cannot perform Construct on a detached ArrayBuffer");
    size_t off, n, ablen = tsn2_abuf(a)->len; char m[160];
    if (!tsn2_toindex(b, &off)) { snprintf(m, sizeof m, "Start offset %g is outside the bounds of the buffer", tsn2_tonum(b)); return tsn2_bytes_err(TSN2_B_RANGE, NULL, m); }
    if (off % es) { snprintf(m, sizeof m, "start offset of %s should be a multiple of %zu", tsn2_ek_name[ek], es); return tsn2_bytes_err(TSN2_B_RANGE, NULL, m); }
    if (c == TSN2_UNDEF) {
      if (ablen % es) { snprintf(m, sizeof m, "byte length of %s should be a multiple of %zu", tsn2_ek_name[ek], es); return tsn2_bytes_err(TSN2_B_RANGE, NULL, m); }
      if (off > ablen) { snprintf(m, sizeof m, "Start offset %zu is outside the bounds of the buffer", off); return tsn2_bytes_err(TSN2_B_RANGE, NULL, m); }
      n = (ablen - off) / es;
    } else {
      if (!tsn2_toindex(c, &n) || off + n * es > ablen) return tsn2_ta_badlen(c);
    }
    return tsn2_view_new(vh, ek, a, off, n);
  }
  if (tsn2_is_bytes(a)) {
    TsnTA2 *s = tsn2_ta(a);
    if (s->ek == TSN2_EK_DV) return tsn2_ta_alloc(vh, ek, 0);  // a DataView is an object without a length: empty
    if (tsn2_ek_mixed(ek, s->ek)) return TSN2_UNDEF;
    size_t n = s->len;
    TsnV r = tsn2_ta_alloc(vh, ek, n);
    TsnTA2 *t = tsn2_ta(r); s = tsn2_ta(a);
    if (s->ek == ek || tsn2_ek_isbig(ek)) memcpy(tsn2_ta_ptr(t), tsn2_ta_ptr(s), n * es);
    else for (size_t i = 0; i < n; i++) tsn2_ek_store(tsn2_ta_ptr(t) + i * es, ek, tsn2_ek_load(tsn2_ta_ptr(s) + i * tsn2_ek_size[s->ek], s->ek));
    return r;
  }
  // array-like: length, then each element through ToNumber (which may run user code: re-read the view each time)
  size_t n;
  if (tsn2_isarr(a)) n = ((TsnArr2 *)tsn2_o(a))->len;
  else { TsnIC2 ic = {0}; double d = tsn2_toint(tsn2_get(a, tsn2_k_length, &ic)); n = d > 0 ? (size_t)d : 0; }
  if (n * es >= TSN2_BYTES_MAX) return tsn2_ta_badlen(tsn2_num((double)n));
  TsnV r = tsn2_ta_alloc(vh, ek, n);
  TSN2_B_ROOTS(&r);
  size_t i = 0;
  if (tsn2_isarr(a) && ek <= TSN2_EK_F64) {
    // the leading number elements of an ordinary array: ToNumber runs no code, so the array and the view stay as they are
    const TsnArr2 *s = (const TsnArr2 *)tsn2_o(a); uint8_t *p = tsn2_ta_ptr(tsn2_ta(r)); double d;
    for (; i < n && tsn2_arr_num(s, (uint32_t)i, &d); i++) tsn2p_tast(p, (int64_t)i, ek, d);
  }
  // (an array's values are listed before any is converted — the iteration comes first — so a conversion that stores into
  // the array does not change the later elements: the rest is read from a copy)
  if (i < n && tsn2_isarr(a)) a = tsn2_arr_slice_new((const TsnArr2 *)tsn2_o(a), 0, (uint32_t)n);
  for (; i < n; i++) {
    TsnElv2 e; if (!tsn2_ek_conv(tsn2_get_elem(a, tsn2_num((double)i)), ek, &e)) return TSN2_UNDEF;
    TsnTA2 *t = tsn2_ta(r);
    tsn2_ek_put(tsn2_ta_ptr(t) + i * es, ek, e);
  }
  return r;
}
// a view of an ArrayBuffer whose bounds the TypeScript side has checked (subarray, Buffer.from(arrayBuffer), DataView)
TSN2_FN TsnV __tsn2_ta_view(TsnV nt, TsnV ekv, TsnV ab, TsnV off, TsnV len) {
  TSN2_B_ROOTS(&ab);
  TsnHC2 *vh = tsn2_bytes_proto_h(nt);
  return tsn2_view_new(vh, (uint32_t)tsn2_tonum(ekv), ab, (size_t)tsn2_tonum(off), (size_t)tsn2_tonum(len));
}
TSN2_FN TsnV tsn2_ta_need(TsnV v) { return tsn2_is_bytes(v) ? TSN2_TRUE : tsn2_bytes_err(TSN2_B_TYPE, NULL, "this is not a typed array."); }
TSN2_FN TsnV __tsn2_ta_len(TsnV v) { if (!tsn2_is_bytes(v)) return tsn2_ta_need(v); return tsn2_num((double)tsn2_ta(v)->len); }
TSN2_FN TsnV __tsn2_ta_off(TsnV v) { if (!tsn2_is_bytes(v)) return tsn2_ta_need(v); return tsn2_num((double)tsn2_ta(v)->off); }
TSN2_FN TsnV __tsn2_ta_buffer(TsnV v) { if (!tsn2_is_bytes(v)) return tsn2_ta_need(v); return tsn2_ta(v)->ab; }
TSN2_FN TsnV __tsn2_ta_ek(TsnV v) { if (!tsn2_is_bytes(v)) return tsn2_ta_need(v); return tsn2_num(tsn2_ta(v)->ek); }
// target.set(source, offset): a typed array (through a copy when the two share storage) or an array-like
TSN2_FN TsnV __tsn2_ta_set(TsnV dst, TsnV src, TsnV offv) {
  if (!tsn2_is_bytes(dst)) return tsn2_ta_need(dst);
  size_t off = (size_t)tsn2_tonum(offv);
  TSN2_B_ROOTS(&dst, &src);
  if (tsn2_is_bytes(src)) {
    TsnTA2 *s = tsn2_ta(src), *t = tsn2_ta(dst);
    if (off + s->len > t->len) return tsn2_bytes_err(TSN2_B_RANGE, NULL, "offset is out of bounds");
    if (tsn2_ek_mixed(t->ek, s->ek)) return TSN2_UNDEF;
    size_t es = tsn2_ek_size[t->ek], ss = tsn2_ek_size[s->ek];
    if (s->ek == t->ek || tsn2_ek_isbig(t->ek) || (es == 1 && ss == 1 && s->ek != TSN2_EK_U8C && t->ek != TSN2_EK_U8C) || (t->ek == TSN2_EK_U8C && s->ek == TSN2_EK_U8)) { memmove(tsn2_ta_ptr(t) + off * es, tsn2_ta_ptr(s), s->len * ss); return TSN2_UNDEF; }
    uint8_t *tmp = (uint8_t *)malloc(s->len * ss + 1); memcpy(tmp, tsn2_ta_ptr(s), s->len * ss);
    for (size_t i = 0; i < s->len; i++) tsn2_ek_store(tsn2_ta_ptr(t) + (off + i) * es, t->ek, tsn2_ek_load(tmp + i * ss, s->ek));
    free(tmp);
    return TSN2_UNDEF;
  }
  size_t n;
  if (tsn2_isarr(src)) n = ((TsnArr2 *)tsn2_o(src))->len;
  else if (tsn2_isobj(src)) { TsnIC2 ic = {0}; double d = tsn2_toint(tsn2_get(src, tsn2_k_length, &ic)); n = d > 0 ? (size_t)d : 0; }
  else n = 0;
  if (off + n > tsn2_ta(dst)->len) return tsn2_bytes_err(TSN2_B_RANGE, NULL, "offset is out of bounds");
  size_t i = 0;
  if (tsn2_isarr(src) && tsn2_ta(dst)->ek <= TSN2_EK_F64) {
    // the leading number elements of an ordinary array, as in __tsn2_ta_new: ToNumber runs no code (`Uint8Array.of(a, b, ...)`,
    // `bytes.set([1, 2, 3])`)
    const TsnArr2 *s = (const TsnArr2 *)tsn2_o(src); TsnTA2 *t = tsn2_ta(dst); uint8_t *p = tsn2_ta_ptr(t) + off * tsn2_ek_size[t->ek]; double d;
    for (; i < n && tsn2_arr_num(s, (uint32_t)i, &d); i++) tsn2p_tast(p, (int64_t)i, t->ek, d);
  }
  for (; i < n; i++) {
    TsnElv2 e; if (!tsn2_ek_conv(tsn2_get_elem(src, tsn2_num((double)i)), tsn2_ta(dst)->ek, &e)) return TSN2_UNDEF;
    TsnTA2 *t = tsn2_ta(dst);
    if (off + i < t->len) tsn2_ek_put(tsn2_ta_ptr(t) + (off + i) * tsn2_ek_size[t->ek], t->ek, e);
  }
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_ta_copy_within(TsnV v, TsnV to, TsnV from, TsnV end) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  TsnTA2 *t = tsn2_ta(v); size_t es = tsn2_ek_size[t->ek];
  size_t a = (size_t)tsn2_tonum(to), b = (size_t)tsn2_tonum(from), e = (size_t)tsn2_tonum(end);
  if (e > b) memmove(tsn2_ta_ptr(t) + a * es, tsn2_ta_ptr(t) + b * es, (e - b) * es);
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_ta_fill(TsnV v, TsnV value, TsnV start, TsnV end) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  TSN2_B_ROOTS(&v);
  TsnElv2 el; if (!tsn2_ek_conv(value, tsn2_ta(v)->ek, &el)) return TSN2_UNDEF;
  TsnTA2 *t = tsn2_ta(v); size_t es = tsn2_ek_size[t->ek];
  size_t a = (size_t)tsn2_tonum(start), e = (size_t)tsn2_tonum(end);
  if (e > t->len) e = t->len;
  if (e <= a) return TSN2_UNDEF;
  uint8_t *p = tsn2_ta_ptr(t);
  tsn2_ek_put(p + a * es, t->ek, el);
  if (es == 1) memset(p + a, p[a], e - a);
  else {
    // Repeat the converted element's exact bytes, including -0 and NaN.
    // Copy at most the filled prefix so source and destination never overlap.
    uint8_t *first = p + a * es;
    size_t total = (e - a) * es;
    for (size_t done = es; done < total; ) {
      size_t n = total - done < done ? total - done : done;
      memcpy(first + done, first, n);
      done += n;
    }
  }
  return TSN2_UNDEF;
}

// ---- DataView-style access (DataView and the Buffer read/write methods): host is little-endian ----
TSN2_FN TsnV __tsn2_dv_get(TsnV v, TsnV offv, TsnV ekv, TsnV le) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  uint32_t ek = (uint32_t)tsn2_tonum(ekv); size_t es = tsn2_ek_size[ek], off;
  int64_t j;
  if (tsn2_isnum(offv) && tsn2p_index_of(tsn2_d(offv), &j) && es <= 4 && (uint64_t)j < TSN2_BYTES_MAX && (size_t)j + es <= tsn2_ta_bytes(tsn2_ta(v))) {
    const uint8_t *p = tsn2_ta_ptr(tsn2_ta(v)) + j;
    bool swap = le == TSN2_FALSE || le == TSN2_UNDEF || !tsn2_truthy(le);
    uint32_t x;
    if (es == 4) { memcpy(&x, p, 4); if (swap) x = __builtin_bswap32(x); }
    else if (es == 2) { uint16_t y; memcpy(&y, p, 2); if (swap) y = __builtin_bswap16(y); x = y; }
    else x = *p;
    switch (ek) {
      case TSN2_EK_I8: return tsn2_num((int8_t)x);
      case TSN2_EK_U8: case TSN2_EK_U8C: case TSN2_EK_U16: case TSN2_EK_U32: return tsn2_num(x);
      case TSN2_EK_I16: return tsn2_num((int16_t)x);
      case TSN2_EK_I32: return tsn2_num((int32_t)x);
      default: break;
    }
  }
  TSN2_B_ROOTS(&v);
  if (!tsn2_toindex(offv, &off)) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_OUT_OF_RANGE", "Offset is outside the bounds of the DataView");
  bool little = tsn2_truthy(le);
  TsnTA2 *t = tsn2_ta(v);
  if (off + es > tsn2_ta_bytes(t)) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_OUT_OF_RANGE", "Offset is outside the bounds of the DataView");
  uint8_t b[8]; memcpy(b, tsn2_ta_ptr(t) + off, es);
  if (!little) for (size_t i = 0; i < es / 2; i++) { uint8_t x = b[i]; b[i] = b[es - 1 - i]; b[es - 1 - i] = x; }
  return tsn2_ek_get(b, ek);
}
// __tsn2_dv_get at its call site in a block a loop runs (src/emit_c.rs LOp::Native, emit_c_cold.rs; v1 read DataView words inline): the element kind is the lib's
// constant there, so an in-range integer read of 1, 2 or 4 bytes with `le` a boolean or undefined is a load (and a swap) inline;
// anything else is the call. noble-hashes' MD5 / SHA1 / SHA256 read each block word by view.getUint32(i, false).
static inline __attribute__((always_inline)) TsnV tsn2p_dv_get(TsnV v, TsnV offv, TsnV ekv, TsnV le) {
  // (an element kind the C compiler does not see as a constant — Buffer's read helper `rd`, `ek` its parameter — is the call:
  // the inline switch over the kinds would be code at every such site. littleEndian may be a parameter: the method's own body,
  // getUint32(o, le), is where the read is inline in noble-hashes, called from the block loop; requiring a constant there too
  // keeps pi's .text but loses the gain: gcc does not inline getUint32 into the large `process`, notes/v2v1/pi-K.log)
  if (!__builtin_constant_p(ekv)) return __tsn2_dv_get(v, offv, ekv, le);
  if (__builtin_expect(tsn2_isnum(ekv) && tsn2_is_bytes(v) && tsn2_isnum(offv) && (le == TSN2_FALSE || le == TSN2_TRUE || le == TSN2_UNDEF), 1)) {
    double ed = tsn2_d(ekv);
    if (ed >= TSN2_EK_I8 && ed <= TSN2_EK_U32) {
      uint32_t ek = (uint32_t)ed; size_t es = tsn2_ek_size[ek];
      TsnTA2 *t = tsn2_ta(v); int64_t j;
      if (tsn2p_index_of(tsn2_d(offv), &j) && j >= 0 && (uint64_t)j + es <= tsn2_ta_bytes(t)) {
        const uint8_t *p = tsn2_ta_ptr(t) + j;
        bool swap = le != TSN2_TRUE;
        uint32_t x;
        if (es == 4) { memcpy(&x, p, 4); if (swap) x = __builtin_bswap32(x); }
        else if (es == 2) { uint16_t y; memcpy(&y, p, 2); if (swap) y = __builtin_bswap16(y); x = y; }
        else x = *p;
        switch (ek) {
          case TSN2_EK_I8: return tsn2_num((int8_t)x);
          case TSN2_EK_I16: return tsn2_num((int16_t)x);
          case TSN2_EK_I32: return tsn2_num((int32_t)x);
          default: return tsn2_num(x);
        }
      }
    }
  }
  return __tsn2_dv_get(v, offv, ekv, le);
}
// (outside loops: the call; src/emit_c_cold.rs)
static inline __attribute__((always_inline)) TsnV tsn2p_dv_get_o(TsnV v, TsnV offv, TsnV ekv, TsnV le) { return __tsn2_dv_get(v, offv, ekv, le); }
// OOp::DvGet (a DataView read: get<Kind>(off[, le])) as one call, for code without a C compiler (src/emit_forge.rs): what
// lir_opt.rs `emit` writes inline, with the offset a number value and the little-endian flag the argument's value (le_c
// there is tsn2_truthy of it: undefined / false when the call has none). nm: the result type of the read
#define TSN2P_DVGET(nm, rty, rd, conv) \
  TSN2_FN TSN2_TWIN rty tsn2p_dvget_##nm(TsnV o, TsnV off, uint32_t ek, TsnV le, int argc, TsnStr2 *k, TsnPIC2 **cp) { \
    uint32_t es = ek == 0 || ek == 1 ? 1 : ek == 3 || ek == 4 ? 2 : ek >= 5 && ek <= 7 ? 4 : 8; \
    if (__builtin_expect(tsn2_isdv0(o), 1)) { \
      TsnTA2 *t_ = tsn2_ta(o); int64_t j_; bool le_ = tsn2_truthy(le); (void)le_; \
      if (__builtin_expect(tsn2_isnum(off) && tsn2p_index_of(tsn2_d(off), &j_) && t_->len >= es && (uint64_t)j_ <= t_->len - es, 1)) return rd; \
      return conv(__tsn2_dv_get(o, off, tsn2_num(ek), le)); \
    } \
    return conv(tsn2p_callm(o, k, cp, argc, (const TsnV[]){ off, le })); \
  }
#define TSN2P_DVC_I32(x) tsn2_toi32(tsn2_tonum(x))
#define TSN2P_DVC_I64(x) ((int64_t)tsn2_tonum(x))
#define TSN2P_DVC_D(x) tsn2_tonum(x)
#define TSN2P_DVC_V(x) (x)
TSN2P_DVGET(i32, int32_t, tsn2p_dvli32(tsn2_ta_ptr(t_), j_, ek, le_), TSN2P_DVC_I32)
TSN2P_DVGET(i64, int64_t, tsn2p_dvli(tsn2_ta_ptr(t_), j_, ek, le_), TSN2P_DVC_I64)
TSN2P_DVGET(d, double, tsn2p_dvld(tsn2_ta_ptr(t_), j_, ek, le_), TSN2P_DVC_D)
TSN2P_DVGET(v, TsnV, tsn2_numr(tsn2p_dvld(tsn2_ta_ptr(t_), j_, ek, le_)), TSN2P_DVC_V)
TSN2_FN TsnV __tsn2_dv_set(TsnV v, TsnV offv, TsnV ekv, TsnV value, TsnV le) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  uint32_t ek = (uint32_t)tsn2_tonum(ekv); size_t es = tsn2_ek_size[ek], off;
  TSN2_B_ROOTS(&v, &value);
  if (!tsn2_toindex(offv, &off)) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_OUT_OF_RANGE", "Offset is outside the bounds of the DataView");
  TsnElv2 el; if (!tsn2_ek_conv(value, ek, &el)) return TSN2_UNDEF;
  bool little = tsn2_truthy(le);
  TsnTA2 *t = tsn2_ta(v);
  if (off + es > tsn2_ta_bytes(t)) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_OUT_OF_RANGE", "Offset is outside the bounds of the DataView");
  uint8_t b[8]; tsn2_ek_put(b, ek == TSN2_EK_U8C ? TSN2_EK_U8 : ek, el);
  if (!little) for (size_t i = 0; i < es / 2; i++) { uint8_t x = b[i]; b[i] = b[es - 1 - i]; b[es - 1 - i] = x; }
  memcpy(tsn2_ta_ptr(t) + off, b, es);
  return TSN2_UNDEF;
}

// ---- encodings ----
enum { TSN2_ENC_UTF8, TSN2_ENC_HEX, TSN2_ENC_BASE64, TSN2_ENC_BASE64URL, TSN2_ENC_LATIN1, TSN2_ENC_ASCII, TSN2_ENC_UTF16LE, TSN2_ENC_UTF8_STRICT, TSN2_ENC_W1252 };
// the normalized names the TypeScript side passes (normalizeEncoding in buffer.ts; TextDecoder's labels)
TSN2_FNS int tsn2_enc_of(TsnV name) {
  TsnStr2 *s = tsn2_s(name);
  static const struct { const char *n; int e; } t[] = { { "utf8", TSN2_ENC_UTF8 }, { "utf-8", TSN2_ENC_UTF8 }, { "hex", TSN2_ENC_HEX }, { "base64", TSN2_ENC_BASE64 }, { "base64url", TSN2_ENC_BASE64URL }, { "latin1", TSN2_ENC_LATIN1 }, { "ascii", TSN2_ENC_ASCII }, { "utf16le", TSN2_ENC_UTF16LE }, { "utf-16le", TSN2_ENC_UTF16LE }, { "utf8-strict", TSN2_ENC_UTF8_STRICT }, { "windows-1252", TSN2_ENC_W1252 } };
  for (size_t i = 0; i < sizeof t / sizeof t[0]; i++) if (tsn2_str_is(s, t[i].n)) return t[i].e;
  tsn2_unsup("this encoding");
  return TSN2_ENC_UTF8;
}
static inline int tsn2_hexv(uint32_t c) { return c >= '0' && c <= '9' ? (int)c - '0' : c >= 'a' && c <= 'f' ? (int)c - 'a' + 10 : c >= 'A' && c <= 'F' ? (int)c - 'A' + 10 : -1; }
static inline int tsn2_b64v(uint32_t c) { return c >= 'A' && c <= 'Z' ? (int)c - 'A' : c >= 'a' && c <= 'z' ? (int)c - 'a' + 26 : c >= '0' && c <= '9' ? (int)c - '0' + 52 : c == '+' || c == '-' ? 62 : c == '/' || c == '_' ? 63 : -1; }
// the UTF-8 bytes of one code point (lone surrogates are U+FFFD, like Node's Buffer.from(s, "utf8") and TextEncoder)
static inline int tsn2_utf8_put(uint8_t *o, uint32_t cp) {
  if (cp >= 0xD800 && cp <= 0xDFFF) cp = 0xFFFD;
  if (cp < 0x80) { o[0] = (uint8_t)cp; return 1; }
  if (cp < 0x800) { o[0] = (uint8_t)(0xC0 | (cp >> 6)); o[1] = (uint8_t)(0x80 | (cp & 0x3F)); return 2; }
  if (cp < 0x10000) { o[0] = (uint8_t)(0xE0 | (cp >> 12)); o[1] = (uint8_t)(0x80 | ((cp >> 6) & 0x3F)); o[2] = (uint8_t)(0x80 | (cp & 0x3F)); return 3; }
  o[0] = (uint8_t)(0xF0 | (cp >> 18)); o[1] = (uint8_t)(0x80 | ((cp >> 12) & 0x3F)); o[2] = (uint8_t)(0x80 | ((cp >> 6) & 0x3F)); o[3] = (uint8_t)(0x80 | (cp & 0x3F)); return 4;
}
// tsn2_cp_at(f, i, &w): the code point at unit i (a surrogate pair is one) is tsn2_lib_str.h's
// encode string s into out (at most cap bytes; out NULL: count only). Whole characters only for utf8 / utf16le.
// UTF-8 of the units of a string (s: flat, or a substring node: read in place): whole characters while they fit in cap bytes;
// the bytes, and in *read (when not NULL) the units they encode
TSN2_FN size_t tsn2_encode_utf8(TsnStr2 *s, uint8_t *out, size_t cap, uint32_t *read) {
  uint32_t off; TsnStr2 *f = tsn2_flat_at(s, &off); size_t o = 0, n = s->len, i = 0;
  if (f->kind == TSN2_S1) {
    const uint8_t *p = tsn2_s1p(f) + off;
    size_t hi = tsn2_count_hi(p, n);
    if (!hi) { o = i = n < cap ? n : cap; if (out) memcpy(out, p, o); }
    else if (!out && n + hi <= cap) { o = n + hi; i = n; }
    else for (; i < n; i++) { size_t w = p[i] < 0x80 ? 1 : 2; if (o + w > cap) break; if (out) { if (w == 1) out[o] = p[i]; else { out[o] = (uint8_t)(0xC0 | (p[i] >> 6)); out[o + 1] = (uint8_t)(0x80 | (p[i] & 0x3F)); } } o += w; }
  } else {
    const uint16_t *u = tsn2_s2p(f) + off;
    if (!out) { size_t L = tsn2_utf8_len16(u, n); if (L <= cap) { if (read) *read = (uint32_t)n; return L; } }
#ifdef TSN2_X86
    const __m128i m80 = _mm_set1_epi16((short)0xFF80), z = _mm_setzero_si128(); size_t wide_to = 0;   // (8 units < 0x80: packed at once)
#endif
    for (size_t j; i < n; i = j) {
#ifdef TSN2_X86
      if (out && i >= wide_to && i + 8 <= n && o + 8 <= cap) {
        __m128i v = _mm_loadu_si128((const __m128i *)(const void *)(u + i));
        if (_mm_movemask_epi8(_mm_cmpeq_epi16(_mm_and_si128(v, m80), z)) == 0xFFFF) { _mm_storel_epi64((__m128i *)(void *)(out + o), _mm_packus_epi16(v, v)); o += 8; j = i + 8; continue; }
        wide_to = i + 8;   // (not all ASCII: these 8 one at a time)
      }
#endif
      uint32_t c = u[j = i]; j++;
      if (c >= 0xD800 && c <= 0xDBFF && j < n && u[j] >= 0xDC00 && u[j] <= 0xDFFF) c = 0x10000 + ((c - 0xD800) << 10) + (u[j++] - 0xDC00);
      size_t k = c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
      if (o + k > cap) break;
      if (out) { if (k == 1) out[o] = (uint8_t)c; else tsn2_utf8_put(out + o, c); }
      o += k;
    }
  }
  if (read) *read = (uint32_t)i;
  return o;
}
TSN2_FN size_t tsn2_encode(TsnStr2 *s0, int enc, uint8_t *out, size_t cap) {
  if (enc == TSN2_ENC_UTF8) return tsn2_encode_utf8(s0, out, cap, NULL);
  TsnStr2 *f = tsn2_flat(s0); size_t o = 0; uint32_t n = f->len;
  switch (enc) {
    case TSN2_ENC_HEX:
      for (uint32_t i = 0; i + 1 < n && o < cap; i += 2) { int a = tsn2_hexv(tsn2_cu(f, i)), b = tsn2_hexv(tsn2_cu(f, i + 1)); if (a < 0 || b < 0) break; if (out) out[o] = (uint8_t)(a << 4 | b); o++; }
      return o;
    case TSN2_ENC_BASE64: case TSN2_ENC_BASE64URL: {
      // as forgiving as Node: both alphabets, characters outside them skipped, stops at the first =. A code unit above
      // 0xFF counts as its low byte, as Node's decoder of two-byte strings reads it (U+0141 is 'A', a surrogate 0xD83D is
      // '=': iconv-lite's base64 codec is handed any text)
      uint32_t acc = 0; int bits = 0;
      for (uint32_t i = 0; i < n; i++) {
        uint32_t c = tsn2_cu(f, i) & 0xFF;
        if (c == '=') break;
        int v = tsn2_b64v(c); if (v < 0) continue;
        acc = acc << 6 | (uint32_t)v; bits += 6;
        if (bits >= 8) { bits -= 8; if (o >= cap) break; if (out) out[o] = (uint8_t)(acc >> bits); o++; }
      }
      return o;
    }
    case TSN2_ENC_LATIN1: case TSN2_ENC_ASCII:
      for (uint32_t i = 0; i < n && o < cap; i++, o++) if (out) out[o] = (uint8_t)tsn2_cu(f, i);
      return o;
    default:  // utf16le
      for (uint32_t i = 0; i < n && o + 2 <= cap; i++, o += 2) if (out) { uint32_t u = tsn2_cu(f, i); out[o] = (uint8_t)u; out[o + 1] = (uint8_t)(u >> 8); }
      return o;
  }
}
// Buffer.byteLength for a string: hex and base64 are computed from the length like Node (validity not checked)
TSN2_FN size_t tsn2_enc_len(TsnStr2 *s0, int enc) {
  if (enc == TSN2_ENC_UTF8) return tsn2_encode_utf8(s0, NULL, (size_t)-1, NULL);
  TsnStr2 *f = tsn2_flat(s0); size_t n = f->len;
  switch (enc) {
    case TSN2_ENC_HEX: return n >> 1;
    case TSN2_ENC_BASE64: case TSN2_ENC_BASE64URL: { size_t b = n; if (b > 0 && tsn2_cu(f, (uint32_t)b - 1) == '=') b--; if (b > 0 && tsn2_cu(f, (uint32_t)b - 1) == '=') b--; return (b * 3) >> 2; }
    case TSN2_ENC_LATIN1: case TSN2_ENC_ASCII: return n;
    default: return n * 2;
  }
}
// UTF-8 → string with the WHATWG decoder (each maximal invalid subpart becomes one U+FFFD; V8 and TextDecoder agree).
// fatal: return NULL at the first error instead.
// Two passes over the bytes, one copy: the first checks them and counts the units (and whether one is above 0xFF), the second
// writes them into the string of the right size and encoding. ASCII is skipped / copied 8 bytes at a time.
// the code point of the sequence at p[*ip] (not ASCII), *ip moved past it; an invalid one is 0xFFFD and sets *bad
static inline __attribute__((always_inline)) uint32_t tsn2_u8_seq(const uint8_t *p, size_t n, size_t *ip, bool *bad) {
  size_t i = *ip; uint32_t c = p[i], need, cp; uint8_t lo = 0x80, hi = 0xBF;
  if (c >= 0xC2 && c <= 0xDF) { need = 1; cp = c & 0x1F; }
  else if (c >= 0xE0 && c <= 0xEF) { need = 2; cp = c & 0x0F; if (c == 0xE0) lo = 0xA0; if (c == 0xED) hi = 0x9F; }
  else if (c >= 0xF0 && c <= 0xF4) { need = 3; cp = c & 0x07; if (c == 0xF0) lo = 0x90; if (c == 0xF4) hi = 0x8F; }
  else { *bad = true; *ip = i + 1; return 0xFFFD; }
  size_t j = i + 1; uint32_t k = 0;
  for (; k < need && j < n; k++, j++) { uint8_t d = p[j]; if (d < lo || d > hi) break; lo = 0x80; hi = 0xBF; cp = cp << 6 | (d & 0x3F); }
  *ip = j;
  if (k < need) { *bad = true; return 0xFFFD; }
  return cp;
}
TSN2_FN TsnStr2 *tsn2_utf8_decode(const uint8_t *p, size_t n, bool fatal) {
  size_t i = tsn2_ascii_run(p, 0, n);
  if (i == n) return tsn2_str1((const char *)p, n);
  size_t units = i, i0 = i; bool bad = false; uint32_t top = 0;
  while (i < n) {
    if (p[i] < 0x80) { size_t j = tsn2_ascii_run(p, i, n); units += j - i; i = j; continue; }
    uint32_t cp = tsn2_u8_seq(p, n, &i, &bad);
    if (bad && fatal) return NULL;
    units += 1 + (cp >= 0x10000); top |= cp;
  }
  if (units > (1u << 29) - 24) tsn2_fatal("RangeError: Invalid string length");
  if (top <= 0xFF) {   // Latin-1 only (two-byte sequences C2 / C3)
    TsnStr2 *s = tsn2_salloc1(units); uint8_t *d = tsn2_s1p(s);
    memcpy(d, p, i0); d += i0;
    for (i = i0; i < n;) {
      if (p[i] < 0x80) { size_t j = tsn2_ascii_run(p, i, n); memcpy(d, p + i, j - i); d += j - i; i = j; continue; }
      *d++ = (uint8_t)((p[i] & 0x1F) << 6 | (p[i + 1] & 0x3F)); i += 2;   // (every one is a valid C2 / C3 pair here: an error is U+FFFD > 0xFF)
    }
    return s;
  }
  TsnStr2 *s = tsn2_salloc2(units); uint16_t *d = tsn2_s2p(s);
  for (i = 0; i < n;) {
    if (p[i] < 0x80) { size_t j = tsn2_ascii_run(p, i, n); for (; i < j; i++) *d++ = p[i]; continue; }
    uint32_t cp = tsn2_u8_seq(p, n, &i, &bad);
    if (cp >= 0x10000) { cp -= 0x10000; *d++ = (uint16_t)(0xD800 + (cp >> 10)); *d++ = (uint16_t)(0xDC00 + (cp & 0x3FF)); }
    else *d++ = (uint16_t)cp;
  }
  return s;
}
static const uint16_t tsn2_w1252[32] = { 0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F,
                                         0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178 };
// bytes → string in encoding enc. lone_ok (Buffer's utf16le): unpaired surrogates stay as they are.
TSN2_FNS TsnStr2 *tsn2_decode(const uint8_t *p, size_t n, int enc) {
  static const char hex[] = "0123456789abcdef";
  switch (enc) {
    case TSN2_ENC_UTF8: return tsn2_utf8_decode(p, n, false);
    case TSN2_ENC_HEX: { TsnStr2 *s = tsn2_salloc1(n * 2); for (size_t i = 0; i < n; i++) { s->b[2 * i] = hex[p[i] >> 4]; s->b[2 * i + 1] = hex[p[i] & 15]; } return s; }
    case TSN2_ENC_BASE64: case TSN2_ENC_BASE64URL: {
      const char *abc = enc == TSN2_ENC_BASE64 ? "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/" : "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
      size_t full = n / 3, rest = n % 3, len = full * 4 + (rest ? (enc == TSN2_ENC_BASE64 ? 4 : rest + 1) : 0), k = 0;
      TsnStr2 *s = tsn2_salloc1(len); char *o = s->b;
      for (size_t i = 0; i < full; i++) { uint32_t x = (uint32_t)p[3 * i] << 16 | (uint32_t)p[3 * i + 1] << 8 | p[3 * i + 2]; o[k++] = abc[x >> 18]; o[k++] = abc[(x >> 12) & 63]; o[k++] = abc[(x >> 6) & 63]; o[k++] = abc[x & 63]; }
      if (rest) { uint32_t x = (uint32_t)p[3 * full] << 16 | (rest == 2 ? (uint32_t)p[3 * full + 1] << 8 : 0); o[k++] = abc[x >> 18]; o[k++] = abc[(x >> 12) & 63]; if (rest == 2) o[k++] = abc[(x >> 6) & 63]; if (enc == TSN2_ENC_BASE64) { if (rest == 1) o[k++] = '='; o[k++] = '='; } }
      return s;
    }
    case TSN2_ENC_LATIN1: return tsn2_str1((const char *)p, n);
    case TSN2_ENC_ASCII: { TsnStr2 *s = tsn2_salloc1(n); for (size_t i = 0; i < n; i++) s->b[i] = (char)(p[i] & 0x7F); return s; }
    case TSN2_ENC_W1252: { TsnSB2 sb = {0}; for (size_t i = 0; i < n; i++) tsn2_sb_unit(&sb, p[i] >= 0x80 && p[i] < 0xA0 ? tsn2_w1252[p[i] - 0x80] : p[i]); return tsn2_sb_done(&sb); }
    default: {  // utf16le (Buffer): an odd last byte is dropped, surrogates are kept as they are
      size_t units = n / 2; uint16_t *u = (uint16_t *)malloc(units * 2 + 2);
      for (size_t i = 0; i < units; i++) u[i] = (uint16_t)(p[2 * i] | p[2 * i + 1] << 8);
      TsnStr2 *s = tsn2_str16(u, units); free(u); return s;
    }
  }
}

// ---- TextEncoder / TextDecoder ----
TSN2_FN TsnV __tsn2_utf8_encode(TsnV nt, TsnV s) {
  TSN2_B_ROOTS(&s);
  TsnHC2 *vh = tsn2_bytes_proto_h(nt);
  tsn2_flat_or_part(tsn2_s(s));   // (a rope flattened once here; a substring node is read in place)
  size_t n = tsn2_encode(tsn2_s(s), TSN2_ENC_UTF8, NULL, (size_t)-1);
  TsnV r = tsn2_ta_alloc_u8_fill(vh, n);
  tsn2_encode(tsn2_s(s), TSN2_ENC_UTF8, tsn2_ta_ptr(tsn2_ta(r)), n);   // (the same n bytes: count and write are one loop)
  return r;
}
// encodeInto: whole characters while they fit; [read (UTF-16 units), written (bytes)]
TSN2_FN TsnV __tsn2_utf8_encode_into(TsnV s, TsnV dst) {
  if (!tsn2_is_bytes(dst)) return tsn2_ta_need(dst);
  TSN2_B_ROOTS(&dst);
  TsnTA2 *t = tsn2_ta(dst); uint32_t i;
  size_t o = tsn2_encode_utf8(tsn2_s(s), tsn2_ta_ptr(t), tsn2_ta_bytes(t), &i);   // (a substring node read in place, ASCII copied at once)
  TsnV pair[2] = { tsn2_num(i), tsn2_num((double)o) };
  return tsn2_new_arr(2, pair);
}
TSN2_FN TsnV tsn2_decode_fail(const char *enc) {
  char m[96]; snprintf(m, sizeof m, "The encoded data was not valid for encoding %s", enc);
  return tsn2_bytes_err(TSN2_B_TYPE, "ERR_ENCODING_INVALID_ENCODED_DATA", m);
}
// TextDecoder.decode (whole input): "utf-8" | "utf-16le" | "windows-1252"; bom: strip a leading byte order mark
TSN2_FN TsnV __tsn2_decode(TsnV v, TsnV encv, TsnV fatalv, TsnV bomv) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  int enc = tsn2_enc_of(encv); bool fatal = tsn2_truthy(fatalv), bom = tsn2_truthy(bomv);
  TsnTA2 *t = tsn2_ta(v); const uint8_t *p = tsn2_ta_ptr(t); size_t n = tsn2_ta_bytes(t);
  if (enc == TSN2_ENC_UTF8) {
    if (bom && n >= 3 && p[0] == 0xEF && p[1] == 0xBB && p[2] == 0xBF) { p += 3; n -= 3; }
    TsnStr2 *s = tsn2_utf8_decode(p, n, fatal);
    return s ? tsn2_sv(s) : tsn2_decode_fail("utf-8");
  }
  if (enc == TSN2_ENC_UTF16LE) {
    if (bom && n >= 2 && p[0] == 0xFF && p[1] == 0xFE) { p += 2; n -= 2; }
    TsnSB2 sb = {0}; size_t units = n / 2;
    for (size_t i = 0; i < units; i++) {
      uint16_t u = (uint16_t)(p[2 * i] | p[2 * i + 1] << 8);
      if (u >= 0xD800 && u < 0xDC00 && i + 1 < units) { uint16_t l = (uint16_t)(p[2 * i + 2] | p[2 * i + 3] << 8); if (l >= 0xDC00 && l < 0xE000) { tsn2_sb_unit(&sb, u); tsn2_sb_unit(&sb, l); i++; continue; } }
      if (u >= 0xD800 && u < 0xE000) { if (fatal) { free(sb.u); return tsn2_decode_fail("utf-16le"); } u = 0xFFFD; }
      tsn2_sb_unit(&sb, u);
    }
    if (n & 1) { if (fatal) { free(sb.u); return tsn2_decode_fail("utf-16le"); } tsn2_sb_unit(&sb, 0xFFFD); }
    return tsn2_sv(tsn2_sb_done(&sb));
  }
  return tsn2_sv(tsn2_decode(p, n, TSN2_ENC_W1252));
}

// ---- Buffer natives ----
TSN2_FN TsnV __tsn2_buf_from_string(TsnV nt, TsnV s, TsnV encv) {
  int enc = tsn2_enc_of(encv);
  TSN2_B_ROOTS(&s);
  TsnHC2 *vh = tsn2_bytes_proto_h(nt);
  tsn2_flat_or_part(tsn2_s(s));   // (a rope flattened once here; a substring node is read in place)
  size_t n = tsn2_encode(tsn2_s(s), enc, NULL, (size_t)-1);
  TsnV r = tsn2_ta_alloc_u8_fill(vh, n);
  size_t w = tsn2_encode(tsn2_s(s), enc, tsn2_ta_ptr(tsn2_ta(r)), n);
  if (w < n) memset(tsn2_ta_ptr(tsn2_ta(r)) + w, 0, n - w);
  return r;
}
// bytes start..end (already clamped by the caller) of any view as a string; "utf8-strict" (isUtf8): "" when valid,
// "\0￿" when not
TSN2_FNS TsnV __tsn2_buf_to_string(TsnV v, TsnV encv, TsnV start, TsnV end) {
  if (!tsn2_is_bytes(v)) {
    if (!tsn2_is_abuf(v)) return tsn2_ta_need(v);
    int enc = tsn2_enc_of(encv); TsnAB2 *a = tsn2_abuf(v);
    if (enc == TSN2_ENC_UTF8_STRICT) { TsnStr2 *s = tsn2_utf8_decode(a->p, a->len, true); static const uint16_t bad[2] = { 0, 0xFFFF }; return tsn2_sv(s ? tsn2_str1("", 0) : tsn2_str16(bad, 2)); }
    return tsn2_sv(tsn2_decode(a->p, a->len, enc));
  }
  int enc = tsn2_enc_of(encv);
  TsnTA2 *t = tsn2_ta(v); size_t len = tsn2_ta_bytes(t);
  double a = tsn2_tonum(start), b = tsn2_tonum(end);
  size_t x = a > 0 ? (a < (double)len ? (size_t)a : len) : 0, y = b > 0 ? (b < (double)len ? (size_t)b : len) : 0;
  if (y < x) y = x;
  if (enc == TSN2_ENC_UTF8_STRICT) { TsnStr2 *s = tsn2_utf8_decode(tsn2_ta_ptr(t) + x, y - x, true); static const uint16_t bad[2] = { 0, 0xFFFF }; return tsn2_sv(s ? tsn2_str1("", 0) : tsn2_str16(bad, 2)); }
  return tsn2_sv(tsn2_decode(tsn2_ta_ptr(t) + x, y - x, enc));
}
// buf.write(string, offset, length, encoding) → bytes written (offset / length checked by the caller)
TSN2_FN TsnV __tsn2_buf_write(TsnV v, TsnV s, TsnV offv, TsnV lenv, TsnV encv) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  int enc = tsn2_enc_of(encv);
  TSN2_B_ROOTS(&v);
  tsn2_flat_or_part(tsn2_s(s));   // (a rope flattened once here; a substring node is read in place)
  TsnTA2 *t = tsn2_ta(v); size_t len = tsn2_ta_bytes(t), off = (size_t)tsn2_tonum(offv), n = (size_t)tsn2_tonum(lenv);
  if (off > len) off = len;
  if (n > len - off) n = len - off;
  return tsn2_num((double)tsn2_encode(tsn2_s(s), enc, tsn2_ta_ptr(t) + off, n));
}
TSN2_FN TsnV __tsn2_byte_length(TsnV s, TsnV encv) { return tsn2_num((double)tsn2_enc_len(tsn2_s(s), tsn2_enc_of(encv))); }
TSN2_FN uint8_t *tsn2_view_bytes(TsnV v, size_t *n) {
  if (tsn2_is_abuf(v)) { *n = tsn2_abuf(v)->len; return tsn2_abuf(v)->p; }
  TsnTA2 *t = tsn2_ta(v); *n = tsn2_ta_bytes(t); return tsn2_ta_ptr(t);
}
// compare bytes a[as..ae) with b[bs..be): -1 / 0 / 1
TSN2_FN TsnV __tsn2_bytes_cmp(TsnV a, TsnV as, TsnV ae, TsnV b, TsnV bs, TsnV be) {
  if (!tsn2_is_bytes(a)) return tsn2_ta_need(a);
  if (!tsn2_is_bytes(b)) return tsn2_ta_need(b);
  size_t na, nb; uint8_t *pa = tsn2_view_bytes(a, &na), *pb = tsn2_view_bytes(b, &nb);
  size_t x0 = (size_t)tsn2_tonum(as), x1 = (size_t)tsn2_tonum(ae), y0 = (size_t)tsn2_tonum(bs), y1 = (size_t)tsn2_tonum(be);
  if (x1 > na) x1 = na;
  if (y1 > nb) y1 = nb;
  if (x0 > x1) x0 = x1;
  if (y0 > y1) y0 = y1;
  size_t x = x1 - x0, y = y1 - y0;
  int c = memcmp(pa + x0, pb + y0, x < y ? x : y);
  return tsn2_num(c < 0 ? -1 : c > 0 ? 1 : x < y ? -1 : x > y ? 1 : 0);
}
// first (forward) / last (backward) position of needle in hay at or after / at or before byteOffset; -1 when absent
TSN2_FN TsnV __tsn2_bytes_index(TsnV hay, TsnV needle, TsnV offv, TsnV fwd) {
  if (!tsn2_is_bytes(hay)) return tsn2_ta_need(hay);
  if (!tsn2_is_bytes(needle)) return tsn2_ta_need(needle);
  size_t n, m; uint8_t *h = tsn2_view_bytes(hay, &n), *q = tsn2_view_bytes(needle, &m);
  double off = tsn2_tonum(offv);
  if (m > n) return tsn2_num(-1);
  if (tsn2_truthy(fwd)) {
    size_t s = off > 0 ? (off < (double)n ? (size_t)off : n) : 0;
    for (size_t i = s; i + m <= n; i++) if (h[i] == q[0] && memcmp(h + i, q, m) == 0) return tsn2_num((double)i);
    return tsn2_num(-1);
  }
  if (off < 0) return tsn2_num(-1);
  size_t s = off < (double)(n - m) ? (size_t)off : n - m;
  for (size_t i = s + 1; i-- > 0;) if (h[i] == q[0] && memcmp(h + i, q, m) == 0) return tsn2_num((double)i);
  return tsn2_num(-1);
}
// copy src[ss..se) to dst at ds (clamped to dst's end; overlapping allowed) → bytes copied
TSN2_FN TsnV __tsn2_bytes_copy(TsnV dst, TsnV dsv, TsnV src, TsnV ssv, TsnV sev) {
  if (!tsn2_is_bytes(dst)) return tsn2_ta_need(dst);
  if (!tsn2_is_bytes(src)) return tsn2_ta_need(src);
  size_t nd, ns; uint8_t *d = tsn2_view_bytes(dst, &nd), *s = tsn2_view_bytes(src, &ns);
  size_t ds = (size_t)tsn2_tonum(dsv), ss = (size_t)tsn2_tonum(ssv), se = (size_t)tsn2_tonum(sev);
  if (se > ns) se = ns;
  if (ss >= se || ds >= nd) return tsn2_num(0);
  size_t k = se - ss; if (k > nd - ds) k = nd - ds;
  memmove(d + ds, s + ss, k);
  return tsn2_num((double)k);
}
// write all bytes of a view to fd (stdout goes through the runtime's buffer first) → bytes written, or -errno
// ---- fs with bytes (lib/node/fs.ts) ----
// the rest of fd from the current position as a new ArrayBuffer (readFileSync without an encoding)
TSN2_FN TsnV __tsn2_fs_read_all(TsnV fdv) {
  int f = tsn2_node_int(fdv); size_t cap = 65536, len = 0; uint8_t *buf = (uint8_t *)malloc(cap);
  if (!buf) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_MEMORY_ALLOCATION_FAILED", "Array buffer allocation failed");
  for (;;) {
    if (len == cap) { cap *= 2; uint8_t *nb = (uint8_t *)realloc(buf, cap); if (!nb) { free(buf); return tsn2_bytes_err(TSN2_B_RANGE, "ERR_MEMORY_ALLOCATION_FAILED", "Array buffer allocation failed"); } buf = nb; }
    ssize_t n = read(f, buf + len, cap - len);
    if (n < 0) { if (errno == EINTR) continue; int e = errno; free(buf); tsn2_node_throw(e, "read", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
    if (n == 0) break;
    len += (size_t)n;
  }
  TsnV ab = tsn2_abuf_new(NULL, len);
  if (tsn2_is_abuf(ab)) memcpy(tsn2_abuf(ab)->p, buf, len);
  free(buf);
  return ab;
}
// one read(2) / pread(2) into view bytes [off, off + len) (pos < 0: the current position); the bytes read
TSN2_FN TsnV __tsn2_fs_read_into(TsnV fdv, TsnV v, TsnV offv, TsnV lenv, TsnV posv) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  TsnTA2 *t = tsn2_ta(v); size_t off = (size_t)tsn2_tonum(offv), len = (size_t)tsn2_tonum(lenv); double pos = tsn2_tonum(posv);
  if (off + len > tsn2_ta_bytes(t)) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_OUT_OF_RANGE", "read out of the buffer's bounds");
  int f = tsn2_node_int(fdv); ssize_t n;
  do { n = pos >= 0 ? pread(f, tsn2_ta_ptr(t) + off, len, (off_t)pos) : read(f, tsn2_ta_ptr(t) + off, len); } while (n < 0 && errno == EINTR);
  if (n < 0) { tsn2_node_throw(errno, "read", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
  return tsn2_num((double)n);
}
// one write(2) / pwrite(2) of view bytes [off, off + len) (pos < 0: the current position); the bytes written
TSN2_FN TsnV __tsn2_fs_write_from(TsnV fdv, TsnV v, TsnV offv, TsnV lenv, TsnV posv) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  TsnTA2 *t = tsn2_ta(v); size_t off = (size_t)tsn2_tonum(offv), len = (size_t)tsn2_tonum(lenv); double pos = tsn2_tonum(posv);
  if (off + len > tsn2_ta_bytes(t)) return tsn2_bytes_err(TSN2_B_RANGE, "ERR_OUT_OF_RANGE", "write out of the buffer's bounds");
  int f = tsn2_node_int(fdv); ssize_t n;
  if (f == 1) tsn2_flush();
  do { n = pos >= 0 ? pwrite(f, tsn2_ta_ptr(t) + off, len, (off_t)pos) : write(f, tsn2_ta_ptr(t) + off, len); } while (n < 0 && errno == EINTR);
  if (n < 0) { tsn2_node_throw(errno, "write", TSN2_UNDEF, TSN2_UNDEF); return TSN2_UNDEF; }
  return tsn2_num((double)n);
}
TSN2_FN TsnV __tsn2_write_bytes(TsnV fdv, TsnV v) {
  if (!tsn2_is_bytes(v)) return tsn2_ta_need(v);
  int fd = tsn2_node_int(fdv);
  TsnTA2 *t = tsn2_ta(v); const uint8_t *p = tsn2_ta_ptr(t); size_t n = tsn2_ta_bytes(t), o = 0;
  if (fd == 1) tsn2_flush();
  while (o < n) {
    ssize_t w = write(fd, p + o, n - o);
    if (w < 0) { if (errno == EINTR) continue; return tsn2_num(-(double)errno); }
    o += (size_t)w;
  }
  return tsn2_num((double)o);
}

// ---- util.inspect (dispatched from tsn2_fmt_raw by kind) ----
// Buffer: <Buffer 01 02 ...> (INSPECT_MAX_BYTES = 50); ArrayBuffer: ArrayBuffer { [Uint8Contents]: <..>, [byteLength]: n } (Node 24);
// typed arrays: Uint8Array(n) [ ... ], the elements laid out by the array formatter. Own properties, DataView, and layouts
// where the prefix could change the line breaking say not supported yet.
TSN2_FNS void tsn2_bytes_hex(TsnSB2 *res, const uint8_t *p, size_t n) {
  static const char hx[] = "0123456789abcdef";
  size_t m = n > 50 ? 50 : n;
  for (size_t i = 0; i < m; i++) { if (i) tsn2_sb_unit(res, ' '); tsn2_sb_unit(res, (uint16_t)hx[p[i] >> 4]); tsn2_sb_unit(res, (uint16_t)hx[p[i] & 15]); }
  if (n > 50) { char t[48]; snprintf(t, sizeof t, " ... %zu more byte%s", n - 50, n - 50 > 1 ? "s" : ""); tsn2_sb_cs(res, t); }
}
TSN2_FN void tsn2_bytes_inspect(TsnICtx2 *c, TsnSB2 *res, TsnObj2 *o, int rt, uint32_t nk) {
  const char *ctor = tsn2_insp_ctor(o);
  if (nk) { tsn2_unsup("inspecting an ArrayBuffer / typed array / Buffer with own properties"); return; }
  if (o->hc->kind == TSN2_K_ABUF) {
    if (rt > c->depth) { tsn2_sb_cs(res, "[ArrayBuffer]"); return; }
    // formatArrayBuffer's two entries, laid out by reduceToSingleString (one line when they fit in breakLength)
    TsnAB2 *a = (TsnAB2 *)o; char t[64];
    TsnEnts2 out = {0}; TsnSB2 base = {0}, brace0 = {0};
    TsnSB2 *e = tsn2_ent_new(&out); tsn2_sb_cs(e, "[Uint8Contents]: <"); tsn2_bytes_hex(e, a->p, a->len); tsn2_sb_unit(e, '>');
    snprintf(t, sizeof t, "[byteLength]: %zu", a->len); tsn2_sb_cs(tsn2_ent_new(&out), t);
    tsn2_prefix(&brace0, ctor, a->shared ? "SharedArrayBuffer" : "ArrayBuffer", ""); tsn2_sb_unit(&brace0, '{');
    c->cur_depth = rt;
    tsn2_reduce(c, res, &out, &base, &brace0, "}", false, rt, NULL);
    tsn2_ents_free(&out); free(base.u); free(brace0.u);
    return;
  }
  TsnTA2 *t = (TsnTA2 *)o;
  if (t->ek == TSN2_EK_DV) { tsn2_unsup("inspecting a DataView"); return; }
  if (ctor && !strcmp(ctor, "Buffer")) {
    tsn2_sb_cs(res, "<Buffer"); if (t->len) tsn2_sb_unit(res, ' ');
    tsn2_bytes_hex(res, tsn2_ta_ptr(t), t->len); tsn2_sb_unit(res, '>');
    return;
  }
  const char *name = tsn2_ek_name[t->ek];
  if (rt > c->depth) { tsn2_sb_unit(res, '['); tsn2_sb_utf8(res, ctor ? ctor : name); tsn2_sb_unit(res, ']'); return; }
  char size[32]; snprintf(size, sizeof size, "(%zu)", t->len);
  TsnSB2 pre = {0}; tsn2_prefix(&pre, ctor, name, size);
  // Node's getPrefix: the @@toStringTag (the element kind's name) follows a subclass's name: `My(2) [Uint16Array] [ ... ]`
  if (ctor && strcmp(ctor, name)) { tsn2_sb_unit(&pre, '['); tsn2_sb_cs(&pre, name); tsn2_sb_cs(&pre, "] "); }
  if (t->len == 0) { tsn2_sb_sb(res, &pre); tsn2_sb_cs(res, "[]"); free(pre.u); return; }
  // the elements as a plain array of numbers, formatted by the array path (grouping, more items), then the prefix
  size_t n = t->len > 100 ? 101 : t->len;   // Node shows 100 items: the array formatter's own limit does the rest
  if (t->len > 100) { tsn2_unsup("inspecting a typed array of more than 100 elements"); return; }
  TsnV arr;
  TsnV *vals = (TsnV *)calloc(n, sizeof(TsnV));
  {
    TSN2_TMP_ROOTS(vals, n);   // BigInt elements allocate (the root scope ends before the free)
    for (size_t i = 0; i < n; i++) vals[i] = tsn2_ek_get(tsn2_ta_ptr(t) + i * tsn2_ek_size[t->ek], t->ek);
    arr = tsn2_new_arr((uint32_t)n, vals);
  }
  free(vals);
  TsnSB2 body = {0}; tsn2_fmt_value(c, &body, arr, rt);
  if (tsn2_sb_has(&body, '\n') || (long)(body.n + pre.n) + c->indent > (long)tsn2_brk(c) - 4) { tsn2_unsup("inspecting a typed array that does not fit on one line"); return; }
  tsn2_sb_sb(res, &pre); tsn2_sb_sb(res, &body);
  free(pre.u); free(body.u);
}

// GC: the tracer above, registered for both kinds
TSN2_FN void tsn2_bytes_trace_k(void *p) { tsn2_bytes_trace((TsnObj2 *)p); }
TSN2_GC_KIND(TSN2_K_ABUF, tsn2_bytes_trace_k)
TSN2_GC_KIND(TSN2_K_BYTES, tsn2_bytes_trace_k)
#endif
