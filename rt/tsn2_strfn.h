// Typed String.prototype functions (OOp::StrFn, src/lir_opt.rs str_typed): the receiver a proven string, number
// arguments already unboxed. Same results as the natives of tsn2_lib_str.h.
#ifndef TSN2_STRFN_H
#define TSN2_STRFN_H

// ToIntegerOrInfinity of a double as an int64 (the infinities and everything beyond 2^62 clamped: string lengths are far below)
static inline int64_t tsn2p_ti(double d) {
  if (d != d) return 0;
  return d >= 4611686018427387904.0 ? INT64_MAX : d <= -4611686018427387904.0 ? -(INT64_MAX / 2) : (int64_t)d;
}
static inline uint32_t tsn2p_rel(int64_t i, uint32_t n) {   // a relative index clamped to 0..n
  if (i < 0) { i += n; return i < 0 ? 0 : (uint32_t)i; }
  return i > n ? n : (uint32_t)i;
}
static inline uint32_t tsn2p_clamp(int64_t i, uint32_t n) { return i < 0 ? 0 : i > n ? n : (uint32_t)i; }
TSN2_FN TsnV tsn2p_slice(TsnV o, int64_t a, int64_t b) {
  TsnStr2 *s = tsn2_s(o); uint32_t n = s->len;
  return tsn2_sv_sub(s, tsn2p_rel(a, n), tsn2p_rel(b, n));
}
TSN2_FN TsnV tsn2p_substring(TsnV o, int64_t a, int64_t b) {
  TsnStr2 *s = tsn2_s(o); uint32_t n = s->len, x = tsn2p_clamp(a, n), y = tsn2p_clamp(b, n);
  return x < y ? tsn2_sv_sub(s, x, y) : tsn2_sv_sub(s, y, x);
}
TSN2_FN TsnV tsn2p_charat(TsnV o, int64_t i) {
  TsnStr2 *s = tsn2_s(o);
  return i < 0 || i >= s->len ? tsn2_sv(tsn2_str_empty()) : tsn2_str_at(s, i);
}
// `s[k]` (IPred::StrElem): an index in range is the one-unit string; any other number key (-0 is index 0) the generic [[Get]]
TSN2_FN TsnV tsn2p_strelem(TsnV o, double k) { return tsn2_get_elem_num(o, k); }
// `s[k] === "c"` (IPred::StrElemEq): the code unit compared; off the string (or a non-integer key) the generic [[Get]]
static inline __attribute__((always_inline)) bool tsn2p_strelem_is(TsnV o, double k, uint16_t c) {
  TsnStr2 *s = tsn2_s(o);
  if (__builtin_expect(k >= 0 && k < (double)s->len, 1) && k == (double)(int64_t)k) return tsn2_cua(s, (uint32_t)(int64_t)k) == c;
  return tsn2_stricteq(tsn2_get_elem(o, tsn2_num(k)), tsn2_sv(tsn2_str_unit(c)));
}
// the search string: any primitive (a Symbol throws, the pending exception is checked after the call)
static inline TsnStr2 *tsn2p_needle(TsnV v) { return tsn2_isstr(v) ? tsn2_s(v) : tsn2_tostr_s(v); }
TSN2_FN int64_t tsn2p_indexof(TsnV o, TsnV v, int64_t from) {
  TsnStr2 *n = tsn2p_needle(v), *s = tsn2_s(o);
  return tsn2_str_find(s, n, tsn2p_clamp(from, s->len));
}
TSN2_FN bool tsn2p_includes(TsnV o, TsnV v, int64_t from) { return tsn2p_indexof(o, v, from) >= 0; }
// `"<constant>".includes(s[k])` (IPred::StrElemIn): the unit looked for in the constant; off the string, the generic search
static inline __attribute__((always_inline)) bool tsn2p_strelem_in(TsnV o, double k, TsnV lit) {
  TsnStr2 *s = tsn2_s(o);
  if (__builtin_expect(k >= 0 && k < (double)s->len, 1) && k == (double)(int64_t)k) {
    uint16_t c = tsn2_cua(s, (uint32_t)(int64_t)k);
    TsnStr2 *l = tsn2_s(lit);
    for (uint32_t i = 0; i < l->len; i++) if (tsn2_cua(l, i) == c) return true;
    return false;
  }
  return tsn2p_includes(lit, tsn2_get_elem(o, tsn2_num(k)), 0);
}
TSN2_FN bool tsn2p_startswith(TsnV o, TsnV v, int64_t from) {
  TsnStr2 *n = tsn2_flat(tsn2p_needle(v)), *s = tsn2_s(o);
  return tsn2_str_match_at(s, n, tsn2p_clamp(from, s->len));
}
// lir_cat::prefixes. The two parts have already passed their template
// conversions. Only compare flat strings here. The length bound keeps the
// sum representable and below the concatenation limit even on a mismatch.
TSN2_FN bool tsn2p_startswith_cat2(TsnV o, TsnV a, TsnV b) {
  if (__builtin_expect(tsn2_isstr(a) && tsn2_isstr(b), 1)) {
    TsnStr2 *s = tsn2_s(o), *x = tsn2_s(a), *y = tsn2_s(b);
    if (x->len < TSN2_CAT_LONG && y->len < TSN2_CAT_LONG &&
        s->kind != TSN2_SROPE && x->kind != TSN2_SROPE && y->kind != TSN2_SROPE) {
      if (x->len + y->len > s->len) return false;
      if (s->kind == TSN2_S1 && x->kind == TSN2_S1 && y->kind == TSN2_S1)
        return !memcmp(s->b, x->b, x->len) && !memcmp(s->b + x->len, y->b, y->len);
      return tsn2_str_match_at(s, x, 0) && tsn2_str_match_at(s, y, x->len);
    }
  }
  return tsn2p_startswith(o, tsn2_cat2(a, b), 0);
}
// A non-string receiver can observe the concatenated argument and return
// any value. Keep the original cache and call it with exactly one argument.
TSN2_FN TsnV tsn2p_startswith_cat2_maybe(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV a, TsnV b) {
  if (__builtin_expect(tsn2_isstr(o), 1)) return tsn2_bool(tsn2p_startswith_cat2(o, a, b));
  TsnV needle = tsn2_cat2(a, b);
  return tsn2p_callm(o, k, cp, 1, &needle);
}
TSN2_FN TsnV tsn2p_startswith_cat2_loaded(TsnV m, TsnV o, TsnStr2 *k, TsnV a, TsnV b) {
  if (__builtin_expect(m == TSN2_HOLE, 1)) return tsn2_bool(tsn2p_startswith_cat2(o, a, b));
  TsnV needle = tsn2_cat2(a, b);
  return tsn2p_callmf(m, o, k, 1, &needle);
}
TSN2_FN bool tsn2p_endswith(TsnV o, TsnV v, int64_t end) {
  TsnStr2 *n = tsn2_flat(tsn2p_needle(v)), *s = tsn2_s(o);
  uint32_t e = tsn2p_clamp(end, s->len);
  return n->len <= e && tsn2_str_match_at(s, n, e - n->len);
}

// [[Get]] of "length" at a site of unknown receiver: strings and arrays first
TSN2_FN TsnV tsn2_getlen(TsnV o, TsnStr2 *k, TsnIC2 *ic) {
  if (tsn2_isstr(o)) return tsn2_num(tsn2_s(o)->len);
  if (tsn2_isobj(o)) {
    if (tsn2_o(o)->hc->kind == TSN2_K_ARRAY) return tsn2_num(((TsnArr2 *)tsn2_o(o))->len);
    if (tsn2_o(o)->hc == ic->hc) return *tsn2_ic_slot(tsn2_o(o), ic);
  }
  return tsn2_get_slow(o, k, ic);
}
// [[Get]] of "length" of a value TypeScript declares a string (an element of a `string[]` field: src/hir_types.rs
// elem_hint, not trusted): a string's length inline, anything else the generic read out of line
TSN2_FN __attribute__((noinline, cold)) TsnV tsn2p_slen_o(TsnV o) { TsnIC2 ic = {0}; return tsn2_getlen(o, tsn2_k_length, &ic); }
static inline __attribute__((always_inline)) TsnV tsn2p_slen(TsnV o) { return __builtin_expect(tsn2_isstr(o), 1) ? tsn2_num(tsn2_s(o)->len) : tsn2p_slen_o(o); }
// code unit p of the string o when it is flat (or a flattened rope) and p an index in range; else -1 (the caller's general path)
static inline __attribute__((always_inline)) int32_t tsn2p_cu_fast(TsnV o, double p) {
  TsnStr2 *s = tsn2_s(o); uint32_t off = 0, n = s->len;
  if (__builtin_expect(s->kind == TSN2_SROPE, 0)) {   // a flattened rope, or a substring node (its units in place)
    if (tsn2_ropep(s)[1]) { if (s->pad != TSN2_SLICE) return -1; off = s->pad2; }
    s = tsn2_ropep(s)[0];
  }
  return __builtin_expect(p >= 0 && p < (double)n, 1) ? (int32_t)tsn2_cu(s, off + (uint32_t)p) : -1;
}
// OOp::CallM of "charCodeAt" with one argument: a string's own method (found through the site's cache) runs here. The common
// case (a flat string, an index in range) inline; everything else out of line.
TSN2_FN __attribute__((noinline)) TsnV tsn2p_callm_cca_o(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  TsnPIC2 *c = *cp;
  if (__builtin_expect(tsn2_isstr(o) && tsn2_isnum(x) && c && c->e[0].hc == TSN2_GETC_STR && c->e[0].ep == tsn2_proto_epoch, 1)) {
    TsnV f = *c->e[0].p;
    if (__builtin_expect(tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == tsn2_strp_charcodeat, 1)) return tsn2_num(tsn2p_charcode(o, tsn2_d(x)));
  }
  return tsn2p_callm(o, k, cp, 1, &x);
}
static inline __attribute__((always_inline)) TsnV tsn2p_callm_cca(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  TsnPIC2 *c = *cp;
  if (__builtin_expect(tsn2_isstr(o) && tsn2_isnum(x) && c && c->e[0].hc == TSN2_GETC_STR && c->e[0].ep == tsn2_proto_epoch, 1)) {
    TsnV f = *c->e[0].p;
    if (__builtin_expect(tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == tsn2_strp_charcodeat, 1)) {
      int32_t u = tsn2p_cu_fast(o, tsn2_d(x));
      if (__builtin_expect(u >= 0, 1)) return tsn2_num((double)u);
    }
  }
  return tsn2p_callm_cca_o(o, k, cp, x);
}
// IPred::StrMaybe charCodeAt (String.prototype.charCodeAt pinned, src/predict_natives.rs str_direct_maybe): no cache test
// (a rope, an index out of range, not a string: the cache's path; outside loops the call of tsn2p_cca_maybe_o, emit_c_cold.rs)
static inline __attribute__((always_inline)) TsnV tsn2p_cca_maybe(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  if (__builtin_expect(tsn2_isstr(o) && tsn2_isnum(x), 1)) {
    int32_t u = tsn2p_cu_fast(o, tsn2_d(x));
    if (__builtin_expect(u >= 0, 1)) return tsn2_num((double)u);
  }
  return tsn2p_callm_cca_o(o, k, cp, x);
}
TSN2_FN __attribute__((noinline)) TsnV tsn2p_cca_maybe_o(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) { return tsn2p_cca_maybe(o, k, cp, x); }
// OOp::CallM of Math's common functions with numbers: the built-in one, found through the site's cache (Math's own property), runs here;
// the other cases record the place of an error as tsn2p_callm_o does (src/emit_c_site.rs counts on that)
#define TSN2_OWN_CODE(o, c, fn) (c && tsn2_isobj(o) && tsn2_o(o)->hc == (c)->e[0].hc && (c)->e[0].off && tsn2_isfn(*tsn2p_pic_slot(tsn2_o(o), &(c)->e[0])) && \
                                 ((TsnFn2 *)tsn2_o(*tsn2p_pic_slot(tsn2_o(o), &(c)->e[0])))->code == fn)
// (a method already loaded, OOp::CallMF: tsn2p_callmf_<nm>, inline: the loaded function is the built-in. The cache's test
// of CallM is longer: out of line, inline it made colord 3 % slower)
#define TSN2_CALLM_MATH1(nm, expr) TSN2_FN __attribute__((noinline)) TsnV tsn2p_callm_##nm(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV v) { \
  TsnPIC2 *c = *cp; \
  if (__builtin_expect(tsn2_isnum(v) && TSN2_OWN_CODE(o, c, tsn2_math_##nm), 1)) { double x = tsn2_d(v); return tsn2_numr(expr); } \
  return tsn2p_callm_o(o, k, cp, 1, &v); \
} \
static inline __attribute__((always_inline)) TsnV tsn2p_callmf_##nm(TsnV f, TsnV o, TsnStr2 *k, TsnV v) { \
  if (__builtin_expect(tsn2_isnum(v) && tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == tsn2_math_##nm, 1)) { double x = tsn2_d(v); return tsn2_numr(expr); } \
  return tsn2p_callmf(f, o, k, 1, &v); \
}
TSN2_CALLM_MATH1(floor, tsn2_floor(x))
TSN2_CALLM_MATH1(ceil, tsn2_ceil(x))
TSN2_CALLM_MATH1(round, tsn2_round(x))
TSN2_CALLM_MATH1(abs, fabs(x))
TSN2_CALLM_MATH1(trunc, trunc(x))
TSN2_CALLM_MATH1(sign, x != x ? NAN : x > 0 ? 1 : x < 0 ? -1 : x)
TSN2_CALLM_MATH1(clz32, (double)(tsn2_touint32(x) ? __builtin_clz(tsn2_touint32(x)) : 32))
TSN2_FN __attribute__((noinline)) TsnV tsn2p_callm_imul(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV v, TsnV w) {
  TsnPIC2 *c = *cp;
  if (__builtin_expect(tsn2_isnum(v) && tsn2_isnum(w) && TSN2_OWN_CODE(o, c, tsn2_math_imul), 1))
    return tsn2_num((double)(int32_t)(tsn2_touint32(tsn2_d(v)) * tsn2_touint32(tsn2_d(w))));
  TsnV a[2] = { v, w };
  return tsn2p_callm_o(o, k, cp, 2, a);
}
TSN2_FN __attribute__((noinline)) TsnV tsn2p_callmf_imul(TsnV f, TsnV o, TsnStr2 *k, TsnV v, TsnV w) {
  if (__builtin_expect(tsn2_isnum(v) && tsn2_isnum(w) && tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == tsn2_math_imul, 1))
    return tsn2_num((double)(int32_t)(tsn2_touint32(tsn2_d(v)) * tsn2_touint32(tsn2_d(w))));
  TsnV a[2] = { v, w };
  return tsn2p_callmf(f, o, k, 2, a);
}
#define TSN2_CALLM_MATH2(nm, mx) TSN2_FN __attribute__((noinline)) TsnV tsn2p_callm_##nm(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV v, TsnV w) { \
  TsnPIC2 *c = *cp; \
  if (__builtin_expect(tsn2_isnum(v) && tsn2_isnum(w) && TSN2_OWN_CODE(o, c, tsn2_math_##nm), 1)) { \
    double x = tsn2_d(v), y = tsn2_d(w); \
    if (mx ? x > y : x < y) return v; \
    if (mx ? x < y : x > y) return w;   /* (equal: the zeros' signs; NaN) */ \
  } \
  TsnV a[2] = { v, w }; \
  return tsn2p_callm_o(o, k, cp, 2, a); \
} \
TSN2_FN __attribute__((noinline)) TsnV tsn2p_callmf_##nm##_s(TsnV f, TsnV o, TsnStr2 *k, TsnV v, TsnV w) { \
  TsnV a[2] = { v, w }; \
  return tsn2p_callmf(f, o, k, 2, a); \
} \
static inline __attribute__((always_inline)) TsnV tsn2p_callmf_##nm(TsnV f, TsnV o, TsnStr2 *k, TsnV v, TsnV w) { \
  if (__builtin_expect(tsn2_isnum(v) && tsn2_isnum(w) && tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == tsn2_math_##nm, 1)) { \
    double x = tsn2_d(v), y = tsn2_d(w); \
    if (mx ? x > y : x < y) return v; \
    if (mx ? x < y : x > y) return w; \
  } \
  return tsn2p_callmf_##nm##_s(f, o, k, v, w); \
}
TSN2_CALLM_MATH2(max, 1)
TSN2_CALLM_MATH2(min, 0)
// OOp::CallMF of "charCodeAt" with one argument (f: the method), the same way
TSN2_FN __attribute__((noinline)) TsnV tsn2p_callmf_cca_o(TsnV f, TsnV o, TsnStr2 *k, TsnV x) {
  if (__builtin_expect(tsn2_isstr(o) && tsn2_isnum(x) && tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == tsn2_strp_charcodeat, 1)) return tsn2_num(tsn2p_charcode(o, tsn2_d(x)));
  return tsn2p_callmf(f, o, k, 1, &x);
}
static inline __attribute__((always_inline)) TsnV tsn2p_callmf_cca(TsnV f, TsnV o, TsnStr2 *k, TsnV x) {
  if (__builtin_expect(tsn2_isstr(o) && tsn2_isnum(x) && tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == tsn2_strp_charcodeat, 1)) {
    int32_t u = tsn2p_cu_fast(o, tsn2_d(x));
    if (__builtin_expect(u >= 0, 1)) return tsn2_num((double)u);
  }
  return tsn2p_callmf_cca_o(f, o, k, x);
}
// OOp::CallM of "fromCharCode" with one number: String's own built-in (found through the site's cache) runs here
TSN2_FN __attribute__((noinline)) TsnV tsn2p_callm_fcc(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV v) {
  TsnPIC2 *c = *cp;
  if (__builtin_expect(tsn2_isnum(v) && TSN2_OWN_CODE(o, c, tsn2_str_fromcharcode), 1)) return tsn2_sv(tsn2_str_unit((uint16_t)tsn2_touint32(tsn2_d(v))));
  return tsn2p_callm_o(o, k, cp, 1, &v);
}
// OOp::CallM / CallMF of "substring" / "slice" with two numbers: the built-in of a string's method (found through the site's
// cache / loaded before) runs here without an argument array
TSN2_FN __attribute__((noinline)) TsnV tsn2p_callmf_sub(TsnV f, TsnV o, TsnStr2 *k, TsnV a, TsnV b) {
  if (tsn2_isstr(o) && tsn2_isnum(a) && tsn2_isnum(b) && tsn2_isfn(f)) {
    TsnCode2 c = ((TsnFn2 *)tsn2_o(f))->code;
    if (c == tsn2_strp_substring) return tsn2p_substring(o, tsn2p_ti(tsn2_d(a)), tsn2p_ti(tsn2_d(b)));
    if (c == tsn2_strp_slice) return tsn2p_slice(o, tsn2p_ti(tsn2_d(a)), tsn2p_ti(tsn2_d(b)));
  }
  TsnV x[2] = { a, b };
  return tsn2p_callmf(f, o, k, 2, x);
}
TSN2_FN __attribute__((noinline)) TsnV tsn2p_callm_sub(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV a, TsnV b) {
  TsnPIC2 *c = *cp;
  if (tsn2_isstr(o) && c && c->e[0].hc == TSN2_GETC_STR && c->e[0].ep == tsn2_proto_epoch) { TsnV v = tsn2p_callmf_sub(*c->e[0].p, o, k, a, b); TSN2_RAISED_AT(cp); return v; }
  TsnV x[2] = { a, b };
  return tsn2p_callm_o(o, k, cp, 2, x);
}
// OOp::CallNativeS of "slice" with 2 arguments on a receiver that may be a string (String.prototype.slice pinned):
// avoids tsn2p_ns_str_o indirect call and stack argv array, inlining short 1-byte slices directly.
TSN2_HOT TsnV tsn2p_slice_maybe(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV va, TsnV vb) {
  if (__builtin_expect(tsn2_isstr(o), 1)) {
    TsnStr2 *s = tsn2_s(o); uint32_t n = s->len;
    if (__builtin_expect(s->kind == TSN2_S1 && tsn2_isnum(va) && tsn2_isnum(vb), 1)) {
      double da = tsn2_d(va), db = tsn2_d(vb);
      if (__builtin_expect(da >= 0.0 && db >= 0.0 && da <= (double)n && db <= (double)n, 1)) {
        uint32_t a = (uint32_t)da, b = (uint32_t)db;
        if (__builtin_expect((double)a == da && (double)b == db, 1)) {
          if (a >= b) return tsn2_sv(tsn2_str_empty());
          uint32_t m = b - a;
          if (m == 1) return tsn2_sv(tsn2_str_unit((uint8_t)s->b[a]));
          if (m < TSN2_SLICE_MIN) return tsn2_sv(tsn2_str1_sub(s->b + a, m));
          if (a == 0 && b == n) return o;
          TsnStr2 *r = (TsnStr2 *)tsn2_alloc_noinit(TSN2_GK_STR, sizeof(TsnStr2) + 2 * sizeof(TsnStr2 *));
          r->len = m; r->kind = TSN2_SROPE; r->interned = 0; r->wide = 0; r->pad = TSN2_SLICE; r->hash = 0; r->pad2 = a;
          tsn2_ropep(r)[0] = tsn2_ropep(r)[1] = s;
          return tsn2_sv(r);
        }
      }
    }
    const TsnV a2[2] = { va, vb };
    return tsn2_strp_slice(NULL, o, 2, a2);
  }
  const TsnV a2[2] = { va, vb };
  return tsn2p_callm_o(o, k, cp, 2, a2);
}
// OOp::LoadM of a receiver proven a string: the string entry of the site's cache inline, the rest out of line
static inline __attribute__((always_inline)) TsnV tsn2p_loadm_s(TsnV o, TsnStr2 *k, TsnPIC2 **cp) {
  TsnPIC2 *c = *cp;
  if (__builtin_expect(tsn2_isstr(o) && c && c->e[0].hc == TSN2_GETC_STR && c->e[0].ep == tsn2_proto_epoch, 1)) return *c->e[0].p;
  return tsn2p_loadm(o, k, cp);
}
#endif
