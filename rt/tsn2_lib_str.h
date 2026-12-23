// tsn2_lib_str.h — String and String.prototype (docs/design-v2-ir.md §8.2: every position, length and comparison is in UTF-16
// code units). Included by tsn2_lib.h.
#ifndef TSN2_LIB_STR_H
#define TSN2_LIB_STR_H
#include "tsn_str_tables.h"   // Unicode case mappings (generated from Node's ICU; shared with v1's runtime)

// RequireObjectCoercible(this) then ToString
TSN2_FN TsnStr2 *tsn2_this_str(TsnV t, const char *m) {
  if (tsn2_nullish(t)) { char b[160]; snprintf(b, sizeof b, "String.prototype.%s called on null or undefined", m); tsn2_throw_type_r("%s", b); return NULL; }   // callers return
  return tsn2_flat(tsn2_tostr_s(t));
}
// the same, the string as it is (not flat)
TSN2_FN TsnStr2 *tsn2_this_stra(TsnV t, const char *m) {
  if (__builtin_expect(tsn2_isstr(t), 1)) return tsn2_s(t);
  return tsn2_this_str(t, m);
}
TSN2_FN TsnV tsn2_sv_sub(TsnStr2 *s, uint32_t a, uint32_t b) { return tsn2_sv(tsn2_str_part(s, a, b)); }
// tsn2_str_find on a two-byte haystack u[0..hl) (n: flat, not longer than hl): the needle's units (a one-byte needle widened),
// then tsn2_findw
TSN2_FN int64_t tsn2_str_find16(const uint16_t *u, uint32_t hl, TsnStr2 *n, uint32_t from) {
  uint32_t m = n->len; uint16_t sb[64], *w = sb; int64_t r = -1;
  const uint16_t *nu = tsn2_s2p(n);
  if (n->kind == TSN2_S1) {
    if (m > 64) { w = (uint16_t *)malloc(2 * (size_t)m); if (!w) tsn2_oom(); }
    for (uint32_t j = 0; j < m; j++) w[j] = tsn2_s1p(n)[j];
    nu = w;
  }
  r = tsn2_findw((const uint8_t *)u, 2 * (size_t)hl, (const uint8_t *)nu, 2 * (size_t)m, 2 * (size_t)from, 2);   // (tsn2_simd.h)
  if (w != sb) free(w);
  return r;
}
// first index >= from where n occurs in h (code units), or -1
TSN2_FN int64_t tsn2_str_find(TsnStr2 *h, TsnStr2 *n, uint32_t from) {
  uint32_t hl = h->len, off; h = tsn2_flat_at(h, &off); n = tsn2_flat(n);
  const char *hb = h->b + off;   // (one-byte strings)
  if (n->len == 0) return from <= hl ? from : hl;
  if (n->len > hl) return -1;
  if (h->kind == TSN2_S1 && n->kind == TSN2_S1) {
    return tsn2_findw((const uint8_t *)hb, hl, (const uint8_t *)n->b, n->len, from, 1);   // (tsn2_simd.h)
  }
  if (h->kind == TSN2_S1) return -1;   // a two-byte needle has a unit > 0xFF a one-byte haystack cannot contain
  return tsn2_str_find16(tsn2_s2p(h) + off, hl, n, from);
}
TSN2_FN bool tsn2_str_match_at(TsnStr2 *h, TsnStr2 *n, uint32_t at) {
  if ((uint64_t)at + n->len > h->len) return false;
  uint32_t off; h = tsn2_flat_at(h, &off); at += off;
  if (h->kind == n->kind) return h->kind == TSN2_S1 ? !memcmp(h->b + at, n->b, n->len) : !memcmp(tsn2_s2p(h) + at, tsn2_s2p(n), 2 * (size_t)n->len);
  for (uint32_t j = 0; j < n->len; j++) if (tsn2_cu(h, at + j) != tsn2_cu(n, j)) return false;
  return true;
}
TSN2_FN double tsn2_arg_int(int argc, const TsnV *argv, int i, double dflt) { return argc > i && argv[i] != TSN2_UNDEF ? tsn2_toint_d(tsn2_tonum(argv[i])) : dflt; }
TSN2_FN uint32_t tsn2_clamp_u(double d, uint32_t len) { return d < 0 ? 0 : d > len ? len : (uint32_t)d; }

TSN2_NATIVE(tsn2_str_call) {
  TSN2_UNUSED;
  if (!argc) return tsn2_sv(tsn2_str_empty());
  if (tsn2_issym(argv[0])) return tsn2_sv(tsn2_sym_text(tsn2_sym(argv[0])));   // String(sym) is the one explicit conversion
  return tsn2_tostr(argv[0]);
}
TSN2_NATIVE(tsn2_str_fromcharcode) {
  TSN2_UNUSED; TsnSB2 b = {0};
  if (argc == 1) return tsn2_sv(tsn2_str_unit((uint16_t)tsn2_touint32(tsn2_tonum(argv[0]))));
  for (int i = 0; i < argc; i++) tsn2_sb_unit(&b, (uint16_t)tsn2_touint32(tsn2_tonum(argv[i])));
  return tsn2_sv(tsn2_sb_done(&b));
}
TSN2_NATIVE(tsn2_str_fromcodepoint) {
  TSN2_UNUSED;
  if (__builtin_expect(argc == 1 && tsn2_isnum(argv[0]), 1)) {
    double d = tsn2_d(argv[0]);
    if (__builtin_expect(d >= 0.0 && d <= 0x10FFFF, 1)) {
      uint32_t cp = (uint32_t)d;
      if (__builtin_expect((double)cp == d, 1)) {
        if (__builtin_expect(cp < 0x10000, 1)) return tsn2_sv(tsn2_str_unit((uint16_t)cp));
        cp -= 0x10000;
        uint16_t u[2] = { (uint16_t)(0xD800 + (cp >> 10)), (uint16_t)(0xDC00 + (cp & 0x3FF)) };
        return tsn2_sv(tsn2_str16(u, 2));
      }
    }
  }
  TsnSB2 b = {0};
  for (int i = 0; i < argc; i++) {
    double d = tsn2_tonum(argv[i]);
    if (d != trunc(d) || d < 0 || d > 0x10FFFF) { char m[64]; TsnStr2 *s = tsn2_tostr_s(argv[i]); char *c = tsn2_str_cstr(s); snprintf(m, sizeof m, "Invalid code point %s", c); tsn2_throw_range(m); free(b.u); return TSN2_UNDEF; }
    uint32_t cp = (uint32_t)d;
    if (cp >= 0x10000) { cp -= 0x10000; tsn2_sb_unit(&b, (uint16_t)(0xD800 + (cp >> 10))); tsn2_sb_unit(&b, (uint16_t)(0xDC00 + (cp & 0x3FF))); }
    else tsn2_sb_unit(&b, (uint16_t)cp);
  }
  return tsn2_sv(tsn2_sb_done(&b));
}
TSN2_NATIVE(tsn2_strp_tostring) { TSN2_UNUSED; if (tsn2_is_primw(t) && tsn2_isstr(tsn2_primw_unwrap(t))) t = tsn2_primw_unwrap(t); if (!tsn2_isstr(t)) { tsn2_throw_type_r("%s", "String.prototype.toString requires that 'this' be a String"); return TSN2_UNDEF; } return t; }
// String.prototype.valueOf (22.1.3.30): the same value, but V8's message names valueOf (the toString native above names toString)
TSN2_NATIVE(tsn2_strp_valueof) { TSN2_UNUSED; if (tsn2_is_primw(t) && tsn2_isstr(tsn2_primw_unwrap(t))) t = tsn2_primw_unwrap(t); if (!tsn2_isstr(t)) { tsn2_throw_type_r("%s", "String.prototype.valueOf requires that 'this' be a String"); return TSN2_UNDEF; } return t; }
TSN2_FN __attribute__((noinline, cold)) TsnV tsn2_strp_slice_slow(TsnV t, int argc, const TsnV *argv) {
  TsnStr2 *s = tsn2_this_stra(t, "slice"); if (!s) return TSN2_UNDEF; uint32_t n = s->len;
  uint32_t a = tsn2_relidx(TSN2_ARG(0), n, 0), b = tsn2_relidx(TSN2_ARG(1), n, n);
  return tsn2_sv_sub(s, a, b);
}
TSN2_NATIVE(tsn2_strp_slice) {
  TSN2_UNUSED;
  if (__builtin_expect(tsn2_isstr(t), 1)) {
    TsnStr2 *s = tsn2_s(t); uint32_t n = s->len;
    if (__builtin_expect(s->kind == TSN2_S1 && argc >= 1 && tsn2_isnum(argv[0]) && (argc == 1 || argv[1] == TSN2_UNDEF || tsn2_isnum(argv[1])), 1)) {
      double da = tsn2_d(argv[0]);
      double db = (argc == 1 || argv[1] == TSN2_UNDEF) ? (double)n : tsn2_d(argv[1]);
      if (__builtin_expect(da >= 0.0 && db >= 0.0 && da <= (double)n && db <= (double)n, 1)) {
        uint32_t a = (uint32_t)da, b = (uint32_t)db;
        if (__builtin_expect((double)a == da && (double)b == db, 1)) {
          if (a >= b) return tsn2_sv(tsn2_str_empty());
          uint32_t m = b - a;
          if (m == 1) return tsn2_sv(tsn2_str_unit((uint8_t)s->b[a]));
          if (m < TSN2_SLICE_MIN) return tsn2_sv(tsn2_str1_sub(s->b + a, m));
          if (a == 0 && b == n) return t;
          TsnStr2 *r = (TsnStr2 *)tsn2_alloc_noinit(TSN2_GK_STR, sizeof(TsnStr2) + 2 * sizeof(TsnStr2 *));
          r->len = m; r->kind = TSN2_SROPE; r->interned = 0; r->wide = 0; r->pad = TSN2_SLICE; r->hash = 0; r->pad2 = a;
          tsn2_ropep(r)[0] = tsn2_ropep(r)[1] = s;
          return tsn2_sv(r);
        }
      }
    }
    uint32_t a, b;
    if (__builtin_expect(tsn2_relidx_in(TSN2_ARG(0), n, 0, &a) && tsn2_relidx_in(TSN2_ARG(1), n, n, &b), 1))
      return tsn2_sv_sub(s, a, b);
  }
  return tsn2_strp_slice_slow(t, argc, argv);
}
TSN2_NATIVE(tsn2_strp_substring) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "substring"); if (!s) return TSN2_UNDEF; uint32_t n = s->len;
  uint32_t a = tsn2_clamp_u(tsn2_arg_int(argc, argv, 0, 0), n), b = tsn2_clamp_u(tsn2_arg_int(argc, argv, 1, n), n);
  return a < b ? tsn2_sv_sub(s, a, b) : tsn2_sv_sub(s, b, a);
}
TSN2_NATIVE(tsn2_strp_substr) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "substr"); if (!s) return TSN2_UNDEF; uint32_t n = s->len;
  uint32_t a = tsn2_relidx(TSN2_ARG(0), n, 0);
  double l = tsn2_arg_int(argc, argv, 1, n); uint32_t e = l <= 0 ? a : (l >= (double)(n - a) ? n : a + (uint32_t)l);
  return tsn2_sv_sub(s, a, e);
}
TSN2_NATIVE(tsn2_strp_indexof) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "indexOf"); if (!s) return TSN2_UNDEF; TsnStr2 *n = tsn2_tostr_s(TSN2_ARG(0));
  return tsn2_num((double)tsn2_str_find(s, n, tsn2_clamp_u(tsn2_arg_int(argc, argv, 1, 0), s->len)));
}
TSN2_NATIVE(tsn2_strp_lastindexof) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_str(t, "lastIndexOf"); if (!s) return TSN2_UNDEF; TsnStr2 *n = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0)));
  double p = argc > 1 ? tsn2_tonum(argv[1]) : NAN;
  double start = p != p ? INFINITY : tsn2_toint_d(p);
  if (n->len > s->len) return tsn2_num(-1);
  uint32_t from = tsn2_clamp_u(start, s->len - n->len);
  for (int64_t i = from; i >= 0; i--) if (tsn2_str_match_at(s, n, (uint32_t)i)) return tsn2_num((double)i);
  return tsn2_num(-1);
}
TSN2_NATIVE(tsn2_strp_includes) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "includes"); if (!s) return TSN2_UNDEF;
  TsnStr2 *n = tsn2_tostr_s(TSN2_ARG(0));
  return tsn2_bool(tsn2_str_find(s, n, tsn2_clamp_u(tsn2_arg_int(argc, argv, 1, 0), s->len)) >= 0);
}
TSN2_NATIVE(tsn2_strp_startswith) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "startsWith"); if (!s) return TSN2_UNDEF; TsnStr2 *n = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0)));
  return tsn2_bool(tsn2_str_match_at(s, n, tsn2_clamp_u(tsn2_arg_int(argc, argv, 1, 0), s->len)));
}
TSN2_NATIVE(tsn2_strp_endswith) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "endsWith"); if (!s) return TSN2_UNDEF; TsnStr2 *n = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0)));
  uint32_t e = tsn2_clamp_u(tsn2_arg_int(argc, argv, 1, s->len), s->len);
  return tsn2_bool(n->len <= e && tsn2_str_match_at(s, n, e - n->len));
}
TSN2_NATIVE(tsn2_strp_charat) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "charAt"); if (!s) return TSN2_UNDEF; double p = tsn2_arg_int(argc, argv, 0, 0);
  return p < 0 || p >= s->len ? tsn2_sv(tsn2_str_empty()) : tsn2_str_at(s, (int64_t)p);
}
TSN2_NATIVE(tsn2_strp_charcodeat) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "charCodeAt"); if (!s) return TSN2_UNDEF; double p = tsn2_arg_int(argc, argv, 0, 0);
  return p < 0 || p >= s->len ? tsn2_num(NAN) : tsn2_num(tsn2_cua(s, (uint32_t)p));
}
TSN2_NATIVE(tsn2_strp_codepointat) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "codePointAt"); if (!s) return TSN2_UNDEF; double p = tsn2_arg_int(argc, argv, 0, 0);
  if (p < 0 || p >= s->len) return TSN2_UNDEF;
  uint32_t i = (uint32_t)p; uint16_t c = tsn2_cua(s, i);
  if (c >= 0xD800 && c <= 0xDBFF && i + 1 < s->len) { uint16_t d = tsn2_cua(s, i + 1); if (d >= 0xDC00 && d <= 0xDFFF) return tsn2_num(0x10000 + ((c - 0xD800) << 10) + (d - 0xDC00)); }
  return tsn2_num(c);
}
TSN2_NATIVE(tsn2_strp_at) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "at"); if (!s) return TSN2_UNDEF; double p = tsn2_arg_int(argc, argv, 0, 0);
  if (p < 0) p += s->len;
  return p < 0 || p >= s->len ? TSN2_UNDEF : tsn2_str_at(s, (int64_t)p);
}
TSN2_NATIVE(tsn2_strp_concat) {
  // no flattening of the receiver (tsn2_this_str does): `s = s.concat(x)` in a loop appends like `s + x` (ropes), not
  // a copy of the whole string per call
  TSN2_UNUSED;
  if (tsn2_nullish(t)) { tsn2_throw_type_r("%s", "String.prototype.concat called on null or undefined"); return TSN2_UNDEF; }
  TsnStr2 *s = tsn2_tostr_s(t); if (tsn2_pend) return TSN2_UNDEF;
  for (int i = 0; i < argc; i++) s = tsn2_str_cat(s, tsn2_tostr_s(argv[i]));
  return tsn2_sv(s);
}
// trim: 1 start, 2 end, 3 both
TSN2_FN TsnV tsn2_trim(TsnV t, int which, const char *m) {
  // (a substring node is flattened here, as before: the result is often read unit by unit, and a flat string is read faster —
  // partial-json's parser was 8 % slower on the substring node itself; notes/v2str, REPORT-v2str.md)
  TsnStr2 *s = tsn2_this_str(t, m); if (!s) return TSN2_UNDEF; uint32_t a = 0, b = s->len;
  if (which & 1) while (a < b && tsn2_is_jsws(tsn2_cu(s, a))) a++;
  if (which & 2) while (b > a && tsn2_is_jsws(tsn2_cu(s, b - 1))) b--;
  return tsn2_sv_sub(s, a, b);
}
TSN2_NATIVE(tsn2_strp_trim) { TSN2_UNUSED; return tsn2_trim(t, 3, "trim"); }
TSN2_NATIVE(tsn2_strp_trimstart) { TSN2_UNUSED; return tsn2_trim(t, 1, "trimStart"); }
TSN2_NATIVE(tsn2_strp_trimend) { TSN2_UNUSED; return tsn2_trim(t, 2, "trimEnd"); }
TSN2_NATIVE(tsn2_strp_repeat) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_str(t, "repeat"); if (!s) return TSN2_UNDEF; double n = tsn2_toint_d(tsn2_tonum(TSN2_ARG(0)));
  if (n < 0 || isinf(n)) { char m[80], nb[40]; nb[tsn2_numfmt(tsn2_tonum(TSN2_ARG(0)), nb)] = 0; snprintf(m, sizeof m, "Invalid count value: %s", nb); tsn2_throw_range(m); return TSN2_UNDEF; }
  if (!s->len || n == 0) return tsn2_sv(tsn2_str_empty());
  if (n * s->len > (double)((1u << 29) - 24)) { tsn2_throw_range("Invalid string length"); return TSN2_UNDEF; }
  // (s is flat) one copy, then doubled
  uint32_t k = (uint32_t)n; size_t w = s->kind == TSN2_S1 ? 1 : 2, one = s->len * w, all = one * k;
  TsnStr2 *r = w == 1 ? tsn2_salloc1((size_t)s->len * k) : tsn2_salloc2((size_t)s->len * k);
  char *d = w == 1 ? r->b : (char *)tsn2_s2p(r);
  memcpy(d, w == 1 ? s->b : (const char *)tsn2_s2p(s), one);
  for (size_t m = one; m < all;) { size_t c = m < all - m ? m : all - m; memcpy(d + m, d, c); m += c; }
  return tsn2_sv(r);
}
TSN2_FN TsnV tsn2_pad(TsnV t, int argc, const TsnV *argv, bool start) {
  TsnStr2 *s = tsn2_this_str(t, start ? "padStart" : "padEnd"); if (!s) return TSN2_UNDEF;
  double ml = tsn2_toint_d(tsn2_tonum(TSN2_ARG(0)));
  if (ml <= s->len) return tsn2_sv(s);
  TsnStr2 *f = TSN2_ARG(1) == TSN2_UNDEF ? tsn2_iname(" ") : tsn2_flat(tsn2_tostr_s(TSN2_ARG(1)));
  if (!f->len) return tsn2_sv(s);
  if (ml > (double)((1u << 29) - 24)) { tsn2_throw_range("Invalid string length"); return TSN2_UNDEF; }
  uint32_t fill = (uint32_t)ml - s->len;
  TsnSB2 b = {0};
  if (!start) tsn2_sb_str(&b, s);
  for (uint32_t i = 0; i < fill; i++) tsn2_sb_unit(&b, tsn2_cu(f, i % f->len));
  if (start) tsn2_sb_str(&b, s);
  return tsn2_sv(tsn2_sb_done(&b));
}
TSN2_NATIVE(tsn2_strp_padstart) { TSN2_UNUSED; return tsn2_pad(t, argc, argv, true); }
TSN2_NATIVE(tsn2_strp_padend) { TSN2_UNUSED; return tsn2_pad(t, argc, argv, false); }

// ---- case mapping (full Unicode, Node's ICU data; final sigma) ----
TSN2_FN bool tsn2_cp_in(const uint32_t (*r)[2], size_t n, uint32_t cp) {
  size_t lo = 0, hi = n;
  while (lo < hi) { size_t mid = (lo + hi) / 2; if (cp < r[mid][0]) hi = mid; else if (cp > r[mid][1]) lo = mid + 1; else return true; }
  return false;
}
TSN2_FN int tsn2_cp_case(uint32_t cp, int upper, uint32_t *out) {
  const TsnCaseSpecial *sp = upper ? TSN_UPPER_SPECIAL : TSN_LOWER_SPECIAL; size_t lo = 0, hi = upper ? TSN_UPPER_SPECIAL_N : TSN_LOWER_SPECIAL_N;
  while (lo < hi) { size_t mid = (lo + hi) / 2; if (cp < sp[mid].cp) hi = mid; else if (cp > sp[mid].cp) lo = mid + 1; else { for (uint32_t i = 0; i < sp[mid].n; i++) out[i] = sp[mid].out[i]; return (int)sp[mid].n; } }
  const TsnCaseRange *r = upper ? TSN_UPPER_RANGES : TSN_LOWER_RANGES;
  lo = 0; hi = upper ? sizeof TSN_UPPER_RANGES / sizeof TSN_UPPER_RANGES[0] : sizeof TSN_LOWER_RANGES / sizeof TSN_LOWER_RANGES[0];
  while (lo < hi) { size_t mid = (lo + hi) / 2; if (cp < r[mid].lo) hi = mid; else if (cp > r[mid].hi) lo = mid + 1; else { out[0] = (cp - r[mid].lo) % r[mid].step == 0 ? (uint32_t)((int32_t)cp + r[mid].delta) : cp; return 1; } }
  out[0] = cp; return 1;
}
// code point at i (a surrogate pair is one), its width in *w
TSN2_FN uint32_t tsn2_cp_at(TsnStr2 *s, uint32_t i, uint32_t *w) {
  uint16_t c = tsn2_cu(s, i); *w = 1;
  if (c >= 0xD800 && c <= 0xDBFF && i + 1 < s->len) { uint16_t d = tsn2_cu(s, i + 1); if (d >= 0xDC00 && d <= 0xDFFF) { *w = 2; return 0x10000 + ((uint32_t)(c - 0xD800) << 10) + (d - 0xDC00); } }
  return c;
}
TSN2_FN uint32_t tsn2_cp_before(TsnStr2 *s, uint32_t i, uint32_t *w) {
  uint16_t c = tsn2_cu(s, i - 1); *w = 1;
  if (c >= 0xDC00 && c <= 0xDFFF && i >= 2) { uint16_t h = tsn2_cu(s, i - 2); if (h >= 0xD800 && h <= 0xDBFF) { *w = 2; return 0x10000 + ((uint32_t)(h - 0xD800) << 10) + (c - 0xDC00); } }
  return c;
}
#define TSN2_NIGN (sizeof TSN_CASE_IGNORABLE / sizeof TSN_CASE_IGNORABLE[0])
#define TSN2_NCASED (sizeof TSN_CASED / sizeof TSN_CASED[0])
TSN2_FN bool tsn2_final_sigma(TsnStr2 *s, uint32_t at) {
  uint32_t i = at, w; bool before = false;
  while (i > 0) { uint32_t cp = tsn2_cp_before(s, i, &w); i -= w; if (tsn2_cp_in(TSN_CASE_IGNORABLE, TSN2_NIGN, cp)) continue; before = tsn2_cp_in(TSN_CASED, TSN2_NCASED, cp); break; }
  if (!before) return false;
  for (i = at + 1; i < s->len;) { uint32_t cp = tsn2_cp_at(s, i, &w); i += w; if (tsn2_cp_in(TSN_CASE_IGNORABLE, TSN2_NIGN, cp)) continue; return !tsn2_cp_in(TSN_CASED, TSN2_NCASED, cp); }
  return true;
}
// eight units from b[i] (n in all; past them 0), and the top bit of those that are letters of the other case (all below 0x80)
static inline uint64_t tsn2_ascii8(const char *b, uint32_t n, uint32_t i) {
  uint64_t c = 0;
  if (n - i >= 8) memcpy(&c, b + i, 8);
  else for (uint32_t k = n; k > i; k--) c = c << 8 | (uint8_t)b[k - 1];
  return c;
}
static inline uint64_t tsn2_case8(uint64_t c, int upper) {
  const uint64_t k = 0x0101010101010101u, x = c & (0x7F * k);
  uint32_t lo = upper ? 'a' : 'A';
  return (x + (0x80 - lo) * k) & ~(x + (0x80 - lo - 26) * k) & (0x80 * k);
}
TSN2_FN TsnV tsn2_case(TsnV t, int upper) {
  if (__builtin_expect(tsn2_isstr(t), 1)) {
    TsnStr2 *s = tsn2_s(t);
    if (__builtin_expect(s->kind == TSN2_S1, 1)) {
      uint32_t n = s->len;
      if (!n) return t;
      if (n <= 8) {
        uint8_t lo = upper ? 'a' : 'A', hi = 0;
        bool ch = false;
        for (uint32_t i = 0; i < n; i++) {
          uint8_t u = (uint8_t)s->b[i];
          hi |= u;
          if ((uint8_t)(u - lo) < 26u) ch = true;
        }
        if (__builtin_expect(!(hi & 0x80u), 1)) {
          if (__builtin_expect(!ch, 1)) return t;
          if (n == 1) return tsn2_sv(tsn2_str_unit((uint16_t)(s->b[0] ^ 32)));
          TsnStr2 *r = tsn2_salloc1(n);
          for (uint32_t i = 0; i < n; i++) {
            uint8_t u = (uint8_t)s->b[i];
            r->b[i] = (char)((uint8_t)(u - lo) < 26u ? (u ^ 32) : u);
          }
          return tsn2_sv(r);
        }
      }
    }
  }
  TsnStr2 *s = tsn2_this_str(t, upper ? "toUpperCase" : "toLowerCase"); if (!s) return TSN2_UNDEF;
  if (s->kind == TSN2_S1 && s->len == 1 && (uint8_t)s->b[0] < 0x80) {   // one ASCII character (a loop over a text's characters)
    uint8_t c = (uint8_t)s->b[0], r = upper ? (c >= 'a' && c <= 'z' ? c - 32 : c) : (c >= 'A' && c <= 'Z' ? c + 32 : c);
    return r == c ? tsn2_sv(s) : tsn2_sv(tsn2_str_unit(r));
  }
  if (s->kind == TSN2_S1) {   // ASCII fast path when nothing outside ASCII
    uint32_t n = s->len;
    uint64_t hi = 0, ch = 0, c;
    for (uint32_t i = 0; i < n; i += 8) { c = tsn2_ascii8(s->b, n, i); hi |= c; ch |= tsn2_case8(c, upper); }
    if (!(hi & 0x8080808080808080u)) {
      if (!ch) return tsn2_sv(s);   // nothing to change
      if (n == 1) return tsn2_sv(tsn2_str_unit((uint16_t)(s->b[0] ^ 32)));
      TsnStr2 *r = tsn2_salloc1(n);
      uint32_t i = 0;
      for (; i + 8 <= n; i += 8) { memcpy(&c, s->b + i, 8); c ^= tsn2_case8(c, upper) >> 2; memcpy(r->b + i, &c, 8); }
      if (i < n) { c = tsn2_ascii8(s->b, n, i); c ^= tsn2_case8(c, upper) >> 2; for (; i < n; i++, c >>= 8) r->b[i] = (char)c; }
      return tsn2_sv(r);
    }
  }
  TsnSB2 b = {0};
  for (uint32_t i = 0; i < s->len;) {
    uint32_t w, cp = tsn2_cp_at(s, i, &w), m[3]; int k;
    if (cp < 0x80) { m[0] = upper ? (cp >= 'a' && cp <= 'z' ? cp - 32 : cp) : (cp >= 'A' && cp <= 'Z' ? cp + 32 : cp); k = 1; }
    else if (!upper && cp == 0x3A3) { m[0] = tsn2_final_sigma(s, i) ? 0x3C2 : 0x3C3; k = 1; }
    else if (cp >= 0xD800 && cp <= 0xDFFF) { m[0] = cp; k = 1; }   // a lone surrogate stays
    else k = tsn2_cp_case(cp, upper, m);
    for (int j = 0; j < k; j++) {
      uint32_t c = m[j];
      if (c >= 0x10000) { c -= 0x10000; tsn2_sb_unit(&b, (uint16_t)(0xD800 + (c >> 10))); tsn2_sb_unit(&b, (uint16_t)(0xDC00 + (c & 0x3FF))); }
      else tsn2_sb_unit(&b, (uint16_t)c);
    }
    i += w;
  }
  return tsn2_sv(tsn2_sb_done(&b));
}
static inline __attribute__((always_inline)) bool tsn2_case_unchanged_s1(TsnV t, int upper) {
  if (__builtin_expect(tsn2_isstr(t), 1)) {
    TsnStr2 *s = tsn2_s(t);
    if (__builtin_expect(s->kind == TSN2_S1, 1)) {
      uint32_t n = s->len;
      if (!n) return true;
      if (__builtin_expect(n <= 8, 1)) {
        uint64_t c;
        if (n == 8) { memcpy(&c, s->b, 8); }
        else if (n >= 4) { uint32_t w0, w1; memcpy(&w0, s->b, 4); memcpy(&w1, s->b + n - 4, 4); c = (uint64_t)w0 | ((uint64_t)w1 << 32); }
        else if (n >= 2) { uint16_t w0; memcpy(&w0, s->b, 2); c = (uint64_t)w0 | ((uint64_t)(uint8_t)s->b[n - 1] << 16); }
        else { c = (uint8_t)s->b[0]; }
        return ((c & 0x8080808080808080ull) | tsn2_case8(c, upper)) == 0;
      }
    }
  }
  return false;
}
TSN2_NATIVE(tsn2_strp_toupper) { TSN2_UNUSED; return __builtin_expect(tsn2_case_unchanged_s1(t, 1), 1) ? t : tsn2_case(t, 1); }
TSN2_NATIVE(tsn2_strp_tolower) { TSN2_UNUSED; return __builtin_expect(tsn2_case_unchanged_s1(t, 0), 1) ? t : tsn2_case(t, 0); }
// toLocaleLowerCase / toLocaleUpperCase: the locale only matters for Turkish / Azerbaijani / Lithuanian (special casing):
// those stop (explicit), every other locale is the plain mapping
TSN2_FN TsnV tsn2_case_locale(TsnV t, int argc, const TsnV *argv, int upper) {
  TsnV l = TSN2_ARG(0);
  if (tsn2_isarr(l)) l = tsn2_arr(l)->len ? tsn2_arr_get(tsn2_arr(l), 0) : TSN2_UNDEF;
  if (l == TSN2_NULL) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return TSN2_UNDEF; }
  if (l != TSN2_UNDEF) {
    if (!tsn2_isstr(l)) return tsn2_unsup("toLocaleLowerCase / toLocaleUpperCase with a locale that is not a string");
    TsnStr2 *s = tsn2_s(l);
    if (s->len >= 2 && (s->len == 2 || tsn2_cua(s, 2) == '-')) {
      uint32_t a = tsn2_cua(s, 0) | 32, b = tsn2_cua(s, 1) | 32;
      if ((a == 't' && b == 'r') || (a == 'a' && b == 'z') || (a == 'l' && b == 't')) return tsn2_unsup("toLocaleLowerCase / toLocaleUpperCase for tr / az / lt (special casing)");
    }
  }
  return tsn2_case(t, upper);
}
TSN2_NATIVE(tsn2_strp_tolocalelower) { TSN2_UNUSED; return tsn2_case_locale(t, argc, argv, 0); }
TSN2_NATIVE(tsn2_strp_tolocaleupper) { TSN2_UNUSED; return tsn2_case_locale(t, argc, argv, 1); }

// ---- split / replace (string patterns; RegExp is a later lane) ----
TSN2_NATIVE(tsn2_strp_split) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_stra(t, "split"); if (!s) return TSN2_UNDEF; TsnV sepv = TSN2_ARG(0);   // (a substring node: its parts are parts of its string)
  if (tsn2_isobj(sepv) && tsn2_rxh.split) {
    // (RegExp's: tsn2_rxh, set when the program has RegExp or Symbol.split — src/emit_c.rs group_inits;
    //  a plain object with no RegExp/Symbol.split falls through to ToString below)
    TsnV r; if (__builtin_expect(tsn2_rxh.proto_call(t, s, sepv, true, TSN2_ARG(1), &r), 0)) return r;   // (not a RegExp as made)
    if (tsn2_isregexp(sepv)) return tsn2_rxh.split(tsn2_sv(s), sepv, TSN2_ARG(1));
  }
  uint32_t lim = TSN2_ARG(1) == TSN2_UNDEF ? 0xFFFFFFFFu : tsn2_touint32(tsn2_tonum(TSN2_ARG(1)));
  if (tsn2_pend) return TSN2_UNDEF;
  // Separator coercion can run user code or throw even when the limit is zero.
  TsnStr2 *sep = sepv == TSN2_UNDEF ? NULL : tsn2_tostr_s(sepv);
  if (tsn2_pend) return TSN2_UNDEF;
  TsnV r = tsn2_new_arr(0, NULL);
  if (lim == 0) return r;
  if (!sep) { tsn2_arr_push1(r, tsn2_sv(s)); return r; }
  sep = tsn2_flat(sep);
  if (!sep->len) {
    for (uint32_t i = 0; i < s->len && tsn2_arr(r)->len < lim; i++) tsn2_arr_push1(r, tsn2_str_at(s, i));
    return r;
  }
  if (!s->len) { tsn2_arr_push1(r, tsn2_sv(s)); return r; }
  uint32_t p = 0;
  // a concatenation of two strings nobody has read (buf += chunk, then buf.split("\n")) with a one-unit separator: each half is
  // searched and cut where it is (parts of the chunk are substrings of it, nothing is flattened); the part across the two halves
  // is the concatenation of its two parts (head: the left half after its last separator)
  TsnStr2 *L, *R = NULL, *head = NULL;
  if (sep->len == 1 && tsn2_unread_cat(s) && !tsn2_unread_cat(L = tsn2_ropep(s)[0]) && !tsn2_unread_cat(R = tsn2_ropep(s)[1])) s = L;
  else R = NULL;
  for (;;) {
    int64_t q = tsn2_str_find(s, sep, p);
    if (q < 0 && R) { head = tsn2_str_part(s, p, s->len); s = R; R = NULL; p = 0; continue; }
    TsnStr2 *part = tsn2_str_part(s, p, q < 0 ? s->len : (uint32_t)q);
    if (head) { part = tsn2_str_cat(head, part); head = NULL; }
    tsn2_arr_push1(r, tsn2_sv(part));
    if (q < 0 || tsn2_arr(r)->len >= lim) return r;
    p = (uint32_t)q + sep->len;
  }
}
// GetSubstitution for a string pattern (no captures): $$, $&, $`, $'; other $ sequences stay literal
TSN2_FN void tsn2_subst(TsnSB2 *b, TsnStr2 *s, uint32_t pos, TsnStr2 *matched, TsnStr2 *rep) {
  rep = tsn2_flat(rep);
  for (uint32_t i = 0; i < rep->len; i++) {
    uint16_t c = tsn2_cu(rep, i);
    if (c == '$' && i + 1 < rep->len) {
      uint16_t d = tsn2_cu(rep, i + 1);
      if (d == '$') { tsn2_sb_unit(b, '$'); i++; continue; }
      if (d == '&') { tsn2_sb_str(b, matched); i++; continue; }
      if (d == '`') { tsn2_sb_str(b, tsn2_str_sub(s, 0, pos)); i++; continue; }
      if (d == '\'') { uint32_t e = pos + matched->len; tsn2_sb_str(b, tsn2_str_sub(s, e < s->len ? e : s->len, s->len)); i++; continue; }
    }
    tsn2_sb_unit(b, c);
  }
}
TSN2_FN TsnV tsn2_replace(TsnV t, int argc, const TsnV *argv, bool all) {
  TsnStr2 *s = tsn2_this_str(t, all ? "replaceAll" : "replace"); if (!s) return TSN2_UNDEF; TsnV pv = TSN2_ARG(0), rv = TSN2_ARG(1);
  if (tsn2_rxh.replace && tsn2_isregexp(pv)) return tsn2_rxh.replace(tsn2_sv(s), pv, rv, all);
  if (tsn2_isobj(pv)) return tsn2_unsup("String.prototype.replace with an object pattern (RegExp / Symbol.replace)");
  TsnStr2 *pat = tsn2_flat(tsn2_tostr_s(pv));
  bool fn = tsn2_isfn(rv);
  TsnStr2 *rep = fn ? NULL : tsn2_tostr_s(rv);
  // positions first (the replacer runs after all matches are found, as in the spec for replaceAll)
  uint32_t np = 0, cap = 4; uint32_t *pos = (uint32_t *)malloc(sizeof(uint32_t) * cap);
  int64_t q = tsn2_str_find(s, pat, 0);
  while (q >= 0) {
    if (np == cap) { cap *= 2; pos = (uint32_t *)realloc(pos, sizeof(uint32_t) * cap); }
    pos[np++] = (uint32_t)q;
    if (!all) break;
    uint32_t adv = pat->len ? pat->len : 1;
    if ((uint64_t)q + adv > s->len) break;
    q = tsn2_str_find(s, pat, (uint32_t)q + adv);
  }
  if (!np) { free(pos); return tsn2_sv(s); }
  TsnSB2 b = {0}; uint32_t end = 0;
  for (uint32_t i = 0; i < np; i++) {
    tsn2_sb_str(&b, tsn2_str_sub(s, end, pos[i]));
    if (fn) { TsnV args[3] = { tsn2_sv(pat), tsn2_num(pos[i]), tsn2_sv(s) }; tsn2_sb_str(&b, tsn2_tostr_s(tsn2_call(rv, TSN2_UNDEF, 3, args))); }
    else tsn2_subst(&b, s, pos[i], pat, rep);
    end = pos[i] + pat->len;
  }
  tsn2_sb_str(&b, tsn2_str_sub(s, end, s->len));
  free(pos);
  return tsn2_sv(tsn2_sb_done(&b));
}
#ifdef TSN2_HAVE_REGEX
// match / matchAll / search: a non-RegExp argument becomes new RegExp(arg) (matchAll: with "g")
TSN2_FN TsnV tsn2_to_regexp(TsnV v, const char *flags) {
  if (tsn2_isregexp(v)) return v;
  TsnV rc = tsn2_getk(tsn2_ov(tsn2_global), tsn2_iname("RegExp"));
  TsnV args[2] = { v == TSN2_UNDEF && !flags ? TSN2_UNDEF : v, flags ? tsn2_cs(flags) : TSN2_UNDEF };
  return tsn2_construct(rc, 2, args, rc, tsn2_iname("RegExp"));
}
TSN2_NATIVE(tsn2_strp_match) { TSN2_UNUSED; TsnStr2 *s = tsn2_this_str(t, "match"); if (!s) return TSN2_UNDEF; TsnV re = tsn2_to_regexp(TSN2_ARG(0), NULL); if (tsn2_pend) return TSN2_UNDEF; return tsn2_regexp_str_match(tsn2_sv(s), re); }
TSN2_NATIVE(tsn2_strp_matchall) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_str(t, "matchAll"); if (!s) return TSN2_UNDEF;
  TsnV re = TSN2_ARG(0);
  if (tsn2_isobj(re)) { TsnV r; if (__builtin_expect(tsn2_re_proto_call(t, s, re, false, TSN2_UNDEF, &r), 0)) return r; }   // (not a RegExp as made)
  if (!tsn2_isregexp(re)) { re = tsn2_to_regexp(re, "g"); if (tsn2_pend) return TSN2_UNDEF; }
  return tsn2_regexp_str_matchall(tsn2_sv(s), re);
}
TSN2_NATIVE(tsn2_strp_search) { TSN2_UNUSED; TsnStr2 *s = tsn2_this_str(t, "search"); if (!s) return TSN2_UNDEF; TsnV re = tsn2_to_regexp(TSN2_ARG(0), NULL); if (tsn2_pend) return TSN2_UNDEF; return tsn2_regexp_str_search(tsn2_sv(s), re); }
#endif
TSN2_NATIVE(tsn2_strp_replace) { TSN2_UNUSED; return tsn2_replace(t, argc, argv, false); }
TSN2_NATIVE(tsn2_strp_replaceall) { TSN2_UNUSED; return tsn2_replace(t, argc, argv, true); }
// String.prototype.localeCompare: ICU's root collation (Node's default "en-US", strength tertiary, punctuation not
// ignored) for ASCII strings. Primary weights below (0 = completely ignorable control characters); the strings are
// compared by their primary weights first, then by case (lowercase before uppercase). ASCII has no contractions or
// expansions in the root collation, and no secondary (accent) differences. Other characters and other locales / options
// are refused: their order needs the CLDR tables (Intl).
static const uint8_t tsn2_coll_prim[128] = {
  0,0,0,0,0,0,0,0,0, 1,2,3,4,5, 0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
  /* ' ' */ 6, /* ! */ 12, /* " */ 16, /* # */ 28, /* $ */ 38, /* % */ 29, /* & */ 27, /* ' */ 15, /* ( */ 17, /* ) */ 18,
  /* * */ 24, /* + */ 32, /* , */ 9, /* - */ 8, /* . */ 14, /* / */ 25,
  39,40,41,42,43,44,45,46,47,48,
  /* : */ 11, /* ; */ 10, /* < */ 33, /* = */ 34, /* > */ 35, /* ? */ 13, /* @ */ 23,
  49,50,51,52,53,54,55,56,57,58,59,60,61,62,63,64,65,66,67,68,69,70,71,72,73,74,
  /* [ */ 19, /* \ */ 26, /* ] */ 20, /* ^ */ 31, /* _ */ 7, /* ` */ 30,
  49,50,51,52,53,54,55,56,57,58,59,60,61,62,63,64,65,66,67,68,69,70,71,72,73,74,
  /* { */ 21, /* | */ 36, /* } */ 22, /* ~ */ 37, 0
};
TSN2_FN bool tsn2_coll_locale_ok(TsnV l) {
  if (l == TSN2_UNDEF) return true;
  if (!tsn2_isstr(l)) return false;
  TsnStr2 *s = tsn2_flat(tsn2_s(l));
  if (s->len < 2 || tsn2_cu(s, 0) != 'e' || tsn2_cu(s, 1) != 'n') return false;
  return s->len == 2 || tsn2_cu(s, 2) == '-';
}
// level 0: primary weights, level 1: case; -1 / 0 / 1, or 2 if a string has a non-ASCII unit
TSN2_FN int tsn2_coll_level(TsnStr2 *a, TsnStr2 *b, int level) {
  uint32_t i = 0, j = 0;
  for (;;) {
    int x = -1, y = -1;
    while (i < a->len) { uint16_t c = tsn2_cu(a, i++); if (c >= 128) return 2; if (tsn2_coll_prim[c]) { x = level ? (c >= 'A' && c <= 'Z') : tsn2_coll_prim[c]; break; } }
    while (j < b->len) { uint16_t c = tsn2_cu(b, j++); if (c >= 128) return 2; if (tsn2_coll_prim[c]) { y = level ? (c >= 'A' && c <= 'Z') : tsn2_coll_prim[c]; break; } }
    if (x != y) return x < y ? -1 : 1;
    if (x < 0) return 0;
  }
}
TSN2_NATIVE(tsn2_strp_localecompare) {
  TSN2_UNUSED; TsnStr2 *a = tsn2_this_str(t, "localeCompare"); if (!a) return TSN2_UNDEF;
  TsnStr2 *b = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0))); if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_coll_locale_ok(TSN2_ARG(1)) || TSN2_ARG(2) != TSN2_UNDEF) { tsn2_unsup("String.prototype.localeCompare with locales other than English or with options (Intl collation)"); return TSN2_UNDEF; }
  int r = tsn2_coll_level(a, b, 0);
  if (r == 0) r = tsn2_coll_level(a, b, 1);
  if (r == 2) { tsn2_unsup("String.prototype.localeCompare of non-ASCII strings (Intl collation)"); return TSN2_UNDEF; }
  return tsn2_num(r);
}

// the case-mapping group (src/emit_c.rs group_inits): the methods that need the Unicode case tables
TSN2_FN TSN2_RCOLD void tsn2_case_grp(void) {
  TsnObj2 *p = tsn2_string_proto;
  (tsn2_defn)(p, "toUpperCase", tsn2_strp_toupper); (tsn2_defn)(p, "toLowerCase", tsn2_strp_tolower);
  (tsn2_defn)(p, "toLocaleUpperCase", tsn2_strp_tolocaleupper); (tsn2_defn)(p, "toLocaleLowerCase", tsn2_strp_tolocalelower);
}
TSN2_FN TsnObj2 *tsn2_string_ctor_init(void) {
  TsnObj2 *p = tsn2_string_proto;
#define TSN2_DEFS(nm, fn) tsn2_defn(p, nm, fn)
  TSN2_DEFS("toString", tsn2_strp_tostring); TSN2_DEFS("valueOf", tsn2_strp_valueof);
  TSN2_DEFS("slice", tsn2_strp_slice); TSN2_DEFS("substring", tsn2_strp_substring); TSN2_DEFS("substr", tsn2_strp_substr);
  TSN2_DEFS("indexOf", tsn2_strp_indexof); TSN2_DEFS("lastIndexOf", tsn2_strp_lastindexof); TSN2_DEFS("includes", tsn2_strp_includes);
  TSN2_DEFS("startsWith", tsn2_strp_startswith); TSN2_DEFS("endsWith", tsn2_strp_endswith);
  TSN2_DEFS("charAt", tsn2_strp_charat); TSN2_DEFS("charCodeAt", tsn2_strp_charcodeat); TSN2_DEFS("codePointAt", tsn2_strp_codepointat); TSN2_DEFS("at", tsn2_strp_at);
  TSN2_DEFS("concat", tsn2_strp_concat); TSN2_DEFS("trim", tsn2_strp_trim); TSN2_DEFS("trimStart", tsn2_strp_trimstart); TSN2_DEFS("trimEnd", tsn2_strp_trimend);
  // Annex B: trimLeft / trimRight are the trimStart / trimEnd function objects themselves (same identity and name)
  tsn2_defv(p, "trimLeft", tsn2_getk(tsn2_ov(p), tsn2_iname("trimStart")), TSN2_A_NOENUM);
  tsn2_defv(p, "trimRight", tsn2_getk(tsn2_ov(p), tsn2_iname("trimEnd")), TSN2_A_NOENUM);
  TSN2_DEFS("repeat", tsn2_strp_repeat); TSN2_DEFS("padStart", tsn2_strp_padstart); TSN2_DEFS("padEnd", tsn2_strp_padend);
  if (tsn2_grp_case) tsn2_grp_case();   // toUpperCase / toLowerCase / toLocaleUpperCase / toLocaleLowerCase
  TSN2_DEFS("split", tsn2_strp_split); TSN2_DEFS("replace", tsn2_strp_replace); TSN2_DEFS("replaceAll", tsn2_strp_replaceall);
  TSN2_DEFS("localeCompare", tsn2_strp_localecompare);
  if (tsn2_grp_regexp) tsn2_grp_regexp(0);   // match / matchAll / search
#undef TSN2_DEFS
  TsnV c = tsn2_native_ctor("String", tsn2_str_call, tsn2_wrapper_ctor);
  tsn2_defn(tsn2_o(c), "fromCharCode", tsn2_str_fromcharcode);
  tsn2_defn(tsn2_o(c), "fromCodePoint", tsn2_str_fromcodepoint);
  tsn2_defv(tsn2_o(c), "prototype", tsn2_ov(p), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(p, "constructor", c, TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "String", c, TSN2_A_NOENUM);
  return tsn2_o(c);
}
#endif
