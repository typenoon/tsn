// tsn2_syn.h — runtime primitives of destructuring, spread, iteration, for-in and delete (MIR Op::Prim,
// src/hir_pattern.rs). Included by tsn2_obj.h after tsn2_class.h.
#ifndef TSN2_SYN_H
#define TSN2_SYN_H

TSN2_FN TsnV tsn2_require_obj_coercible(TsnV v) {
  if (tsn2_nullish(v)) { tsn2_throw_type_r("Cannot destructure '%s' as it is undefined.", v == TSN2_UNDEF ? "undefined" : "null"); return TSN2_UNDEF; }
  return v;
}
TSN2_FN TsnV tsn2_rest_args(int argc, const TsnV *argv, int from) {
  return argc > from ? tsn2_new_arr((uint32_t)(argc - from), argv + from) : tsn2_new_arr(0, NULL);
}
// the same into the entry's stack buffer k (TSN2_STK_DECL(.., 12): 8 elements) when the array is only read (src/lir.rs
// rest_local); more arguments: the heap
TSN2_FN TsnV tsn2_rest_args_stk(int argc, const TsnV *argv, int from, uint64_t *k) {
  // A diagnostic-only prototype write can make iteration expose the
  // receiver. Retain the identity of this array across all later uses.
  if (argc - from > 8 || tsn2_cw_counting) return tsn2_rest_args(argc, argv, from);
  return argc > from ? tsn2_new_arr_stk(k, 8, (uint32_t)(argc - from), argv + from) : tsn2_new_arr_stk(k, 8, 0, NULL);
}

// May collect.
TSN2_FN TsnV tsn2_append(TsnV arr, TsnV v) {
  uint32_t n = ((TsnArr2 *)tsn2_o(arr))->len;
  tsn2_arr_reserve(arr, n + 1);
  tsn2_arr_append((TsnArr2 *)tsn2_o(arr), v);
  return arr;
}

// ---- own keys in property order: array indices, integer-like keys ascending, then the others in insertion order ----
// (enumerable, not private). Returns a malloc'ed array of interned keys.
TSN2_FN int tsn2_cmp_idx(const void *x, const void *y) {
  int64_t a = tsn2_index_key(*(TsnStr2 *const *)x), b = tsn2_index_key(*(TsnStr2 *const *)y);
  return a < b ? -1 : a > b;
}
TSN2_FN TsnStr2 **tsn2_own_enum_keys(TsnObj2 *o, uint32_t *n) {
  if (o->hc->kind == TSN2_K_MODNS) return tsn2_modns_keys(o, n);
  TsnHC2 *h = o->hc;
  uint32_t nel = 0;
  if (h->kind == TSN2_K_ARRAY) { TsnArr2 *a = (TsnArr2 *)o; for (uint32_t i = 0; i < a->len; i++) if (tsn2_arr_get(a, i) != TSN2_HOLE) nel++; }
  int64_t tlen = h->kind == TSN2_K_BYTES ? tsn2_bytes_len(o) : -1; if (tlen > 0) nel = (uint32_t)tlen;   // typed array elements
  TsnStr2 **ks = (TsnStr2 **)malloc(sizeof(TsnStr2 *) * (nel + h->nkeys + 1));
  uint32_t m = 0;
  for (int64_t i = 0; i < tlen; i++) { char b[16]; int l = snprintf(b, sizeof b, "%u", (uint32_t)i); ks[m++] = tsn2_intern(b, (size_t)l); }
  if (h->kind == TSN2_K_ARRAY) {
    TsnArr2 *a = (TsnArr2 *)o;
    char b[16];
    for (uint32_t i = 0; i < a->len; i++) if (tsn2_arr_get(a, i) != TSN2_HOLE) { int l = snprintf(b, sizeof b, "%u", i); ks[m++] = tsn2_intern(b, (size_t)l); }
  }
  uint32_t first_int = m;
  for (uint32_t i = 0; i < h->nkeys; i++) {
    TsnStr2 *k = h->keys[i];
    if ((tsn2_hc_attr(h, i) & TSN2_A_NOENUM) || tsn2_key_private(k) || tsn2_key_symbol(k) || tsn2_index_key(k) < 0) continue;
    ks[m++] = k;
  }
  qsort(ks + first_int, m - first_int, sizeof(TsnStr2 *), tsn2_cmp_idx);
  for (uint32_t i = 0; i < h->nkeys; i++) {
    TsnStr2 *k = h->keys[i];
    if ((tsn2_hc_attr(h, i) & TSN2_A_NOENUM) || tsn2_key_private(k) || tsn2_key_symbol(k) || tsn2_index_key(k) >= 0) continue;
    ks[m++] = k;
  }
  *n = m;
  return ks;
}

// is k one of the keys of the array ex (ToPropertyKey of each)? May collect.
TSN2_FN bool tsn2_excluded(TsnV ex, TsnStr2 *k) {
  if (ex == TSN2_UNDEF) return false;
  for (uint32_t j = 0; j < ((TsnArr2 *)tsn2_o(ex))->len; j++)
    if (tsn2_key(tsn2_arr_get(((TsnArr2 *)tsn2_o(ex)), j)) == k) return true;
  return false;
}
#include "tsn2_copyprops.h"
TSN2_FN TsnV tsn2_reflect_ownkeys(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv);   // tsn2_proxy.h
TSN2_FN int tsn2_own_prop_enum(TsnV v, TsnStr2 *k);
TSN2_FN TsnV tsn2_proxy_enum_own(TsnV v, int kind);
TSN2_FN TsnV tsn2_getproto_of(TsnV v);
// CopyDataProperties(target, source, excluded). May collect.
TSN2_FN TsnV tsn2_copy_data_props(TsnV target, TsnV src, TsnV excluded) {
  if (tsn2_nullish(src)) return target;
  if (tsn2_isstr(src)) {
    for (uint32_t i = 0; i < tsn2_s(src)->len; i++) {  // slice: bytes (UTF-16 code units come with the string lane)
      char b[16]; int l = snprintf(b, sizeof b, "%u", i);
      TsnStr2 *k = tsn2_intern(b, (size_t)l);
      if (!tsn2_excluded(excluded, k)) tsn2_def_own(target, k, tsn2_str_at(tsn2_s(src), i), 0);   // str_at: interned
    }
    return target;
  }
  if (!tsn2_isobj(src)) return target;
  if (tsn2_o(src)->hc->kind == TSN2_K_PROXY) {   // its own keys (ownKeys), each one's descriptor, then the value: all through the handler
    TsnV keys = tsn2_reflect_ownkeys(NULL, TSN2_UNDEF, 1, &src);
    if (tsn2_pend || !tsn2_isarr(keys)) return target;
    for (uint32_t i = 0; i < ((TsnArr2 *)tsn2_o(keys))->len; i++) {
      TsnStr2 *k = tsn2_key(tsn2_arr_get((TsnArr2 *)tsn2_o(keys), i));
      if (tsn2_excluded(excluded, k)) continue;
      int e = tsn2_own_prop_enum(src, k);
      if (tsn2_pend) return target;
      if (e != 2) continue;
      TsnV v = tsn2_pxh.get(tsn2_o(src), k, src);
      if (tsn2_pend) return target;
      tsn2_def_own(target, k, v, 0);
    }
    return target;
  }
  if (tsn2_o(src)->hc->kind == TSN2_K_PLAIN && tsn2_o(src)->hc->nkeys == 0) return target;
  if (tsn2_plain_order(tsn2_o(src))) {
    uint32_t exlen = excluded == TSN2_UNDEF ? 0 : ((TsnArr2 *)tsn2_o(excluded))->len;
    if (exlen == 0) { tsn2_copy_plain_ex(target, src, false, 0); return target; }
    if (exlen <= 8 && tsn2_o(src)->hc->nkeys <= 64) {
      TsnStr2 *exk[8];
      for (uint32_t e = 0; e < exlen; e++) {
        TsnV ev = tsn2_arr_get((TsnArr2 *)tsn2_o(excluded), e);
        exk[e] = (tsn2_isstr(ev) && tsn2_s(ev)->interned) ? tsn2_s(ev) : tsn2_key(ev);
        if (tsn2_pend) return target;
      }
      TsnHC2 *sh = tsn2_o(src)->hc;
      if (tsn2_plain_order(tsn2_o(src)) && sh->nkeys <= 64) {
        uint64_t exmask = 0;
        for (uint32_t e = 0; e < exlen; e++) {
          int j = tsn2_hc_find(sh, exk[e]);
          if (j >= 0) exmask |= 1ull << (uint32_t)j;
        }
        tsn2_copy_plain_ex(target, src, false, exmask);
        return target;
      }
    }
  }
  uint32_t n;
  TsnStr2 **ks = tsn2_own_enum_keys(tsn2_o(src), &n);   // interned keys (malloc'd)
  for (uint32_t i = 0; i < n; i++) {
    if (tsn2_excluded(excluded, ks[i])) continue;
    TsnIC2 ic = {0};
    TsnV v = tsn2_get(src, ks[i], &ic);
    tsn2_def_own(target, ks[i], v, 0);
  }
  free(ks);
  // then the enumerable symbol-keyed properties, in insertion order
  TsnObj2 *so = tsn2_o(src);
  for (uint32_t i = 0; i < so->hc->nkeys; i++) {
    TsnStr2 *k = so->hc->keys[i];
    if (!tsn2_key_symbol(k) || (tsn2_hc_attr(so->hc, i) & TSN2_A_NOENUM)) continue;
    if (tsn2_excluded(excluded, k)) continue;
    TsnIC2 ic = {0};
    TsnV v = tsn2_get(src, k, &ic);
    tsn2_def_own(target, k, v, 0);
    so = tsn2_o(src);
  }
  return target;
}
// `{ ...src, ... }` / `const { a, ...rest } = src` (src/lir_iter.rs `spread_objs`): pre-sizes the target object to
// src's inline key count + slack so post-spread properties stay inline without entering the overflow layout. May collect.
TSN2_FN TsnV tsn2_spread_obj(TsnV src, TsnV excluded) {
  uint32_t cap = 4;
  if (tsn2_isobj(src)) {
    uint32_t n = tsn2_o(src)->hc->nkeys + 4;
    cap = n < 4 ? 4 : n > 32 ? 32 : n;
  }
  TsnV target = tsn2_ov(tsn2_obj_alloc(tsn2_hc_root(cap)));
  return tsn2_copy_data_props(target, src, excluded);
}
TSN2_FN TsnV tsn2_spread_obj0(TsnV src) { return tsn2_spread_obj(src, TSN2_UNDEF); }

// ---- iterator records (GetIterator / IteratorStep / IteratorClose); fast built-in kinds, never JS-visible. Heap objects
// (GK_OBJ, kind TSN2_K_ITERREC: src, keys and cur are traced) ----
#define TSN2_K_ITERREC 9
#define TSN2_IT_ARRAY 0
#define TSN2_IT_STRING 1
TSN2_FN int tsn2_own_prop_enum(TsnV v, TsnStr2 *k);   // tsn2_proxy.h
#define TSN2_IT_KEYS 2  // for-in: a key list over an object (keys deleted before they are reached are skipped)
#define TSN2_IT_COLL 3  // Map / Set / their iterators
#define TSN2_IT_OWNKEYS 5  // for-in over a plain object that inherits no enumerable key: the keys of its class, whose address is `keys`
#define TSN2_IT_GENERIC 4  // Symbol.iterator (tsn2_iter_lib.h): src = the iterator object, keys = its next method
#define TSN2_IT_GEN 7      // plain generator object (tsn2_async.h): skips Symbol.iterator / next / return lookups
TSN2_VAR TsnHC2 *tsn2_gen_hc;
TSN2_FN bool tsn2_gen_step(TsnV g, TsnV *out);
TSN2_FN bool tsn2_gen_close_fast(TsnV g);
TSN2_FN TsnV tsn2_coll_iterable(TsnV v);              // tsn2_coll.h: a Map / Set iterator for v, or undefined
TSN2_FN bool tsn2_colliter_step(TsnV it, TsnV *out);  // tsn2_coll.h
// Cached for-in own enumerable string keys of a non-dictionary plain hidden class (stored in h->rare->enumc).
// Valid while the prototype chain has no enumerable keys (ep == tsn2_proto_epoch, or ~0ULL when hc->proto == NULL).
typedef struct { TsnStr2 *k; uint32_t off, j; } TsnEnumE2;
typedef struct TsnEnumCache2 { const TsnHC2 *hc; uint64_t ep; uint32_t n; TsnEnumE2 e[]; } TsnEnumCache2;
TSN2_FN int tsn2_cmp_enume(const void *x, const void *y) {
  int64_t a = tsn2_index_key(((const TsnEnumE2 *)x)->k), b = tsn2_index_key(((const TsnEnumE2 *)y)->k);
  return a < b ? -1 : a > b;
}
// (every byte is written by tsn2_iter_init: a generator frame keeps a C-frame record's words, src/emit_c_exc.rs)
typedef struct TsnIter2 { TsnHC2 *hc; TsnV src; TsnV keys; uint32_t i; uint8_t kind, done, pad_, stk; TsnV cur; } TsnIter2;
TSN2_VAR TsnHC2 tsn2_iter_hc TSN2_I(= { .kind = TSN2_K_ITERREC });
#define TSN2_IT_STK_KV 2  // stk: 0 heap record, 1 frame record, 2 frame record and frame collection iterator
#define TSN2_IT(v) ((TsnIter2 *)tsn2_o(v))
TSN2_FN TsnV tsn2_iter_init(TsnIter2 *it, TsnV src, uint8_t kind) {
  it->hc = &tsn2_iter_hc; it->src = src; it->keys = TSN2_UNDEF; it->i = 0; it->kind = kind; it->done = 0; it->pad_ = 0; it->stk = 0; it->cur = TSN2_UNDEF;
  return tsn2_ov((TsnObj2 *)it);
}
TSN2_FN TsnV tsn2_iter_new(TsnV src, uint8_t kind) { return tsn2_iter_init((TsnIter2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnIter2)), src, kind); }
TSN2_FN TsnV tsn2_iter_generic(TsnV v);              // tsn2_iter_lib.h
TSN2_FN TsnV tsn2_iter_generic_in(TsnIter2 *at, TsnV v);   // tsn2_iter_lib.h
TSN2_FN bool tsn2_iter_generic_step(TsnV itv);       // tsn2_iter_lib.h
TSN2_FN void tsn2_iter_generic_close(TsnV itv);      // tsn2_iter_lib.h
TSN2_FN TsnV tsn2_get_iterator(TsnV v);              // defined in tsn2_async.h (inlines tsn2_gen_proto_plain)
TSN2_HOT TsnV tsn2_get_iterator_at(TsnIter2 *it, TsnV v);
TSN2_FN TsnV tsn2_get_iterator_lit_at(TsnIter2 *it, TsnV v);
TSN2_FN void tsn2_iter_setcur(TsnV itv, TsnV v) { TsnIter2 *it = TSN2_IT(itv); it->cur = v; if (!it->stk && tsn2_isheapv(v)) tsn2_wb(&it->cur); }
// IteratorStep: may collect (a getter on the prototype for a hole, a new string, HasProperty); the caller re-derives
// the record from its own rooted value
TSN2_FN __attribute__((noinline)) bool tsn2_iter_step_any(TsnV itv);
// the next element of a record over an array, TSN2_HOLE: not that simple
static inline TsnV tsn2_iter_arr(TsnIter2 *it) {
  if (it->kind != TSN2_IT_ARRAY || it->done) return TSN2_HOLE;
  TsnArr2 *a = (TsnArr2 *)tsn2_o(it->src);
  if (it->i >= a->len) return TSN2_HOLE;
  TsnV v = tsn2_arr_get(a, it->i);
  if (v != TSN2_HOLE) it->i++;
  return v;
}
TSN2_HOT bool tsn2_iter_step_c(TsnV itv);            // defined in tsn2_async.h (inlines tsn2_gen_step)
TSN2_FN __attribute__((noinline)) bool tsn2_iter_step_any(TsnV itv) {
  if (TSN2_IT(itv)->done) return false;
  switch (TSN2_IT(itv)->kind) {
  case TSN2_IT_ARRAY: {
    TsnArr2 *a = (TsnArr2 *)tsn2_o(TSN2_IT(itv)->src);
    uint32_t i = TSN2_IT(itv)->i;
    if (i >= a->len) break;
    TsnV v = tsn2_arr_get(a, i);
    if (v == TSN2_HOLE) { char b[16]; int l = snprintf(b, sizeof b, "%u", i); v = tsn2_get_proto(a->hc->proto, tsn2_intern(b, (size_t)l), TSN2_IT(itv)->src); }
    if (tsn2_pend) break; // an inherited getter threw during the step
    tsn2_iter_setcur(itv, v); TSN2_IT(itv)->i = i + 1;
    return true;
  }
  case TSN2_IT_STRING: {  // code points: a surrogate pair is one step, a lone surrogate is one unit
    TsnStr2 *s = tsn2_flat(tsn2_s(TSN2_IT(itv)->src));
    uint32_t i = TSN2_IT(itv)->i;
    if (i >= s->len) break;
    uint16_t c = tsn2_cu(s, i); uint32_t n = 1;
    if (c >= 0xD800 && c <= 0xDBFF && i + 1 < s->len && tsn2_cu(s, i + 1) >= 0xDC00 && tsn2_cu(s, i + 1) <= 0xDFFF) n = 2;
    TsnV cs = tsn2_sv(tsn2_str_sub(s, i, i + n));
    tsn2_iter_setcur(itv, cs); TSN2_IT(itv)->i = i + n;
    return true;
  }
  case TSN2_IT_COLL: {  // a live Map / Set iterator (tsn2_coll.h): entries added during iteration are visited
    TsnV v;
    if (!tsn2_colliter_step(TSN2_IT(itv)->src, &v)) break;
    tsn2_iter_setcur(itv, v);
    return true;
  }
  case TSN2_IT_GEN: {
    TsnV v;
    if (!tsn2_gen_step(TSN2_IT(itv)->src, &v)) break;
    tsn2_iter_setcur(itv, v);
    return true;
  }
  case TSN2_IT_GENERIC:
    if (!tsn2_iter_generic_step(itv)) break;
    return true;
  case TSN2_IT_OWNKEYS: {
    const TsnEnumCache2 *ec = (const TsnEnumCache2 *)(uintptr_t)TSN2_IT(itv)->keys;
    while (TSN2_IT(itv)->i < ec->n) {
      const TsnEnumE2 *ee = &ec->e[TSN2_IT(itv)->i++];
      bool same = tsn2_o(TSN2_IT(itv)->src)->hc == ec->hc;
      if (!same && !tsn2_has(TSN2_IT(itv)->src, tsn2_sv(ee->k))) continue;   // deleted before it is reached
      TSN2_IT(itv)->cur = tsn2_sv(ee->k);   // (interned)
      if (same && ee->j != ~0u) { tsn2_forin_last.k = ee->k; tsn2_forin_last.h = ec->hc; tsn2_forin_last.off = ee->off; tsn2_forin_last.j = ee->j; }
      else tsn2_forin_last.k = NULL;
      return true;
    }
    break;
  }
  case TSN2_IT_KEYS: {
    while (TSN2_IT(itv)->i < ((TsnArr2 *)tsn2_o(TSN2_IT(itv)->keys))->len) {
      TsnV k = tsn2_arr_get(((TsnArr2 *)tsn2_o(TSN2_IT(itv)->keys)), TSN2_IT(itv)->i++);   // interned (never moves)
      // a key deleted before it is reached is not visited
      // (a proxy is asked for the key's descriptor first, as V8 does: a key only its getOwnPropertyDescriptor trap knows is visited)
      if (tsn2_isobj(TSN2_IT(itv)->src) && !(tsn2_o(TSN2_IT(itv)->src)->hc->kind == TSN2_K_PROXY && tsn2_own_prop_enum(TSN2_IT(itv)->src, tsn2_s(k)))
          && !tsn2_has(TSN2_IT(itv)->src, k)) continue;
      tsn2_iter_setcur(itv, k);
      return true;
    }
    break;
  }
  }
  TSN2_IT(itv)->done = 1; TSN2_IT(itv)->cur = TSN2_UNDEF;
  return false;
}
TSN2_HOT TsnV tsn2_iter_step(TsnV it);                 // defined in tsn2_async.h
TSN2_FN TsnV tsn2_forin_step(TsnV itv) {
  TsnIter2 *it = TSN2_IT(itv);
  if (__builtin_expect(it->kind == TSN2_IT_OWNKEYS && !it->done, 1)) {
    const TsnEnumCache2 *ec = (const TsnEnumCache2 *)(uintptr_t)it->keys;
    uint32_t idx = it->i;
    if (__builtin_expect(idx < ec->n, 1)) {
      if (__builtin_expect(tsn2_o(it->src)->hc == ec->hc, 1)) {
        it->i = idx + 1;
        const TsnEnumE2 *ee = &ec->e[idx];
        it->cur = tsn2_sv(ee->k);   // (interned)
        if (__builtin_expect(ee->j != ~0u, 1)) { tsn2_forin_last.k = ee->k; tsn2_forin_last.h = ec->hc; tsn2_forin_last.off = ee->off; tsn2_forin_last.j = ee->j; }
        else tsn2_forin_last.k = NULL;
        return TSN2_TRUE;
      }
      return tsn2_bool(tsn2_iter_step_any(itv));
    }
    it->done = 1; it->cur = TSN2_UNDEF;
    return TSN2_FALSE;
  }
  return tsn2_bool(tsn2_iter_step_any(itv));
}
TSN2_FN TsnV tsn2_iter_value(TsnV it) { return TSN2_IT(it)->cur; }
TSN2_HOT TsnV tsn2_iter_next_or_undef(TsnV it) {
  TsnV v = tsn2_iter_arr(TSN2_IT(it));
  if (__builtin_expect(v != TSN2_HOLE, 1)) return v;
  return tsn2_iter_step_any(it) ? TSN2_IT(it)->cur : TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_iter_rest(TsnV it) {
  TsnV a = TSN2_UNDEF;
  a = tsn2_new_arr(0, NULL);
  while (tsn2_iter_step_c(it)) tsn2_append(a, TSN2_IT(it)->cur);
  if (tsn2_pend) return TSN2_UNDEF;
  return a;
}
// A collection iterator can acquire a return method even inside the loop. Reuse
// only a proven absence, under the same class and prototype epoch as tsn2_getc_find.
TSN2_VAR const TsnHC2 *tsn2_iter_no_return_h;
TSN2_VAR uint64_t tsn2_iter_no_return_epoch;
static inline bool tsn2_iter_can_skip_close(TsnIter2 *p) {
  if (p->done) return true;
  if (p->kind == TSN2_IT_COLL)
    return tsn2_o(p->src)->hc == tsn2_iter_no_return_h && tsn2_proto_epoch == tsn2_iter_no_return_epoch;
  return p->kind != TSN2_IT_GENERIC && p->kind != TSN2_IT_GEN;
}
TSN2_FN TsnV tsn2_iter_close(TsnV it) {
  TsnIter2 *p = TSN2_IT(it);
  bool skip = tsn2_iter_can_skip_close(p);
  p->done = 1;
  if (!skip && (p->kind != TSN2_IT_GEN || !tsn2_gen_close_fast(p->src))) tsn2_iter_generic_close(it);
  return TSN2_UNDEF;
}
static inline TsnV tsn2p_iter_close(TsnV it) {
  TsnIter2 *p = TSN2_IT(it);
  if (__builtin_expect(tsn2_iter_can_skip_close(p), 1)) { p->done = 1; return TSN2_UNDEF; }
  return tsn2_iter_close(it);
}

// ---- spread ----
TSN2_FN TsnV tsn2_append_spread(TsnV arr, TsnV v) {
  TsnV it = TSN2_UNDEF;
  if (tsn2_isarr(v) && arr != v) {
    TsnArr2 *s = (TsnArr2 *)tsn2_o(v);
    bool holes = false;
    for (uint32_t i = 0; i < s->len; i++) if (tsn2_arr_get(s, i) == TSN2_HOLE) holes = true;
    if (!holes) {
      uint32_t n = ((TsnArr2 *)tsn2_o(arr))->len, m = s->len;
      tsn2_arr_reserve(arr, n + m);   // may collect: re-derive both
      TsnArr2 *a = (TsnArr2 *)tsn2_o(arr);
      s = (TsnArr2 *)tsn2_o(v);
#ifndef TSN2_EK
      if (m) tsn2_arr_put_run(a, n, s, 0, m);   // (tagged words: one copy, the marks once)
#else
      for (uint32_t i = 0; i < m; i++) tsn2_arr_append(a, tsn2_arr_get(s, i));
#endif
      return arr;
    }
  }
  it = tsn2_get_iterator(v);
  if (tsn2_pend) return TSN2_UNDEF;
  while (tsn2_iter_step_c(it)) tsn2_append(arr, TSN2_IT(it)->cur);
  if (tsn2_pend) return TSN2_UNDEF;
  return arr;
}
TSN2_FN TsnV tsn2_append_hole(TsnV arr) { return tsn2_append(arr, TSN2_HOLE); }
// spread calls: argv is the array's element buffer (on the stack while the callee runs, so the buffer stays alive even if
// the callee grows the array)
TSN2_FN TsnV tsn2_apply(TsnV f, TsnV this_, TsnV args) {
  TsnArr2 *a = (TsnArr2 *)tsn2_o(args);
  return tsn2_call(f, this_, (int)a->len, tsn2_arr_els_v(a));
}
TSN2_FN TsnV tsn2_construct_apply(TsnV f, TsnV args, TsnV nt, TsnV text) {
  bool ctor = (tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->construct) || (tsn2_isobj(f) && tsn2_o(f)->hc->kind == TSN2_K_PROXY);
  if (!ctor) { tsn2_throw_type_r("%s is not a constructor", tsn2_str_cstr(tsn2_s(text))); return TSN2_UNDEF; }
  TsnArr2 *a = (TsnArr2 *)tsn2_o(args);
  return tsn2_construct(f, (int)a->len, tsn2_arr_els_v(a), nt, NULL);   // checked above: the text is not needed
}
// console.log(...args): the argument array's elements (formatting runs no user code and does not allocate on the heap)
TSN2_FN void tsn2_console_log(int n, const TsnV *a);
TSN2_FN TsnV tsn2_console_log_apply(TsnV args) {
  TsnArr2 *a = (TsnArr2 *)tsn2_o(args);
  tsn2_console_log((int)a->len, tsn2_arr_els_v(a));
  return TSN2_UNDEF;
}

// ---- for-in: EnumerateObjectProperties (own keys in property order, then each prototype's keys not seen yet) ----
// The keys (interned, malloc'd) are collected on the raw chain first; the array is built after (may collect).
// Build or refresh the cached own-key table for a plain non-dictionary object whose prototype chain has no enumerable keys.
TSN2_FN __attribute__((noinline)) TsnEnumCache2 *tsn2_forin_enum_fill(TsnV o) {
  if (!tsn2_isobj(o)) return NULL;
  TsnHC2 *h = tsn2_o(o)->hc;
  if (h->kind != TSN2_K_PLAIN || (h->oflags & TSN2_HC_DICT)) return NULL;
  for (TsnObj2 *q = h->proto; q; q = q->hc->proto) {
    TsnHC2 *qh = q->hc;
    if (qh->kind != TSN2_K_PLAIN || (qh->oflags & TSN2_HC_DICT) || !(qh->oflags & TSN2_HC_PROTO) || !tsn2_no_enum(qh)) return NULL;
  }
  uint64_t ep = h->proto ? tsn2_proto_epoch : ~(uint64_t)0;
  if (h->rare && h->rare->enumc) { h->rare->enumc->ep = ep; return h->rare->enumc; }
  uint32_t n = 0;
  for (uint32_t j = 0; j < h->nkeys; j++) {
    TsnStr2 *k = h->keys[j];
    if ((tsn2_hc_attr(h, j) & TSN2_A_NOENUM) || tsn2_key_symbol(k) || tsn2_key_private(k)) continue;
    n++;
  }
  TsnEnumCache2 *ec = (TsnEnumCache2 *)malloc(sizeof(TsnEnumCache2) + sizeof(TsnEnumE2) * n);
  if (!ec) tsn2_oom();
  ec->hc = h; ec->ep = ep; ec->n = n;
  uint32_t m = 0;
  bool plain = tsn2_plain_order(tsn2_o(o));
  if (!plain) {
    for (uint32_t j = 0; j < h->nkeys; j++) {
      TsnStr2 *k = h->keys[j];
      if ((tsn2_hc_attr(h, j) & TSN2_A_NOENUM) || tsn2_key_symbol(k) || tsn2_key_private(k) || tsn2_index_key(k) < 0) continue;
      bool ok = !(tsn2_hc_attr(h, j) & TSN2_A_ACC) && !tsn2_kind_slot(h, j);
      uint32_t off = ok && (h->nkeys <= h->cap || j < h->cap - 1) ? (uint32_t)(offsetof(TsnObj2, s) + sizeof(TsnV) * j) : 0;
      ec->e[m++] = (TsnEnumE2){ k, off, ok ? j : ~0u };
    }
    if (m > 1) qsort(ec->e, m, sizeof(TsnEnumE2), tsn2_cmp_enume);
  }
  for (uint32_t j = 0; j < h->nkeys; j++) {
    TsnStr2 *k = h->keys[j];
    if ((tsn2_hc_attr(h, j) & TSN2_A_NOENUM) || tsn2_key_symbol(k) || tsn2_key_private(k)) continue;
    if (!plain && tsn2_index_key(k) >= 0) continue;
    bool ok = !(tsn2_hc_attr(h, j) & TSN2_A_ACC) && !tsn2_kind_slot(h, j);
    uint32_t off = ok && (h->nkeys <= h->cap || j < h->cap - 1) ? (uint32_t)(offsetof(TsnObj2, s) + sizeof(TsnV) * j) : 0;
    ec->e[m++] = (TsnEnumE2){ k, off, ok ? j : ~0u };
  }
  tsn2_hc_rare(h)->enumc = ec;
  return ec;
}
static inline TsnEnumCache2 *tsn2_forin_enum(TsnV o) {
  if (__builtin_expect(tsn2_isobj(o), 1)) {
    TsnHC2 *h = tsn2_o(o)->hc;
    TsnEnumCache2 *c = h->rare ? h->rare->enumc : NULL;
    if (__builtin_expect(c != NULL && (c->ep == ~(uint64_t)0 || c->ep == tsn2_proto_epoch), 1)) return c;
    return tsn2_forin_enum_fill(o);
  }
  return NULL;
}
TSN2_FN const TsnHC2 *tsn2_forin_class(TsnV o) { TsnEnumCache2 *ec = tsn2_forin_enum(o); return ec ? ec->hc : NULL; }
TSN2_FN TsnV tsn2_forin_keys_slow(TsnV o);
TSN2_FN TsnV tsn2_forin_keys_at(TsnIter2 *it, TsnV o) {
  TsnEnumCache2 *ec = tsn2_forin_enum(o);
  if (!ec) return tsn2_forin_keys_slow(o);
  TsnV r = tsn2_iter_init(it, o, TSN2_IT_OWNKEYS);
  it->keys = (TsnV)(uintptr_t)ec;   // (no value: not traced; enum caches are never freed)
  return r;
}
TSN2_FN TsnV tsn2_forin_keys(TsnV o) {
  TsnEnumCache2 *ec = tsn2_forin_enum(o);
  if (ec) {
    TsnIter2 *it = (TsnIter2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnIter2));
    TsnV r = tsn2_iter_init(it, o, TSN2_IT_OWNKEYS);
    it->keys = (TsnV)(uintptr_t)ec;
    return r;
  }
  return tsn2_forin_keys_slow(o);
}
TSN2_FN TsnV tsn2_forin_keys_slow(TsnV o) {
  TsnV keys = TSN2_UNDEF, it = TSN2_UNDEF;
  keys = tsn2_new_arr(0, NULL);
  if (tsn2_isstr(o)) {
    for (uint32_t i = 0; i < tsn2_s(o)->len; i++) { char b[16]; int l = snprintf(b, sizeof b, "%u", i); tsn2_append(keys, tsn2_sv(tsn2_intern(b, (size_t)l))); }
    it = tsn2_iter_new(TSN2_UNDEF, TSN2_IT_KEYS);
    TSN2_IT(it)->keys = keys; tsn2_wb(&TSN2_IT(it)->keys);
    return it;
  }
  if (tsn2_isobj(o)) {
    TsnStr2 **seen = NULL, **out = NULL; uint32_t nseen = 0, nout = 0;
    for (TsnObj2 *q = tsn2_o(o), *nq; q; q = nq) {
      if (q->hc->kind == TSN2_K_FUNC && q != tsn2_o(o)) break;  // Function.prototype has no enumerable keys
      uint32_t n;
      TsnStr2 **ks;
      if (q->hc->kind == TSN2_K_PROXY) {   // a proxy: its enumerable own keys and its prototype through the handler
        TsnV pk = tsn2_pxh.enum_own(tsn2_ov(q), 0);
        TsnV pp = tsn2_pend ? TSN2_NULL : tsn2_getproto_of(tsn2_ov(q));
        n = tsn2_pend || !tsn2_isarr(pk) ? 0 : ((TsnArr2 *)tsn2_o(pk))->len;
        ks = (TsnStr2 **)malloc(sizeof(TsnStr2 *) * (n + 1));
        for (uint32_t i = 0; i < n; i++) ks[i] = tsn2_intern_str(tsn2_s(tsn2_arr_get((TsnArr2 *)tsn2_o(pk), i)));
        nq = tsn2_isobj(pp) ? tsn2_o(pp) : NULL;
      } else { ks = tsn2_own_enum_keys(q, &n); nq = q->hc->proto; }
      // shadowing: a key seen on an earlier object (enumerable or not) hides the prototype's
      seen = (TsnStr2 **)realloc(seen, sizeof(TsnStr2 *) * (nseen + n + q->hc->nkeys + 1));
      out = (TsnStr2 **)realloc(out, sizeof(TsnStr2 *) * (nout + n + 1));
      for (uint32_t i = 0; i < n; i++) {
        bool dup = false;
        for (uint32_t j = 0; j < nseen; j++) if (seen[j] == ks[i]) dup = true;
        if (!dup) out[nout++] = ks[i];
      }
      for (uint32_t i = 0; i < n; i++) seen[nseen++] = ks[i];
      for (uint32_t i = 0; i < q->hc->nkeys; i++) seen[nseen++] = q->hc->keys[i];
      free(ks);
    }
    free(seen);
    for (uint32_t i = 0; i < nout; i++) tsn2_append(keys, tsn2_sv(out[i]));
    free(out);
  }
  it = tsn2_iter_new(o, TSN2_IT_KEYS);
  TSN2_IT(it)->keys = keys; tsn2_wb(&TSN2_IT(it)->keys);
  return it;
}

// ---- delete o[k] (strict mode) ----
#ifdef TSN2_DICT_STRESS
#define TSN2_DEL_SMALL 0
#define TSN2_DEL_BUDGET 0
#else
#define TSN2_DEL_SMALL 8      // an object with at most this many keys re-lays them (within the budget)
#define TSN2_DEL_BUDGET 256   // classes the program's deletes may make by re-laying keys
#endif
TSN2_FN TsnV tsn2_delete(TsnV o, TsnV kv) {
  tsn2_ctr_note(o, 0);
  if (tsn2_nullish(o)) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return TSN2_UNDEF; }
  if (!tsn2_isobj(o)) return TSN2_TRUE;
  TsnStr2 *k = tsn2_key(kv);   // may collect (interned result)
  TsnObj2 *p = tsn2_o(o);
  if (p->hc->kind == TSN2_K_MODNS) return tsn2_modns_delete(o, k);
  if (p->hc->kind == TSN2_K_PROXY) { tsn2_pxh.delete_strict(p, k); return TSN2_TRUE; }
  if (p->hc->kind == TSN2_K_ARRAY) {
    TsnArr2 *a = (TsnArr2 *)p;
    int64_t i = tsn2_index_key(k);
    if (i >= 0) {
      if (i < a->len && tsn2_arr_get(a, i) != TSN2_HOLE && (a->hc->oflags & (TSN2_HC_SEALED | TSN2_HC_EATTR)) && (tsn2_arr_eattr(a, (uint32_t)i) & TSN2_A_NOCONF)) { tsn2_arr_fail(TSN2_AF_DEL, (uint32_t)i); return TSN2_UNDEF; }
      if (i < a->len) { tsn2_arr_put(a, i, TSN2_HOLE); if (a->hc->oflags & TSN2_HC_EATTR) tsn2_arr_eattr_set(a, (uint32_t)i, 0); }
      return TSN2_TRUE;
    }
    if (k == tsn2_k_length) { tsn2_throw_type_r("%s", "Cannot delete property 'length' of [object Array]"); return TSN2_UNDEF; }
  }
  if (p->hc->kind == TSN2_K_FUNC && (k == tsn2_k_name || k == tsn2_k_length)) tsn2_rt_unsupported("delete of a function's name / length");
  int j = tsn2_hc_find(p->hc, k);
  if (j < 0) return TSN2_TRUE;
  TSN2_SEAL_CHK(p, k, "delete");
  if (tsn2_hc_attr(p->hc, (uint32_t)j) & TSN2_A_NOCONF) { tsn2_throw_nodelete(k, p); return TSN2_UNDEF; }
  if (tsn2_hc_attr(p->hc, (uint32_t)j) & TSN2_A_WATCH) tsn2_gwatch_stop(p, k);
  if (p->hc->oflags & TSN2_HC_DICT) { tsn2_dict_del(p, (uint32_t)j); return TSN2_TRUE; }
  TsnHC2 *old = p->hc;
  // A delete that would make new classes (the object's keys without this one are a shape the program has not had yet)
  // sends the object to dictionary mode (tsn2_dict.h) when it has more than a few keys, or when the program keeps
  // making shapes by deleting (TSN2_DEL_BUDGET classes): an object used as a dictionary. A shape that exists is taken.
  if (tsn2_dict_can(p)) {
    TsnHC2 *c = tsn2_hc_rootof(old);
    for (uint32_t i = 0; c && i < old->nkeys; i++) if (i != (uint32_t)j) c = tsn2_hc_next(c, old->keys[i], tsn2_hc_attr(old, i));
#ifdef TSN2_DICT_STRESS
    c = NULL;   // (testing: every delete of an object that can goes to dictionary mode)
#endif
    if (!c) {
      if (old->nkeys > TSN2_DEL_SMALL || tsn2_del_relaid >= TSN2_DEL_BUDGET) { tsn2_dict_make(o); tsn2_dict_del(tsn2_o(o), (uint32_t)j); return TSN2_TRUE; }
      tsn2_del_relaid += old->nkeys - (uint32_t)j;
    }
  }
  // re-lay the remaining keys on a class chain from the same root (values copied out first, into a GC block: while the
  // keys are re-added the object's class no longer covers them, and adding a key may allocate an overflow array)
  if (old->oflags & TSN2_HC_PROTO) tsn2_proto_epoch++;   // (also when no key is left to add again, which would raise it)
  uint32_t n = old->nkeys;
  TsnV *vals = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * (n ? n : 1));
  for (uint32_t i = 0; i < n; i++) vals[i] = *tsn2_slot(p, i);
  p->hc = tsn2_hc_rootof(old);
  bool seal = tsn2_sealon; tsn2_sealon = false;   // (the keys it had: no write a sealed built-in is asked about)
  for (uint32_t i = 0; i < n; i++) if (i != (uint32_t)j) tsn2_obj_addkey_a(o, old->keys[i], vals[i], tsn2_hc_attr(old, i));
  tsn2_sealon = seal;
  TsnObj2 *q = tsn2_o(o);
  q->hc = tsn2_hc_flagged(q->hc, old->oflags & (TSN2_HC_INTEG | TSN2_HC_SEALMASK));   // a non-extensible object stays so, a sealed built-in too
  return TSN2_TRUE;
}
#endif

// GetTemplateObject: the cooked strings array with a non-enumerable, read-only `raw` array, both frozen
TSN2_FN TsnV tsn2_template_object(TsnV cooked, TsnV raw) {
  tsn2_freeze(raw);
  tsn2_def_own(cooked, tsn2_intern("raw", 3), raw, TSN2_A_RO | TSN2_A_NOENUM | TSN2_A_NOCONF);
  tsn2_freeze(cooked);
  return cooked;
}
