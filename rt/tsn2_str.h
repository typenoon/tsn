// tsn2_str.h — v2 strings (docs/design-v2-ir.md §8.2): V8-style dual encoding, ropes, interned property names.
// Included by tsn2.h before anything else that touches strings.
//
// A string is a sequence of UTF-16 code units. Flat strings store them either one byte per unit (Latin-1: every unit
// <= 0xFF) or two bytes per unit. Invariant: a flat two-byte string has at least one unit > 0xFF, so equal contents
// always have the same encoding (equality and hashing never compare across encodings).
// Concatenation of longer strings makes a rope (left, right). Sparse reads can visit leaves. Flattening it once
// points the node at its flat copy. Property names are interned: one flat string per content, so key equality is pointer equality.
#ifndef TSN2_STR_H
#define TSN2_STR_H

#define TSN2_S1 0     // flat, one byte per unit
#define TSN2_S2 1     // flat, two bytes per unit
#define TSN2_SROPE 2  // rope: b holds TsnStr2 *l, *r; r == NULL means l is the flattened string
// A long substring (of a two-byte string: when it has a unit > 0xFF itself) is a rope node too (pad == TSN2_SLICE): l == r == the flat string it is a part of,
// pad2 the offset there. Single units, searches and parts of it are read there (tsn2_flat_at); what reads a flat string copies
// it first (tsn2_flat).
#define TSN2_SLICE 1
#ifndef TSN2_SLICE_MIN
#define TSN2_SLICE_MIN 16    // units: a shorter one is copied at once (from 16 units on the 32-byte node is smaller than a copy; V8 takes 13)
#endif
#define TSN2_CATPART_MIN 512 // a part of a concatenation nobody has read: of its halves when it is at least this long

typedef struct TsnStr2 {
  uint32_t len;       // UTF-16 code units
  uint8_t kind;       // TSN2_S1 / TSN2_S2 / TSN2_SROPE
  uint8_t interned;   // 1: this is the interned string of its contents
  uint8_t wide;       // rope: some unit > 0xFF (flat: same as kind == TSN2_S2)
  uint8_t pad;
  uint32_t hash;      // 0: not computed yet
  uint32_t pad2;      // a substring node's offset, or an unflattened concatenation's sparse read count
  char b[];           // S1: len bytes + NUL; S2: len uint16_t; ROPE: two pointers
} TsnStr2;

static inline uint8_t *tsn2_s1p(TsnStr2 *s) { return (uint8_t *)s->b; }
static inline uint16_t *tsn2_s2p(TsnStr2 *s) { return (uint16_t *)(void *)s->b; }
static inline TsnStr2 **tsn2_ropep(TsnStr2 *s) { return (TsnStr2 **)(void *)s->b; }
#include "tsn2_simd.h"   // wide scans (UTF-8 length, search), AVX2 chosen at run time

TSN2_FN void tsn2_flush(void);   // tsn2.h: the stdout buffer
TSN2_FN void tsn2_oom(void) { fputs("tsn: out of memory\n", stderr); exit(134); }
TSN2_FN void tsn2_fatal(const char *msg) { tsn2_flush(); fprintf(stderr, "%s\n", msg); exit(1); }
// An operation v2 does not implement yet, never a wrong result:
//  tsn2_unsup: a built-in the program called: a catchable Error with the code ERR_TSN_UNSUPPORTED is pending (returns
//    undefined), and nothing on stderr — a caught refusal stays silent; TSN_TRACE_UNSUPPORTED=1 (or
//    TSN_V2_UNSUPPORTED_STACK=1) has the first time each one is met print a line, to find what a library probes (tsn2_exc.h);
//  tsn2_unsupported: where the runtime cannot go on to the caller's exception check: stop loudly.
TSN2_FN TsnV tsn2_unsup(const char *what);
// TSN_V2_UNSUPPORTED_STACK=1: a refusal also prints the JavaScript stack where it happened (tsn2_err.h sets the hook)
TSN2_VAR void (*tsn2_unsupported_hook)(void) TSN2_I(= NULL);
TSN2_FN void tsn2_unsupported(const char *what) { tsn2_flush(); fprintf(stderr, "v2: %s not supported yet\n", what); if (tsn2_unsupported_hook) tsn2_unsupported_hook(); exit(70); }

TSN2_FN TsnStr2 *tsn2_salloc1(size_t n) {
  if (n > (1u << 29) - 24) tsn2_fatal("RangeError: Invalid string length");
  // the caller writes the n units (a flat string's bytes are never traced): only the header and the last word are cleared
  size_t sz = sizeof(TsnStr2) + n + 1;
  TsnStr2 *s = (TsnStr2 *)tsn2_alloc_noinit(TSN2_GK_STR, sz);
  memset(s, 0, sizeof(TsnStr2)); ((uint64_t *)(void *)s)[(sz - 1) >> 3] = 0;
  s->len = (uint32_t)n; s->kind = TSN2_S1;
  return s;
}
TSN2_FN TsnStr2 *tsn2_salloc2(size_t n) {
  if (n > (1u << 29) - 24) tsn2_fatal("RangeError: Invalid string length");
  size_t sz = sizeof(TsnStr2) + 2 * n + 2;
  TsnStr2 *s = (TsnStr2 *)tsn2_alloc_noinit(TSN2_GK_STR, sz);
  memset(s, 0, sizeof(TsnStr2)); ((uint64_t *)(void *)s)[(sz - 1) >> 3] = 0;
  s->len = (uint32_t)n; s->kind = TSN2_S2; s->wide = 1;
  return s;
}
// kept for older call sites: a one-byte string of n units
TSN2_FN TsnStr2 *tsn2_salloc(size_t n) { return tsn2_salloc1(n); }

#ifndef TSN2_CAT_CPY
#define TSN2_CAT_CPY 1
#endif
static inline __attribute__((always_inline)) void tsn2_cat_cpy(char *d, const char *s, uint32_t n) {
#if TSN2_CAT_CPY
  if (n <= 16) {
    if (n >= 8) { uint64_t a, b; memcpy(&a, s, 8); memcpy(&b, s + n - 8, 8); memcpy(d, &a, 8); memcpy(d + n - 8, &b, 8); return; }
    if (n >= 4) { uint32_t a, b; memcpy(&a, s, 4); memcpy(&b, s + n - 4, 4); memcpy(d, &a, 4); memcpy(d + n - 4, &b, 4); return; }
    if (n) { char a = s[0], b = s[n >> 1], c = s[n - 1]; d[0] = a; d[n >> 1] = b; d[n - 1] = c; }
    return;
  }
  if (n <= 32) { uint64_t a[2], b[2]; memcpy(a, s, 16); memcpy(b, s + n - 16, 16); memcpy(d, a, 16); memcpy(d + n - 16, b, 16); return; }
#endif
  memcpy(d, s, n);
}

TSN2_FN TsnStr2 *tsn2_str1(const char *p, size_t n) {
  TsnStr2 *s = tsn2_salloc1(n);
  if (n <= 32) tsn2_cat_cpy(s->b, p, (uint32_t)n); else memcpy(s->b, p, n);
  return s;
}
TSN2_FN TsnStr2 *tsn2_cstr1(const char *p) { return tsn2_str1(p, strlen(p)); }
// From UTF-16 units: one-byte when every unit fits (the encoding invariant).
// the first i >= from with u[i] > 0xFF, or n (4 units at a time)
static inline size_t tsn2_narrow_run(const uint16_t *u, size_t i, size_t n) {
  for (uint64_t w; i + 4 <= n; i += 4) { memcpy(&w, u + i, 8); if (w & 0xFF00FF00FF00FF00ull) break; }
  while (i < n && u[i] <= 0xFF) i++;
  return i;
}
TSN2_FN TsnStr2 *tsn2_str16(const uint16_t *u, size_t n) {
  size_t i = tsn2_narrow_run(u, 0, n);
  if (i == n) { TsnStr2 *s = tsn2_salloc1(n); for (size_t j = 0; j < n; j++) s->b[j] = (char)u[j]; return s; }
  TsnStr2 *s = tsn2_salloc2(n); memcpy(tsn2_s2p(s), u, 2 * n); return s;
}
static inline size_t tsn2_ascii_run(const uint8_t *p, size_t i, size_t n) {
  for (uint64_t w; i + 8 <= n; i += 8) { memcpy(&w, p + i, 8); if (w & 0x8080808080808080ull) break; }
  while (i < n && p[i] < 0x80) i++;
  return i;
}
// From UTF-8 (WTF-8: surrogates encoded on their own as 3 bytes are kept as single units). Invalid bytes become U+FFFD.
TSN2_FN TsnStr2 *tsn2_str_utf8(const char *p, size_t n) {
  uint16_t sb[256];
  const uint8_t *q = (const uint8_t *)p;
  // Large ASCII inputs can go straight to a one-byte string, without a temporary UTF-16 buffer.
  size_t k = n > 256 ? tsn2_ascii_run(q, 0, n) : 0;
  if (k && k == n) return tsn2_str1(p, n);
  uint16_t *u = n <= 256 ? sb : (uint16_t *)malloc(2 * n + 2);
  for (size_t j = 0; j < k; j++) u[j] = q[j];
  for (size_t i = k; i < n;) {
    uint32_t c = q[i], cp; int len;
    if (c < 0x80) { cp = c; len = 1; }
    else if ((c & 0xE0) == 0xC0 && i + 1 < n) { cp = ((c & 0x1F) << 6) | (q[i + 1] & 0x3F); len = 2; }
    else if ((c & 0xF0) == 0xE0 && i + 2 < n) { cp = ((c & 0x0F) << 12) | ((q[i + 1] & 0x3F) << 6) | (q[i + 2] & 0x3F); len = 3; }
    else if ((c & 0xF8) == 0xF0 && i + 3 < n) { cp = ((c & 0x07) << 18) | ((q[i + 1] & 0x3F) << 12) | ((q[i + 2] & 0x3F) << 6) | (q[i + 3] & 0x3F); len = 4; }
    else { cp = 0xFFFD; len = 1; }
    if (cp >= 0x10000) { cp -= 0x10000; u[k++] = (uint16_t)(0xD800 + (cp >> 10)); u[k++] = (uint16_t)(0xDC00 + (cp & 0x3FF)); }
    else u[k++] = (uint16_t)cp;
    i += (size_t)len;
  }
  TsnStr2 *s = tsn2_str16(u, k);
  if (u != sb) free(u);
  return s;
}

// ---- flattening ----
TSN2_FN TsnStr2 *tsn2_flatten(TsnStr2 *s);
static inline TsnStr2 *tsn2_flat(TsnStr2 *s) {
  if (s->kind != TSN2_SROPE) return s;
  if (!tsn2_ropep(s)[1]) return tsn2_ropep(s)[0];
  return tsn2_flatten(s);
}
// the flat string that holds the units of s, the first one at *off (a substring node is not copied)
static inline TsnStr2 *tsn2_flat_at(TsnStr2 *s, uint32_t *off) {
  *off = 0;
  if (__builtin_expect(s->kind != TSN2_SROPE, 1)) return s;
  if (!tsn2_ropep(s)[1]) return tsn2_ropep(s)[0];
  if (s->pad == TSN2_SLICE) { *off = s->pad2; return tsn2_ropep(s)[0]; }
  return tsn2_flatten(s);
}
// s itself when it is a substring node (for what reads strings through tsn2_flat_at), else flat
static inline TsnStr2 *tsn2_flat_or_part(TsnStr2 *s) { return s->kind == TSN2_SROPE && s->pad == TSN2_SLICE && tsn2_ropep(s)[1] ? s : tsn2_flat(s); }
// Copy the units of s into dst (one- or two-byte), filling from the end: left-deep ropes (a loop of `s += x`) keep the
// explicit stack short.
TSN2_FN void tsn2_str_write(TsnStr2 *s, void *dst, bool wide) {
  TsnStr2 *st0[64], **st = st0; size_t cap = 64, sp = 0;
  size_t end = s->len; st[sp++] = s;
  while (sp) {
    TsnStr2 *x = st[--sp];
    if (x->kind == TSN2_SROPE) {
      TsnStr2 *l = tsn2_ropep(x)[0], *r = tsn2_ropep(x)[1];
      if (!r) { st[sp++] = l; continue; }
      if (x->pad == TSN2_SLICE) {
        end -= x->len;
        if (wide) {
          uint16_t *d = (uint16_t *)dst + end;
          if (l->kind == TSN2_S2) memcpy(d, tsn2_s2p(l) + x->pad2, 2 * (size_t)x->len);
          else for (uint32_t i = 0; i < x->len; i++) d[i] = tsn2_s1p(l)[x->pad2 + i];
        }
        else tsn2_cat_cpy((char *)dst + end, l->b + x->pad2, x->len);
        continue;
      }
      if (sp + 2 > cap) {
        cap *= 2; TsnStr2 **n = (TsnStr2 **)malloc(sizeof(TsnStr2 *) * cap); if (!n) tsn2_oom();
        memcpy(n, st, sizeof(TsnStr2 *) * sp); if (st != st0) free(st);
        st = n;
      }
      st[sp++] = l; st[sp++] = r;
      continue;
    }
    end -= x->len;
    if (wide) {
      uint16_t *d = (uint16_t *)dst + end;
      if (x->kind == TSN2_S2) memcpy(d, tsn2_s2p(x), 2 * (size_t)x->len);
      else for (uint32_t i = 0; i < x->len; i++) d[i] = tsn2_s1p(x)[i];
    } else tsn2_cat_cpy((char *)dst + end, x->b, x->len);
  }
  if (st != st0) free(st);
}
TSN2_FN TsnStr2 *tsn2_flatten(TsnStr2 *s) {
  TsnStr2 *f = s->wide ? tsn2_salloc2(s->len) : tsn2_salloc1(s->len);
  tsn2_str_write(s, f->b, s->wide);
  tsn2_ropep(s)[0] = f; tsn2_ropep(s)[1] = NULL; tsn2_wb(&tsn2_ropep(s)[0]);
  return f;
}
static inline bool tsn2_str_wide(TsnStr2 *s) { return s->kind == TSN2_SROPE ? s->wide : s->kind == TSN2_S2; }
// code unit i of a flat string
static inline uint16_t tsn2_cu(TsnStr2 *f, uint32_t i) { return f->kind == TSN2_S1 ? tsn2_s1p(f)[i] : tsn2_s2p(f)[i]; }
// code unit i of any string
static inline uint16_t tsn2_cua(TsnStr2 *s, uint32_t i) { uint32_t o; TsnStr2 *f = tsn2_flat_at(s, &o); return tsn2_cu(f, o + i); }

// ---- concatenation (ropes for longer results; append buffers for a series of short appends) ----
// An append buffer is a flat one-byte string (pad == TSN2_SBUF) whose first pad2 units are in use; its len is the capacity. The
// strings made by appending to it are substring nodes at offset 0. Appending to the newest of them (len == pad2) writes the new
// units into the room after pad2, which no existing string covers, so a loop of `s += x` copies each unit once instead of building
// a rope of one node per step. The buffer itself becomes visible as a whole string only once it is full (a substring node of all
// of it), and then nothing writes into it any more.
#define TSN2_SBUF 5   // (pad of a flat string: 2 is a private name, 3 and 4 symbols: tsn2_obj.h, tsn2_sym.h)
#define TSN2_APP_MAX 1024   // units: a longer part makes a rope
TSN2_FN TsnStr2 *tsn2_str_app(TsnStr2 *a, TsnStr2 *b, size_t n) {
  if (a->kind != TSN2_SROPE || !tsn2_ropep(a)[1] || b->len > TSN2_APP_MAX) return NULL;
  TsnStr2 *f = tsn2_ropep(a)[0];
  bool tip = a->pad == TSN2_SLICE && !a->pad2 && f->pad == TSN2_SBUF && f->pad2 == a->len;
  // otherwise a buffer starts at the second short append in a row (a is a concatenation nobody has read, its right part short)
  if (!tip && (a->pad == TSN2_SLICE || tsn2_ropep(a)[1]->len > TSN2_APP_MAX)) return NULL;
  uint32_t o; TsnStr2 *fb = tsn2_flat_at(b, &o);   // (b is short: a rope is flattened)
  if (!tip || n > f->len) {
    size_t cap = n + (n >> 1) + 16;   // (at most twice the newest string: tsn2_sl_seen does not copy it out)
    if (cap > (1u << 29) - 24) cap = (1u << 29) - 24;
    TsnStr2 *g = tsn2_salloc1(cap);
    if (tip) memcpy(g->b, f->b, a->len); else tsn2_str_write(a, g->b, false);
    g->pad = TSN2_SBUF; f = g;
  }
  memcpy(f->b + a->len, fb->b + o, b->len);
  f->pad2 = (uint32_t)n;
  TsnStr2 *r = (TsnStr2 *)tsn2_alloc_noinit(TSN2_GK_STR, sizeof(TsnStr2) + 2 * sizeof(TsnStr2 *));
  memset(r, 0, sizeof(TsnStr2));
  r->len = (uint32_t)n; r->kind = TSN2_SROPE; r->pad = TSN2_SLICE;
  tsn2_ropep(r)[0] = tsn2_ropep(r)[1] = f;
  return r;
}
TSN2_FN TsnStr2 *tsn2_str_cat(TsnStr2 *a, TsnStr2 *b) {
  if (!a->len) return b;
  if (!b->len) return a;
  size_t n = (size_t)a->len + b->len;
  bool wide = tsn2_str_wide(a) || tsn2_str_wide(b);
  if (n < 13) {
    uint32_t i0, j0; TsnStr2 *fa = tsn2_flat_at(a, &i0), *fb = tsn2_flat_at(b, &j0);
    if (!wide) { TsnStr2 *s = tsn2_salloc1(n); tsn2_cat_cpy(s->b, fa->b + i0, a->len); tsn2_cat_cpy(s->b + a->len, fb->b + j0, b->len); return s; }
    TsnStr2 *s = tsn2_salloc2(n); uint16_t *d = tsn2_s2p(s);
    for (uint32_t i = 0; i < a->len; i++) d[i] = tsn2_cu(fa, i0 + i);
    for (uint32_t i = 0; i < b->len; i++) d[a->len + i] = tsn2_cu(fb, j0 + i);
    return s;
  }
  if (n > (1u << 29) - 24) tsn2_fatal("RangeError: Invalid string length");
  if (!wide) { TsnStr2 *x = tsn2_str_app(a, b, n); if (x) return x; }
  TsnStr2 *r = (TsnStr2 *)tsn2_alloc_noinit(TSN2_GK_STR, sizeof(TsnStr2) + 2 * sizeof(TsnStr2 *));
  memset(r, 0, sizeof(TsnStr2));
  r->len = (uint32_t)n; r->kind = TSN2_SROPE; r->wide = wide;
  tsn2_ropep(r)[0] = a; tsn2_ropep(r)[1] = b;
  return r;
}

// ---- comparison and hashing (code units) ----
static inline __attribute__((always_inline)) uint32_t tsn2_hash_s1(const uint8_t *u, uint32_t n) {
  uint32_t h = 2166136261u;
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
  while (n >= 4) {
    uint32_t w; memcpy(&w, u, 4); u += 4; n -= 4;
    h = (h ^ (w & 0xFFu)) * 16777619u;
    h = (h ^ ((w >> 8) & 0xFFu)) * 16777619u;
    h = (h ^ ((w >> 16) & 0xFFu)) * 16777619u;
    h = (h ^ (w >> 24)) * 16777619u;
  }
  if (n & 2) {
    uint16_t w; memcpy(&w, u, 2); u += 2;
    h = (h ^ (w & 0xFFu)) * 16777619u;
    h = (h ^ (w >> 8)) * 16777619u;
  }
  if (n & 1) h = (h ^ *u) * 16777619u;
#else
  for (uint32_t i = 0; i < n; i++) { h ^= u[i]; h *= 16777619u; }
#endif
  return h ? h : 1u;
}
static inline __attribute__((always_inline)) uint32_t tsn2_hash_s2(const uint16_t *u, uint32_t n) {
  uint32_t h = 2166136261u;
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
  while (n >= 4) {
    uint64_t w; memcpy(&w, u, 8); u += 4; n -= 4;
    h = (h ^ (uint32_t)(w & 0xFFFFu)) * 16777619u;
    h = (h ^ (uint32_t)((w >> 16) & 0xFFFFu)) * 16777619u;
    h = (h ^ (uint32_t)((w >> 32) & 0xFFFFu)) * 16777619u;
    h = (h ^ (uint32_t)(w >> 48)) * 16777619u;
  }
  if (n & 2) {
    uint32_t w; memcpy(&w, u, 4); u += 2;
    h = (h ^ (w & 0xFFFFu)) * 16777619u;
    h = (h ^ (w >> 16)) * 16777619u;
  }
  if (n & 1) h = (h ^ *u) * 16777619u;
#else
  for (uint32_t i = 0; i < n; i++) { h ^= u[i]; h *= 16777619u; }
#endif
  return h ? h : 1u;
}
TSN2_FN uint32_t tsn2_str_hash(TsnStr2 *s) {
  if (s->hash) return s->hash;
  uint32_t o = 0, n = s->len;
  TsnStr2 *f = __builtin_expect(s->kind != TSN2_SROPE, 1) ? s : tsn2_flat_at(s, &o);
  uint32_t h = __builtin_expect(f->kind == TSN2_S1, 1) ? tsn2_hash_s1(tsn2_s1p(f) + o, n) : tsn2_hash_s2(tsn2_s2p(f) + o, n);
  s->hash = h; if (f != s && f->len == n) f->hash = h;
  return h;
}
static inline bool tsn2_mem_eq(const char *a, const char *b, size_t n) {
  if (n <= 16) {
    if (n >= 8) { uint64_t x0, x1, y0, y1; memcpy(&x0, a, 8); memcpy(&x1, a + n - 8, 8); memcpy(&y0, b, 8); memcpy(&y1, b + n - 8, 8); return ((x0 ^ y0) | (x1 ^ y1)) == 0; }
    if (n >= 4) { uint32_t x0, x1, y0, y1; memcpy(&x0, a, 4); memcpy(&x1, a + n - 4, 4); memcpy(&y0, b, 4); memcpy(&y1, b + n - 4, 4); return ((x0 ^ y0) | (x1 ^ y1)) == 0; }
    return !n || (((uint8_t)a[0] ^ (uint8_t)b[0]) | ((uint8_t)a[n >> 1] ^ (uint8_t)b[n >> 1]) | ((uint8_t)a[n - 1] ^ (uint8_t)b[n - 1])) == 0;
  }
  return !memcmp(a, b, n);
}
TSN2_FN bool tsn2_str_eq(TsnStr2 *a, TsnStr2 *b) {
  if (a == b) return true;
  if (a->len != b->len) return false;
  if (a->interned && b->interned) return false;
  if (a->hash && b->hash && a->hash != b->hash) return false;
  if (__builtin_expect(a->kind <= TSN2_S2 && b->kind <= TSN2_S2, 1)) {
    if (a->kind != b->kind) return false;
    return tsn2_mem_eq(a->b, b->b, a->kind == TSN2_S2 ? 2 * (size_t)a->len : (size_t)a->len);
  }
  uint32_t i, j; TsnStr2 *x = tsn2_flat_at(a, &i), *y = tsn2_flat_at(b, &j);
  if (x->kind != y->kind) return false;   // (a substring node has its whole string's encoding: tsn2_str_part)
  size_t w = x->kind == TSN2_S2 ? 2 : 1;
  return tsn2_mem_eq(x->b + w * i, y->b + w * j, (size_t)a->len * w);
}
// <0, 0, >0 by code units (IsLessThan on strings)
TSN2_FN int tsn2_str_cmp(TsnStr2 *a, TsnStr2 *b) {
  uint32_t i0, j0; TsnStr2 *x = tsn2_flat_at(a, &i0), *y = tsn2_flat_at(b, &j0);
  uint32_t n = a->len < b->len ? a->len : b->len;
  if (x->kind == TSN2_S1 && y->kind == TSN2_S1) {
    int c = memcmp(x->b + i0, y->b + j0, n);
    if (c) return c;
  } else {
    for (uint32_t i = 0; i < n; i++) { int d = (int)tsn2_cu(x, i0 + i) - (int)tsn2_cu(y, j0 + i); if (d) return d; }
  }
  return a->len < b->len ? -1 : a->len > b->len ? 1 : 0;
}
// equal to an ASCII C string?
TSN2_FN bool tsn2_str_is(TsnStr2 *s, const char *lit) {
  size_t n = strlen(lit);
  if (s->len != n) return false;
  uint32_t o; TsnStr2 *f = tsn2_flat_at(s, &o);
  if (f->kind != TSN2_S1) return false;
  return !memcmp(f->b + o, lit, n);
}

// ---- substrings ----
// Short one-byte substrings (2..15 units, shorter than TSN2_SLICE_MIN): direct-mapped weak cache outside .bss (malloc'd,
// swept by tsn2_intern_sweep on every minor and major collection so dead slices are never retained). Repeated lexer / parser
// slices (tag and attribute names, tokens) share one immutable flat string with its cached hash and interning state.
// -DTSN2_SUBCACHE=0: off.
#ifndef TSN2_SUBCACHE
#define TSN2_SUBCACHE 512
#endif
typedef struct { uint64_t w0, w1; TsnStr2 *s; uint32_t len, pad; } TsnSubC2;
typedef struct { TsnSubC2 *tab; int32_t credit; uint32_t skip; } TsnSubCState2;
TSN2_VAR TsnSubCState2 tsn2_subc TSN2_I(= { NULL, 256, 0 });
#if TSN2_SUBCACHE
TSN2_FN __attribute__((noinline, cold)) TsnSubC2 *tsn2_subc_init(void) {
  TsnSubC2 *t = (TsnSubC2 *)calloc(TSN2_SUBCACHE, sizeof(TsnSubC2));
  if (!t) tsn2_oom();
  return tsn2_subc.tab = t;
}
TSN2_FN __attribute__((noinline)) TsnStr2 *tsn2_str1_sub_miss(const char *p, uint32_t n, TsnSubC2 *e, uint64_t w0, uint64_t w1);
#endif
static inline __attribute__((always_inline)) TsnStr2 *tsn2_str1_sub(const char *p, uint32_t n) {
#if TSN2_SUBCACHE
  if (n >= 2 && n <= 15) {
    if (__builtin_expect(tsn2_subc.credit <= 0, 0)) {
      if (__builtin_expect(tsn2_subc.skip != 0, 1)) { tsn2_subc.skip--; return tsn2_str1(p, n); }
      tsn2_subc.credit = 192;
    }
    TsnSubC2 *tab = tsn2_subc.tab;
    if (__builtin_expect(!tab, 0)) tab = tsn2_subc_init();
    uint64_t w0, w1;
    if (n >= 8) { memcpy(&w0, p, 8); memcpy(&w1, p + n - 8, 8); }
    else if (n >= 4) { uint32_t a0, a1; memcpy(&a0, p, 4); memcpy(&a1, p + n - 4, 4); w0 = a0; w1 = a1; }
    else { uint16_t a0; memcpy(&a0, p, 2); w0 = a0; w1 = (uint8_t)p[n - 1]; }
    uint32_t idx = (uint32_t)((((w0 ^ ((uint64_t)n << 56)) * 0x9e3779b97f4a7c15ull) ^ (w1 * 0xbf58476d1ce4e5b9ull)) >> (64 - __builtin_ctz(TSN2_SUBCACHE))) & (TSN2_SUBCACHE - 1);
    TsnSubC2 *e = &tab[idx];
    if (__builtin_expect(e->s && e->len == n && ((e->w0 ^ w0) | (e->w1 ^ w1)) == 0, 1)) {
      if (__builtin_expect(tsn2_subc.credit < 512, 0)) tsn2_subc.credit += 3;
      return e->s;
    }
    return tsn2_str1_sub_miss(p, n, e, w0, w1);
  }
#endif
  return tsn2_str1(p, n);
}
TSN2_FN TsnStr2 *tsn2_str_unit(uint16_t u);
TSN2_FN TsnStr2 *tsn2_str_empty(void);
TSN2_FN TsnStr2 *tsn2_str_sub(TsnStr2 *s, uint32_t a, uint32_t b) {
  if (a >= b) return tsn2_str_empty();
  uint32_t n = b - a;
  if (__builtin_expect(s->kind == TSN2_S1, 1)) {
    if (n == 1) return tsn2_str_unit((uint8_t)s->b[a]);
    if (a == 0 && b == s->len) return s;
    return tsn2_str1_sub(s->b + a, n);
  }
  if (n == 1) return tsn2_str_unit(tsn2_cua(s, a));
  uint32_t o;
  if (a || b != s->len) { s = tsn2_flat_at(s, &o); a += o; b += o; }
  TsnStr2 *f = tsn2_flat(s);
  if (a == 0 && b == f->len) return f;
  if (f->kind == TSN2_S1) return tsn2_str1_sub(f->b + a, b - a);
  return tsn2_str16(tsn2_s2p(f) + a, b - a);
}
// the same as a string that need not be flat
static inline bool tsn2_unread_cat(const TsnStr2 *s) { return s->kind == TSN2_SROPE && s->pad != TSN2_SLICE && ((TsnStr2 *const *)(const void *)s->b)[1]; }
TSN2_FN TsnStr2 *tsn2_str_part(TsnStr2 *s, uint32_t a, uint32_t b);
// a part (0 <= a < b <= its length) of a long concatenation that nothing has read yet: a part of one half, or the concatenation of
// a part of each (text.slice(0, i) + x + text.slice(j), again and again, copies no text). After a few steps (*left) what is
// met is copied as any other.
TSN2_FN TsnStr2 *tsn2_str_part_cat(TsnStr2 *s, uint32_t a, uint32_t b, int *left) {
  while (tsn2_unread_cat(s) && s->len >= TSN2_CATPART_MIN && --*left >= 0) {
    TsnStr2 *l = tsn2_ropep(s)[0];
    uint32_t n = l->len;
    if (b <= n) s = l;
    else {
      TsnStr2 *r = tsn2_ropep(s)[1];
      if (a < n) {
        if (a == 0 && b == s->len) return s;
        TsnStr2 *x = tsn2_str_part_cat(l, a, n, left);
        return tsn2_str_cat(x, tsn2_str_part_cat(r, 0, b - n, left));
      }
      s = r; a -= n; b -= n;
    }
  }
  return tsn2_unread_cat(s) && s->len >= TSN2_CATPART_MIN ? tsn2_str_part(tsn2_flat(s), a, b) : tsn2_str_part(s, a, b);
}
TSN2_FN TsnStr2 *tsn2_str_part(TsnStr2 *s, uint32_t a, uint32_t b) {
  if (a < b && s->len >= TSN2_CATPART_MIN && tsn2_unread_cat(s)) { int left = 16; return tsn2_str_part_cat(s, a, b, &left); }
  if (b < a || b - a < TSN2_SLICE_MIN) return tsn2_str_sub(s, a, b);
  if (a == 0 && b == s->len) return s;
  uint32_t o; TsnStr2 *f = tsn2_flat_at(s, &o);   // (a part of a part)
  a += o; b += o;
  bool wide = false;
  if (f->kind == TSN2_S2) {
    // a flat two-byte string remembers where its last unit > 0xFF is (pad2 = that position + 1): a part that reaches past it
    // is two-byte or not without a look at its units (src = src.substring(n), again and again, scanned the rest every time)
    const uint16_t *u = tsn2_s2p(f);
    uint32_t j = f->pad2;
    if (!j) { j = f->len; while (j && u[j - 1] <= 0xFF) j--; if (!f->interned) f->pad2 = j; }   // (interned ones may be read-only constants)
    uint32_t lw = j - 1;
    if (b <= lw) wide = tsn2_narrow_run(u, a, b) < b;
    else wide = lw >= a;
    if (!wide) return tsn2_str_sub(f, a, b);
  }
  TsnStr2 *r = (TsnStr2 *)tsn2_alloc(TSN2_GK_STR, sizeof(TsnStr2) + 2 * sizeof(TsnStr2 *));
  r->len = b - a; r->kind = TSN2_SROPE; r->wide = wide; r->pad = TSN2_SLICE; r->pad2 = a;
  tsn2_ropep(r)[0] = tsn2_ropep(r)[1] = f;
  return r;
}

// ---- substring nodes that live on: copied out of their string ----
// A substring node keeps its whole string alive. One that survives a collection (it was traced: young and marked, or met by a
// major collection) and is less than half of that string is copied after the collection (tsn2_flatten: the node then holds its
// own flat copy), so a short part kept for long (a token in a syntax tree) does not hold a long text; one that dies young never
// was copied. The list is a root while it is worked off (the copies allocate; a collection may run then).
TSN2_VAR TsnStr2 **tsn2_slv; TSN2_VAR uint32_t tsn2_sln, tsn2_slc; TSN2_VAR bool tsn2_sl_busy, tsn2_sl_traced;
TSN2_VAR uint64_t tsn2_sl_copied;   // (statistics: units copied out)
static void tsn2_visit_p(void **s);
TSN2_FN void tsn2_sl_trace(void *d) { (void)d; for (uint32_t i = 0; i < tsn2_sln; i++) tsn2_visit_p((void **)(void *)&tsn2_slv[i]); }
// the collector met substring node r
TSN2_FN void tsn2_sl_seen(TsnStr2 *r) {
  if (tsn2_sl_busy || r->len * 2 >= tsn2_ropep(r)[0]->len) return;   // (while the list is worked off: met again later)
  if (tsn2_sln == tsn2_slc) { tsn2_slc = tsn2_slc ? tsn2_slc * 2 : 256; tsn2_slv = (TsnStr2 **)realloc(tsn2_slv, sizeof *tsn2_slv * tsn2_slc); if (!tsn2_slv) tsn2_oom(); }
  tsn2_slv[tsn2_sln++] = r;
}
// after a collection (tsn2_gc_collect)
TSN2_FN void tsn2_sl_detach(void) {
  if (!tsn2_sln || tsn2_sl_busy) return;
  if (!tsn2_sl_traced) { tsn2_sl_traced = true; tsn2_gc_tracer(tsn2_sl_trace, NULL); }
  tsn2_sl_busy = true;
  while (tsn2_sln) {
    TsnStr2 *r = tsn2_slv[tsn2_sln - 1];
    if (r->kind == TSN2_SROPE && tsn2_ropep(r)[1]) { tsn2_sl_copied += r->len; tsn2_flatten(r); }
    tsn2_sln--;
  }
  tsn2_sl_busy = false;
}

// ---- interning ----
// The table is weak (tsn2_intern_sweep, called by the collector after marking): an interned string nothing else
// references is dropped with its entry. Property names stay alive through the hidden classes that use them.
TSN2_VAR TsnStr2 **tsn2_itab; TSN2_VAR uint32_t tsn2_icap; TSN2_VAR uint32_t tsn2_in;
// The program's string constants are static interned strings in read-only data, with a static table built by the
// compiler (src/emit_c_consts.rs; same hash, linear probing): looked up first, so a constant's content always
// interns to the constant itself. Programs without one (runtime tests) have neither symbol.
// (TSN2_STAB32: a program at fixed addresses has 4 bytes a slot; their low 3 bits are the top 3 of the hash: most strings that are
// not the one are told apart without reading them)
// (tsn2_stab_tag: a byte a slot, bits 21..28 of the hash: a probe reads the string only when its tag matches, so the
// startup's interning of the runtime's names reads only the constants that are those names: REPORT-v2pi §41)
extern const uint32_t tsn2_stab_mask TSN2_WEAK_REF;
extern const uint8_t tsn2_stab_tag[] TSN2_WEAK_REF;
#ifdef TSN2_STAB32
extern const uint32_t tsn2_stab32[] TSN2_WEAK_REF;
#else
extern const TsnStr2 *const tsn2_stab[] TSN2_WEAK_REF;
#endif
TSN2_FN TsnStr2 *tsn2_stab_find(TsnStr2 *f, uint32_t h) {
  if (!&tsn2_stab_mask) return NULL;
  uint32_t m = tsn2_stab_mask; const uint8_t *tg = tsn2_stab_tag; uint8_t t = (uint8_t)(h >> 21);
#ifdef TSN2_STAB32
  for (uint32_t j = h & m, e; (e = tsn2_stab32[j]); j = (j + 1) & m) {
    if ((e & 7) != h >> 29 || (tg && tg[j] != t)) continue;
    TsnStr2 *s = (TsnStr2 *)(uintptr_t)(e & ~7u);
    if (s->hash == h && tsn2_str_eq(s, f)) return s;
  }
#else
  for (uint32_t j = h & m; tsn2_stab[j]; j = (j + 1) & m)
    if ((!tg || tg[j] == t) && tsn2_stab[j]->hash == h && tsn2_str_eq((TsnStr2 *)tsn2_stab[j], f)) return (TsnStr2 *)tsn2_stab[j];
#endif
  return NULL;
}
#if TSN2_SUBCACHE
// On a subcache miss, check if the slice matches an already-interned static constant or runtime interned string
// (read-only: never inserts into tsn2_itab). Returning the interned singleton avoids heap allocation and turns
// downstream ===, Map/Set lookups, hasOwn, and o[k] = v into pointer-equality hits.
TSN2_FN __attribute__((noinline)) TsnStr2 *tsn2_str1_sub_miss(const char *p, uint32_t n, TsnSubC2 *e, uint64_t w0, uint64_t w1) {
  uint32_t h = tsn2_hash_s1((const uint8_t *)p, n);
  TsnStr2 *r = NULL;
  if (&tsn2_stab_mask) {
    uint32_t m = tsn2_stab_mask; const uint8_t *tg = tsn2_stab_tag; uint8_t t = (uint8_t)(h >> 21);
#ifdef TSN2_STAB32
    for (uint32_t j = h & m, x; (x = tsn2_stab32[j]); j = (j + 1) & m) {
      if ((x & 7) != h >> 29 || (tg && tg[j] != t)) continue;
      TsnStr2 *s = (TsnStr2 *)(uintptr_t)(x & ~7u);
      if (s->hash == h && s->len == n && s->kind == TSN2_S1 && tsn2_mem_eq(s->b, p, n)) { r = s; break; }
    }
#else
    for (uint32_t j = h & m; tsn2_stab[j]; j = (j + 1) & m) {
      if (tg && tg[j] != t) continue;
      TsnStr2 *s = (TsnStr2 *)tsn2_stab[j];
      if (s->hash == h && s->len == n && s->kind == TSN2_S1 && tsn2_mem_eq(s->b, p, n)) { r = s; break; }
    }
#endif
  }
  if (!r && tsn2_icap) {
    uint32_t m = tsn2_icap - 1;
    for (uint32_t j = h & m; tsn2_itab[j]; j = (j + 1) & m) {
      TsnStr2 *s = tsn2_itab[j];
      if (s->hash == h && s->len == n && s->kind == TSN2_S1 && tsn2_mem_eq(s->b, p, n)) { r = s; break; }
    }
  }
  if (!r) {
    r = tsn2_str1(p, n);
    r->hash = h;
  }
  e->w0 = w0; e->w1 = w1; e->len = n; e->s = r;
  if ((tsn2_subc.credit -= 2) <= 0) tsn2_subc.skip = 2048;
  return r;
}
#endif
// A fresh string used as a key again (smol-toml's peekTable: `k = key[i]`, then hasOwn(t, k), m[k], m[k] = …, t[k]) whose
// contents were interned before (by another string) finds its interned string each time through both tables. Remembered
// by the fresh string's address (TSN2_ICACHE slots, direct-mapped) until the next collection: the heap does not move and
// strings do not change, so an address is that string until a collection frees it (tsn2_intern_sweep empties the cache).
// malloc'd, so the conservative scan of .bss does not keep the strings it holds (REPORT-v2mega: the number-string cache).
// -DTSN2_ICACHE=0: off.
#ifndef TSN2_ICACHE
#define TSN2_ICACHE 64
#endif
TSN2_VAR TsnStr2 **tsn2_icache;   // [2 * TSN2_ICACHE]: fresh string, its interned string
static inline __attribute__((always_inline)) TsnStr2 *tsn2_intern_cached(TsnStr2 *s) {
  if (__builtin_expect(s->interned != 0, 1)) return s;
#if TSN2_ICACHE
  TsnStr2 **ic = tsn2_icache;
  uint32_t ci = 2 * (((uint32_t)((uintptr_t)s >> 4)) & (TSN2_ICACHE - 1));
  if (ic && ic[ci] == s) return ic[ci + 1];
#endif
  return NULL;
}
TSN2_FN TsnStr2 *tsn2_intern_str0(TsnStr2 *s);
TSN2_FN TsnStr2 *tsn2_intern_str(TsnStr2 *s) {
  TSN2_ACCN(1);
  if (s->interned) return s;
#if TSN2_ICACHE
  uint32_t ci = 2 * (((uint32_t)((uintptr_t)s >> 4)) & (TSN2_ICACHE - 1));
  if (tsn2_icache && tsn2_icache[ci] == s) return tsn2_icache[ci + 1];
  TsnStr2 *r = tsn2_intern_str0(s);
  if (r != s) {
    if (!tsn2_icache && !(tsn2_icache = (TsnStr2 **)calloc(2 * TSN2_ICACHE, sizeof(TsnStr2 *)))) tsn2_oom();
    tsn2_icache[ci] = s; tsn2_icache[ci + 1] = r;
  }
  return r;
#else
  return tsn2_intern_str0(s);
#endif
}
TSN2_FN TsnStr2 *tsn2_intern_str0(TsnStr2 *s) {
  if (s->kind == TSN2_SROPE && s->pad == TSN2_SLICE && tsn2_ropep(s)[1]) {   // a substring node: found without a copy, else copied
    uint32_t h = tsn2_str_hash(s);
    { TsnStr2 *c = tsn2_stab_find(s, h); if (c) return c; }
    if (tsn2_icap) for (uint32_t j = h & (tsn2_icap - 1); tsn2_itab[j]; j = (j + 1) & (tsn2_icap - 1)) if (tsn2_str_eq(tsn2_itab[j], s)) return tsn2_itab[j];
  }
  TsnStr2 *f = tsn2_flat(s);
  if (f->interned) return f;
  uint32_t h = tsn2_str_hash(f);
  { TsnStr2 *c = tsn2_stab_find(f, h); if (c) return c; }
  if (tsn2_in * 2 >= tsn2_icap) {
    uint32_t nc = tsn2_icap ? tsn2_icap * 2 : 256; TsnStr2 **nt = (TsnStr2 **)calloc(nc, sizeof *nt);
    for (uint32_t i = 0; i < tsn2_icap; i++) if (tsn2_itab[i]) {
      uint32_t j = tsn2_str_hash(tsn2_itab[i]) & (nc - 1);
      while (nt[j]) j = (j + 1) & (nc - 1);
      nt[j] = tsn2_itab[i];
    }
    free(tsn2_itab); tsn2_itab = nt; tsn2_icap = nc;
  }
  uint32_t j = h & (tsn2_icap - 1);
  while (tsn2_itab[j]) {
    TsnStr2 *e = tsn2_itab[j];
    if (e->hash == h && tsn2_str_eq(e, f)) return e;
    j = (j + 1) & (tsn2_icap - 1);
  }
  if (tsn2_gc_isnursery(f)) {
    size_t bytes = sizeof(TsnStr2) + (f->kind == TSN2_S2 ? 2 * (size_t)f->len + 2 : (size_t)f->len + 1);
    TsnStr2 *o = (TsnStr2 *)tsn2_alloc_old(TSN2_GK_STR, bytes, false);
    memcpy(o, f, bytes);
    f = o;
  }
  f->interned = 1;   // strings are immutable: the flat string itself becomes the interned one (always in non-moving old space)
  tsn2_itab[j] = f; tsn2_in++;
  return f;
}
// Interned from Latin-1 bytes / UTF-16 units (compiler constants) or a C string (runtime names, typeof results): these
// are permanent. A new one is malloc'd outside the GC heap; one already interned on the heap (a runtime string used as a
// key first) is pinned: interned = 2, kept by a root list. Runtime code may store permanent strings anywhere without a
// barrier, as before strings were collected.
TSN2_VAR TsnStr2 **tsn2_pinned; TSN2_VAR uint32_t tsn2_npinned; TSN2_VAR uint32_t tsn2_cpinned;
static void tsn2_visit_p(void **s);
TSN2_FN void tsn2_pinned_trace(void *d) { (void)d; for (uint32_t i = 0; i < tsn2_npinned; i++) tsn2_visit_p((void **)(void *)&tsn2_pinned[i]); }
TSN2_FN TsnStr2 *tsn2_intern_perm(TsnStr2 *s) {   // s: a fresh flat heap string
  uint32_t h = tsn2_str_hash(s);
#ifdef TSN2_INTERN_LOG   // tools/pi/v2-startnames.sh: the names a start interns (rt/tsn2_startnames.txt)
  if (s->kind == TSN2_S1) fprintf(stderr, "__INTERN__%.*s\n", (int)s->len, s->b);
#endif
  { TsnStr2 *c = tsn2_stab_find(s, h); if (c) return c; }
  if (tsn2_icap) {
    for (uint32_t j = h & (tsn2_icap - 1); tsn2_itab[j]; j = (j + 1) & (tsn2_icap - 1)) {
      TsnStr2 *f = tsn2_itab[j];
      if (!tsn2_str_eq(f, s)) continue;
      if (f->interned == 1 && (tsn2_gc_isold(f) || tsn2_gc_isnursery(f))) {
        f->interned = 2;
        if (tsn2_npinned == tsn2_cpinned) {
          if (!tsn2_cpinned) tsn2_gc_tracer(tsn2_pinned_trace, NULL);
          tsn2_cpinned = tsn2_cpinned ? tsn2_cpinned * 2 : 64;
          tsn2_pinned = (TsnStr2 **)realloc(tsn2_pinned, sizeof(TsnStr2 *) * tsn2_cpinned);
          if (!tsn2_pinned) tsn2_oom();
        }
        tsn2_pinned[tsn2_npinned++] = f;
      }
      return f;
    }
  }
  size_t bytes = sizeof(TsnStr2) + (s->kind == TSN2_S2 ? 2 * (size_t)s->len + 2 : (size_t)s->len + 1);
  TsnStr2 *m = (TsnStr2 *)malloc(bytes);
  if (!m) tsn2_oom();
  memcpy(m, s, bytes);
  return tsn2_intern_str(m);   // not found: inserted (m->interned = 1, outside the heap: never collected)
}
TSN2_FN TsnStr2 *tsn2_intern(const char *p, size_t n) { return tsn2_intern_perm(tsn2_str1(p, n)); }
TSN2_FN TsnStr2 *tsn2_intern16(const uint16_t *u, size_t n) { return tsn2_intern_perm(tsn2_str16(u, n)); }
// the interned string of a C string. The runtime's own names come here again and again: remembered by address, the text
// compared (a buffer may hold another text the next time). Interned for good, so a remembered one stays.
typedef struct { const char *p; TsnStr2 *s; } TsnIName2;
TSN2_VAR TsnIName2 *tsn2_inames;
TSN2_FN TsnStr2 *tsn2_iname(const char *p) {
  if (!tsn2_inames) { tsn2_inames = (TsnIName2 *)calloc(512, sizeof *tsn2_inames); if (!tsn2_inames) tsn2_oom(); }
  TsnIName2 *e = &tsn2_inames[((uintptr_t)p ^ (uintptr_t)p >> 9) & 511];
  if (e->p == p && strncmp(p, e->s->b, e->s->len) == 0 && !p[e->s->len]) return e->s;
  TsnStr2 *s = tsn2_intern(p, strlen(p));
  if (s->kind == TSN2_S1) { e->p = p; e->s = s; }
  return s;
}

// after marking (alive: does the collector keep this string): drop the entries of dead strings, rehashing the rest
TSN2_FN void tsn2_intern_sweep(bool (*alive)(const void *)) {
  uint32_t dead = 0;
  if (tsn2_icache) memset(tsn2_icache, 0, 2 * TSN2_ICACHE * sizeof(TsnStr2 *));   // fresh strings may be freed now
#if TSN2_SUBCACHE
  if (tsn2_subc.tab) for (uint32_t i = 0; i < TSN2_SUBCACHE; i++) if (tsn2_subc.tab[i].s) {
    if (!alive(tsn2_subc.tab[i].s)) tsn2_subc.tab[i].s = NULL;
    else tsn2_subc.tab[i].s = (TsnStr2 *)tsn2_gc_fwd_of(tsn2_subc.tab[i].s);
  }
#endif
  for (uint32_t i = 0; i < tsn2_icap; i++) if (tsn2_itab[i] && !alive(tsn2_itab[i])) { tsn2_itab[i] = NULL; dead++; }
  if (!dead) return;
  tsn2_in -= dead;
  // rebuild (linear probing cannot just leave holes); hashes are cached in the strings
  TsnStr2 **nt = (TsnStr2 **)calloc(tsn2_icap, sizeof *nt);
  if (!nt) tsn2_oom();
  for (uint32_t i = 0; i < tsn2_icap; i++) if (tsn2_itab[i]) {
    uint32_t j = tsn2_itab[i]->hash & (tsn2_icap - 1);
    while (nt[j]) j = (j + 1) & (tsn2_icap - 1);
    nt[j] = tsn2_itab[i];
  }
  free(tsn2_itab); tsn2_itab = nt;
}
TSN2_VAR TsnStr2 *tsn2_empty_s;
TSN2_FN TsnStr2 *tsn2_str_empty(void) { return tsn2_empty_s ? tsn2_empty_s : (tsn2_empty_s = tsn2_intern("", 0)); }
TSN2_VAR TsnStr2 *tsn2_unit_cache[256];
TSN2_FN TsnStr2 *tsn2_str_unit(uint16_t u) {
  if (u < 256) {
    if (!tsn2_unit_cache[u]) { char c = (char)u; tsn2_unit_cache[u] = tsn2_intern(&c, 1); }
    return tsn2_unit_cache[u];
  }
  return tsn2_str16(&u, 1);
}
TSN2_VAR TsnStr2 *tsn2_int100_cache[90];
TSN2_FN TsnStr2 *tsn2_str_int2(uint32_t u) {
  TsnStr2 *s = tsn2_int100_cache[u - 10];
  if (__builtin_expect(!s, 0)) {
    char c[2] = { (char)('0' + u / 10), (char)('0' + u % 10) };
    tsn2_int100_cache[u - 10] = s = tsn2_intern(c, 2);
  }
  return s;
}

// ---- UTF-8 output (lone surrogates become U+FFFD, like Node writing to a stream) ----
typedef struct { char *p; size_t n, cap; } TsnBuf2;
TSN2_FN void tsn2_bput(TsnBuf2 *b, const char *p, size_t n) {
  if (b->n + n > b->cap) { b->cap = (b->n + n) * 2 + 64; b->p = (char *)realloc(b->p, b->cap); if (!b->p) tsn2_oom(); }
  memcpy(b->p + b->n, p, n); b->n += n;
}
TSN2_FN void tsn2_bputs(TsnBuf2 *b, const char *s) { tsn2_bput(b, s, strlen(s)); }
TSN2_FN size_t tsn2_encode_utf8(TsnStr2 *s, uint8_t *out, size_t cap, uint32_t *read);   // (tsn2_bytes.h: the one UTF-8 encoder)
TSN2_FN void tsn2_str_utf8out(TsnBuf2 *b, TsnStr2 *s) {
  size_t n = tsn2_encode_utf8(s, NULL, (size_t)-1, NULL);
  if (!n) return;
  if (b->n + n > b->cap) { b->cap = (b->n + n) * 2 + 64; b->p = (char *)realloc(b->p, b->cap); if (!b->p) tsn2_oom(); }
  b->n += tsn2_encode_utf8(s, (uint8_t *)b->p + b->n, n, NULL);
}
// a NUL-terminated UTF-8 copy (error messages); caller frees
TSN2_FN char *tsn2_str_cstr(TsnStr2 *s) { TsnBuf2 b = {0}; tsn2_str_utf8out(&b, s); tsn2_bput(&b, "", 1); return b.p; }

// ---- string builder (one byte per unit until a unit above 0xFF arrives) ----
typedef struct { uint16_t *u; size_t n, cap; bool wide; } TsnSB2;   // u: the buffer (bytes while !wide); cap: in units
static inline uint8_t *tsn2_sb_b(const TsnSB2 *b) { return (uint8_t *)(void *)b->u; }
static inline uint16_t tsn2_sb_at(const TsnSB2 *b, size_t i) { return b->wide ? b->u[i] : tsn2_sb_b(b)[i]; }
static inline void tsn2_sb_grow(TsnSB2 *b, size_t extra) {
  if (b->n + extra > b->cap) { b->cap = (b->n + extra) * 2 + 32; b->u = (uint16_t *)realloc(b->u, b->wide ? 2 * b->cap : b->cap); if (!b->u) tsn2_oom(); }
}
TSN2_FN __attribute__((noinline)) void tsn2_sb_widen(TsnSB2 *b) {
  if (b->wide) return;
  if (!b->cap) b->cap = 32;
  uint16_t *u = (uint16_t *)malloc(2 * b->cap); if (!u) tsn2_oom();
  for (size_t i = 0; i < b->n; i++) u[i] = tsn2_sb_b(b)[i];
  free(b->u); b->u = u; b->wide = true;
}
static inline void tsn2_sb_unit(TsnSB2 *b, uint16_t c) {
  tsn2_sb_grow(b, 1);
  if (c > 0xFF) tsn2_sb_widen(b);
  if (b->wide) b->u[b->n++] = c; else tsn2_sb_b(b)[b->n++] = (uint8_t)c;
}
// an ASCII unit (JSON punctuation): inline, the room checked once
static inline __attribute__((always_inline)) void tsn2_sb_ch(TsnSB2 *b, char c) {
  if (__builtin_expect(b->n >= b->cap, 0)) tsn2_sb_grow(b, 1);
  if (b->wide) b->u[b->n++] = (uint8_t)c; else tsn2_sb_b(b)[b->n++] = (uint8_t)c;
}
TSN2_FN void tsn2_sb_ascii(TsnSB2 *b, const char *p, size_t n) {
  tsn2_sb_grow(b, n);
  if (!b->wide) { if (n) memcpy(tsn2_sb_b(b) + b->n, p, n); b->n += n; return; }
  for (size_t i = 0; i < n; i++) b->u[b->n++] = (uint8_t)p[i];
}
TSN2_FN void tsn2_sb_cs(TsnSB2 *b, const char *p) { tsn2_sb_ascii(b, p, strlen(p)); }
TSN2_FN void tsn2_sb_units(TsnSB2 *b, const uint16_t *u, size_t n) {
  tsn2_sb_widen(b); tsn2_sb_grow(b, n); if (n) memcpy(b->u + b->n, u, 2 * n); b->n += n;
}
// append UTF-16 units: as bytes while the builder and they are one-byte
TSN2_FN void tsn2_sb_u16(TsnSB2 *b, const uint16_t *u, size_t n) {
  if (b->wide || tsn2_narrow_run(u, 0, n) < n) { tsn2_sb_units(b, u, n); return; }
  tsn2_sb_grow(b, n); uint8_t *d = tsn2_sb_b(b) + b->n;
  for (size_t i = 0; i < n; i++) d[i] = (uint8_t)u[i];
  b->n += n;
}
TSN2_FN void tsn2_sb_str(TsnSB2 *b, TsnStr2 *s) {
  TsnStr2 *f = tsn2_flat(s);
  if (f->kind == TSN2_S1) tsn2_sb_ascii(b, (const char *)tsn2_s1p(f), f->len);
  else tsn2_sb_units(b, tsn2_s2p(f), f->len);
}
// append units at..at+n of another builder
TSN2_FN void tsn2_sb_part(TsnSB2 *b, const TsnSB2 *x, size_t at, size_t n) {
  if (!n) return;
  if (x->wide) tsn2_sb_units(b, x->u + at, n); else tsn2_sb_ascii(b, (const char *)tsn2_sb_b(x) + at, n);
}
TSN2_FN TsnStr2 *tsn2_sb_done(TsnSB2 *b) {
  TsnStr2 *s = b->wide ? tsn2_str16(b->u, b->n) : tsn2_str1(b->u ? (const char *)b->u : "", b->n);
  free(b->u); b->u = NULL; b->n = b->cap = 0; b->wide = false; return s;
}
#endif
