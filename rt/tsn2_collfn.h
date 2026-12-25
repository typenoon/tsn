// tsn2_collfn.h — OOp::CallM of Map / Set's own methods (get / has / set / add / delete) at sites of unknown receiver: when the
// site's cache finds the built-in on the receiver's prototype and the receiver is a Map / Set, the table is read here, with no
// generic call (argument array, native entry, receiver check). Anything else is the generic call (tsn2p_callm_o). Included
// by tsn2_lib.h after tsn2_coll.h. (REPORT-v2rt §7)
#ifndef TSN2_COLLFN_H
#define TSN2_COLLFN_H

// the receiver o of the site's cache (first entry: a prototype's property, epoch current) is a collection of kind `kind` and the
// method found there is the built-in fn
static inline __attribute__((always_inline)) TsnColl2 *tsn2p_coll_hit(TsnV o, const TsnPIC2 *c, int kind, TsnCode2 fn) {
  if (!c || !tsn2_isobj(o)) return NULL;
  TsnObj2 *p = tsn2_o(o);
  if (p->hc != c->e[0].hc || c->e[0].off || c->e[0].ep != tsn2_proto_epoch || p->hc->kind != kind) return NULL;
  TsnV f = *c->e[0].p;
  return tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == fn ? (TsnColl2 *)p : NULL;
}
// m.get(x)
TSN2_FN __attribute__((noinline)) TsnV tsn2p_coll_get(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  TsnColl2 *c = tsn2p_coll_hit(o, *cp, TSN2_K_MAP, tsn2_mapp_get);
  if (__builtin_expect(c != NULL, 1)) { int64_t e = tsn2_coll_find(c, x); return e < 0 ? TSN2_UNDEF : TSN2_CV(c, e); }
  return tsn2p_callm_o(o, k, cp, 1, &x);
}
// m.has(x) / s.has(x)
TSN2_FN __attribute__((noinline)) TsnV tsn2p_coll_has(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  TsnColl2 *c = tsn2p_coll_hit(o, *cp, TSN2_K_MAP, tsn2_mapp_has);
  if (!c) c = tsn2p_coll_hit(o, *cp, TSN2_K_SET, tsn2_setp_has);
  if (__builtin_expect(c != NULL, 1)) return tsn2_bool(tsn2_coll_find(c, x) >= 0);
  return tsn2p_callm_o(o, k, cp, 1, &x);
}
// m.delete(x) / s.delete(x)
TSN2_FN __attribute__((noinline)) TsnV tsn2p_coll_del(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  TsnColl2 *c = tsn2p_coll_hit(o, *cp, TSN2_K_MAP, tsn2_mapp_delete);
  if (!c) c = tsn2p_coll_hit(o, *cp, TSN2_K_SET, tsn2_setp_delete);
  if (__builtin_expect(c != NULL, 1)) return tsn2_bool(tsn2_coll_del(c, x));
  return tsn2p_callm_o(o, k, cp, 1, &x);
}
// s.add(x)
TSN2_FN __attribute__((noinline)) TsnV tsn2p_coll_sadd(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  TsnColl2 *c = tsn2p_coll_hit(o, *cp, TSN2_K_SET, tsn2_setp_add);
  if (__builtin_expect(c != NULL, 1)) { tsn2_coll_add(c, x, TSN2_UNDEF); return o; }
  return tsn2p_callm_o(o, k, cp, 1, &x);
}
// m.set(x, v)
TSN2_FN __attribute__((noinline)) TsnV tsn2p_coll_set(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x, TsnV v) {
  TsnColl2 *c = tsn2p_coll_hit(o, *cp, TSN2_K_MAP, tsn2_mapp_set);
  if (__builtin_expect(c != NULL, 1)) { tsn2_coll_add(c, x, v); return o; }
  TsnV a[2] = { x, v };
  return tsn2p_callm_o(o, k, cp, 2, a);
}
// IPred::StrMaybe with a tsn2_collm_ name (predict_natives.rs coll_direct_maybe): the collection's methods are pinned (or
// intact) and never written by name, so a Map / Set of the class its prototype's instances start with (no own key) has the
// built-in: the table is read here with no cache test; anything else goes through the site's cache above.
static inline int tsn2_ismap0(TsnV o) { return tsn2_isobj(o) && tsn2_o(o)->hc == tsn2_map_root; }
static inline int tsn2_isset0(TsnV o) { return tsn2_isobj(o) && tsn2_o(o)->hc == tsn2_set_root; }
static inline int tsn2_iscoll0(TsnV o) { if (!tsn2_isobj(o)) return 0; TsnHC2 *h = tsn2_o(o)->hc; return h == tsn2_map_root || h == tsn2_set_root; }
// Fast inline 1-probe string lookup for hot Map.get / Set.has sites: handles both hits (pointer-equal) and
// empty-slot/non-passing misses without calling tsn2_coll_find; anything else falls through to tsn2_coll_find.
static inline int64_t tsn2_coll_find_s(TsnColl2 *c, TsnV k) {
  if (__builtin_expect(tsn2_isstr(k), 1)) {
    TsnStr2 *s = tsn2_s(k);
    uint32_t h = s->hash, icap = c->icap;
    if (__builtin_expect(h && icap, 1)) {
      uint32_t hc = TSN2_CH(h);
      uint64_t x = c->idx[hc & (icap - 1)];
      if (!x) return -1;
      if (TSN2_CH((uint32_t)(x >> 32)) == hc && !TSN2_CISTOMB(x)) {
        uint32_t e = (uint32_t)x - 1;
        TsnV q = TSN2_CK(c, e);
        if (__builtin_expect(q == k, 1)) return (int64_t)e;
        if (!(s->interned && tsn2_isstr(q) && tsn2_s(q)->interned)) return tsn2_coll_find(c, k);
      }
      if (!(x & TSN2_CPASS)) return -1;
    }
  }
  return tsn2_coll_find(c, k);
}
// Counting can expose a changed method, even if the receiver's class
// stayed the same. Keep this lookup off the normal path.
TSN2_FN TSN2_RCOLD TsnV tsn2_counted_set_call(TsnV o, const char *name, TsnV k) {
  TsnV f = tsn2_getk(o, tsn2_iname(name));
  return tsn2_pend ? TSN2_UNDEF : tsn2_call(f, o, 1, &k);
}

// A proven local Set (lir_set.rs). s[0] is the table or HOLE, s[1] the
// sole key or HOLE. Both are ordinary tagged roots in the caller's frame.
// No address into the frame is ever passed to user code or stored on the heap.
static inline __attribute__((always_inline)) TsnV tsn2_local_set_new(TsnV *s) {
  s[0] = s[1] = TSN2_HOLE;
  // Diagnostic counting permits unpredicted prototype writes. Keep one
  // real receiver throughout, including before a method is replaced.
  if (__builtin_expect(tsn2_cw_counting, 0)) s[0] = tsn2_ov((TsnObj2 *)tsn2_coll_new(false, tsn2_set_proto));
  return TSN2_UNDEF;
}
static inline __attribute__((always_inline)) TsnV tsn2_local_set_has(TsnV *s, TsnV k) {
  if (s[0] == TSN2_HOLE) return tsn2_bool(s[1] != TSN2_HOLE && tsn2_samevaluezero(s[1], k));
  if (__builtin_expect(tsn2_cw_counting, 0)) return tsn2_counted_set_call(s[0], "has", k);
  return tsn2_bool(tsn2_coll_find_s((TsnColl2 *)tsn2_o(s[0]), k) >= 0);
}
static inline __attribute__((always_inline)) TsnV tsn2_local_set_add(TsnV *s, TsnV k) {
  if (s[0] == TSN2_HOLE) {
    if (s[1] == TSN2_HOLE) { s[1] = tsn2_coll_key(k); return TSN2_UNDEF; }
    if (tsn2_samevaluezero(s[1], k)) return TSN2_UNDEF;
    // Promote exactly once. Insert the old key without replaying a JS call.
    TsnColl2 *c = tsn2_coll_new(false, tsn2_set_proto);
    s[0] = tsn2_ov((TsnObj2 *)c);
    tsn2_coll_add(c, s[1], TSN2_UNDEF);
    s[1] = TSN2_HOLE;
  } else if (__builtin_expect(tsn2_cw_counting, 0)) {
    tsn2_counted_set_call(s[0], "add", k);
    return TSN2_UNDEF;
  }
  tsn2_coll_add((TsnColl2 *)tsn2_o(s[0]), k, TSN2_UNDEF);
  return TSN2_UNDEF; // the add result was proven dead
}

static inline TsnV tsn2p_cm_get(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  if (__builtin_expect(tsn2_ismap0(o), 1)) { TsnColl2 *c = (TsnColl2 *)tsn2_o(o); int64_t e = tsn2_coll_find_s(c, x); return e < 0 ? TSN2_UNDEF : TSN2_CV(c, e); }
  return tsn2p_coll_get(o, k, cp, x);
}
static inline TsnV tsn2p_cm_has(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  if (__builtin_expect(!tsn2_cw_counting && tsn2_iscoll0(o), 1)) return tsn2_bool(tsn2_coll_find_s((TsnColl2 *)tsn2_o(o), x) >= 0);
  return tsn2p_coll_has(o, k, cp, x);
}
static inline TsnV tsn2p_cm_del(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  if (__builtin_expect(tsn2_iscoll0(o), 1)) return tsn2_bool(tsn2_coll_del((TsnColl2 *)tsn2_o(o), x));
  return tsn2p_coll_del(o, k, cp, x);
}
static inline TsnV tsn2p_cm_sadd(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x) {
  if (__builtin_expect(!tsn2_cw_counting && tsn2_isset0(o), 1)) { tsn2_coll_add((TsnColl2 *)tsn2_o(o), x, TSN2_UNDEF); return o; }
  return tsn2p_coll_sadd(o, k, cp, x);
}
static inline TsnV tsn2p_cm_set(TsnV o, TsnStr2 *k, TsnPIC2 **cp, TsnV x, TsnV v) {
  if (__builtin_expect(tsn2_ismap0(o), 1)) { tsn2_coll_add((TsnColl2 *)tsn2_o(o), x, v); return o; }
  return tsn2p_coll_set(o, k, cp, x, v);
}
// (lir_opt.rs CallNativeSM) the receiver passed the class test where JS got the method, before the arguments: a Map / Set
// still (a collection's kind never changes), the built-in's body
static inline TsnV tsn2p_cmd_get(TsnV o, TsnV x) { TsnColl2 *c = (TsnColl2 *)tsn2_o(o); int64_t e = tsn2_coll_find(c, x); return e < 0 ? TSN2_UNDEF : TSN2_CV(c, e); }
static inline TsnV tsn2p_cmd_has(TsnV o, TsnV x) { return tsn2_bool(tsn2_coll_find((TsnColl2 *)tsn2_o(o), x) >= 0); }
static inline TsnV tsn2p_cmd_del(TsnV o, TsnV x) { return tsn2_bool(tsn2_coll_del((TsnColl2 *)tsn2_o(o), x)); }
static inline TsnV tsn2p_cmd_sadd(TsnV o, TsnV x) { tsn2_coll_add((TsnColl2 *)tsn2_o(o), x, TSN2_UNDEF); return o; }
static inline TsnV tsn2p_cmd_set(TsnV o, TsnV x, TsnV v) { tsn2_coll_add((TsnColl2 *)tsn2_o(o), x, v); return o; }
#endif
