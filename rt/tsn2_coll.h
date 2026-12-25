// tsn2_coll.h — Map and Set (ECMA-262 24.1, 24.2): insertion order, SameValueZero keys. Included by tsn2_lib.h.
//
// A collection is an object (one inline slot for named properties, like arrays) followed by an ordered entry table:
// entries are appended; a deleted entry keeps its place as a tombstone, so iteration by position (forEach, iterators)
// sees later additions and skips removals exactly as the spec's List-with-empty-markers does. An open-addressing index maps
// keys to entry positions; it holds each key's hash too, so a lookup reads only the entry it finds (and one with an equal hash). Tombstones are compacted away when the
// table is full of them; an iterator learns from the collection's epochs where its position went (TsnCollEp2).
#ifndef TSN2_COLL_H
#define TSN2_COLL_H

#define TSN2_DELETED ((TSN2_SPECIAL << 48) | 7)   // tombstone key (never a JS value)
#define TSN2_K_COLLITER 7

// The epochs of a collection that was iterated: compacting or clearing it ends the current one and says what happened to the
// positions (rem: RAW, the number of removed positions, then they, ascending; TSN2_EP_CLEAR: all of them). An iterator keeps the
// epoch its position is of and catches up before each step; epochs no iterator is at are garbage.
typedef struct TsnCollEp2 { struct TsnCollEp2 *next; uint32_t *rem; } TsnCollEp2;   // a TSN2_GK_REFS block
#define TSN2_EP_CLEAR ((uint32_t *)(uintptr_t)1)
typedef struct TsnColl2 {
  struct TsnHC2 *hc; TsnV s0;
  uint32_t used, live, cap, icap;
  TsnV *keys;              // the entries: a Set's keys; a Map's keys and values in turn (both in one cache line)
  uint32_t st;             // words per entry: 1 Set, 2 Map
  uint32_t first;          // no entry before this one is live
  uint64_t *idx;           // hash << 32 | entry position + 1; 0 = empty slot
  TsnCollEp2 *ep;          // the current epoch; NULL: never iterated
  uint64_t obj_seq;        // reloc_seq when nursery object keys were hashed (rehashed on GC relocation)
} TsnColl2;
#define TSN2_CK(c, e) ((c)->keys[(size_t)(e) * (c)->st])        // entry e: its key
#define TSN2_CV(c, e) ((c)->keys[(size_t)(e) * 2 + 1])            // its value (a Map's)
typedef struct TsnCollIter2 { struct TsnHC2 *hc; TsnV s0; TsnColl2 *c; uint32_t pos; int kind; /* 0 keys 1 values 2 entries */ TsnCollEp2 *ep; } TsnCollIter2;

TSN2_VAR TsnObj2 *tsn2_map_proto; TSN2_VAR TsnObj2 *tsn2_set_proto; TSN2_VAR TsnObj2 *tsn2_colliter_proto;
TSN2_VAR TsnObj2 *tsn2_setiter_proto;   // %SetIteratorPrototype% (tsn2_colliter_proto: %MapIteratorPrototype%); same layout
TSN2_VAR TsnObj2 *tsn2_reiter_proto;    // %RegExpStringIteratorPrototype%: matchAll's matches, collected into a Set (tsn2_regex.h)
TSN2_FN bool tsn2_arriter_step(TsnCollIter2 *it, TsnV *out);   // tsn2_lib2.h: Array Iterators (kind 4..6, the array in c)
TSN2_VAR TsnHC2 *tsn2_map_root; TSN2_VAR TsnHC2 *tsn2_set_root; TSN2_VAR TsnHC2 *tsn2_colliter_root; TSN2_VAR TsnHC2 *tsn2_setiter_root; TSN2_VAR TsnHC2 *tsn2_reiter_root;

static inline __attribute__((always_inline)) uint32_t tsn2_svz_hash_in(TsnV k) {
  uint64_t x;
  if (tsn2_isnum(k)) {
    double d = tsn2_d(k);
    // a small integer is its own hash: keys made in a row (ids, indexes) sit in slots in a row, so going through them in order
    // reads the index in order too (minisearch: Map<docId, ...>); the probe sequence (TSN2_CPROBE) scatters keys that collide
    if (d >= -2147483648.0 && d <= 2147483647.0 && d == (double)(int32_t)d) return (uint32_t)(int32_t)d;
    if (d != d) d = NAN;
    memcpy(&x, &d, 8);
  }
  else if (tsn2_isstr(k)) return tsn2_str_hash(tsn2_s(k));
  else if (tsn2_isbig(k)) {   // by value: equal BigInts are the same key (SameValueZero), whichever block holds them
    const TsnBig2 *b = tsn2_b(k); x = 0x9e3779b97f4a7c15ull ^ b->neg;
    for (uint32_t i = 0; i < b->n; i++) { x ^= b->l[i]; x *= 0x100000001b3ull; }
  }
  else x = k;
  x ^= x >> 33; x *= 0xff51afd7ed558ccdull; x ^= x >> 33; x *= 0xc4ceb9fe1a85ec53ull; x ^= x >> 33;
  return (uint32_t)x;
}
TSN2_FN uint32_t tsn2_svz_hash(TsnV k) { return tsn2_svz_hash_in(k); }
static inline TsnV tsn2_coll_key(TsnV k) { return k << 1 == 0 ? 0 : k; }   // keys hold no -0 (as a key it is +0)
// the next slot to probe (CPython's dict): the first ones after h & m are in a row only while the hash's upper bits do not
// differ (p: the bits of h not used yet)
#define TSN2_CPROBE(j, p, m) ((p) >>= 5, (j) = ((j) * 5 + 1 + (p)) & (m))
// an index slot whose entry was deleted (tsn2_coll_del): probes go past it without reading an entry, an insertion takes it.
// (Entry position + 1 = 0xFFFFFFFF is never a real one.) Slots and entries both: at most `used` slots are taken, so the index
// (2 * cap slots) always has an empty one.
#define TSN2_CTOMB 0xFFFFFFFFull
// Bit 63 of a slot: some key's probe sequence went on past it (it was taken when that key was put in), so the slot never
// becomes empty again until the index is rebuilt. A deleted slot without it becomes empty (0) instead of a tombstone: no
// lookup needs to go past it (lru-cache: small integer keys sit in their own slots, and a lookup of an absent key after
// many deletes went through tombstones, one cache miss each). The hash is the low 31 bits of tsn2_svz_hash.
#define TSN2_CPASS (1ull << 63)
#define TSN2_CH(h) ((h) & 0x7fffffffu)
#define TSN2_CISTOMB(x) ((uint32_t)(x) == 0xFFFFFFFFu)
// the index slot of key k (no -0) whose hash is h, or -1
TSN2_FN int64_t tsn2_coll_slot(TsnColl2 *c, TsnV k, uint32_t h) {
  if (!c->icap) return -1;
  h = TSN2_CH(h);
  uint32_t m = c->icap - 1, j = h & m, p = h;
  uint64_t x;
  if (!tsn2_isstr(k) && !tsn2_isbig(k) && !(tsn2_isnum(k) && tsn2_d(k) != tsn2_d(k))) {   // the same value is the same bits
    for (; (x = c->idx[j]); TSN2_CPROBE(j, p, m)) if (TSN2_CH((uint32_t)(x >> 32)) == h && !TSN2_CISTOMB(x) && TSN2_CK(c, (uint32_t)x - 1) == k) return j;
    return -1;
  }
  for (; (x = c->idx[j]); TSN2_CPROBE(j, p, m)) {
    if (TSN2_CH((uint32_t)(x >> 32)) != h || TSN2_CISTOMB(x)) continue;
    TsnV q = TSN2_CK(c, (uint32_t)x - 1);
    if (q == k || (q != TSN2_DELETED && tsn2_samevaluezero(q, k))) return j;
  }
  return -1;
}
// the entry of key k (no -0) whose hash is h, or -1
TSN2_FN int64_t tsn2_coll_at(TsnColl2 *c, TsnV k, uint32_t h) {
  int64_t j = tsn2_coll_slot(c, k, h);
  return j < 0 ? -1 : (int64_t)(uint32_t)c->idx[j] - 1;
}
static inline void tsn2_coll_index(uint64_t *idx, uint32_t m, uint32_t h, uint32_t e);
#define TSN2_COLL_MAJ_BIT (1ull << 63)
// Return 0 if key cannot move, reloc_seq if it is in active nursery (npage==1), or M|reloc_major_seq if transient-pinned (npage==2).
static inline uint64_t tsn2_coll_key_seq(TsnV k) {
  if (!tsn2_isobj(k)) return 0;
  void *p = tsn2_o(k);
  if (!tsn2_gc_isnursery(p)) return 0;
  if (TSN2_HDR(p)->mark & TSN2_M_PIN) return 0;
  uint8_t st = tsn2_gc.npage[(size_t)((const char *)p - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT];
  if (st <= 1) return tsn2_gc.reloc_seq;
  return TSN2_COLL_MAJ_BIT | tsn2_gc.reloc_major_seq;
}
static inline bool tsn2_coll_needs_sync(const TsnColl2 *c) {
  uint64_t s = c->obj_seq;
  if (!s) return false;
  return (s & TSN2_COLL_MAJ_BIT) ? ((s & ~TSN2_COLL_MAJ_BIT) != tsn2_gc.reloc_major_seq) : (s != tsn2_gc.reloc_seq);
}
// Rehash c->idx in place after any GC that relocated nursery object keys to old space (no pinning needed)
TSN2_FN __attribute__((cold, noinline)) void tsn2_coll_rehash_sync(TsnColl2 *c) {
  if (!c->icap) { c->obj_seq = 0; return; }
  memset(c->idx, 0, sizeof(uint64_t) * c->icap);
  uint64_t next_seq = 0;
  for (uint32_t e = 0; e < c->used; e++) {
    TsnV k = TSN2_CK(c, e);
    if (k == TSN2_DELETED) continue;
    uint64_t ks = tsn2_coll_key_seq(k);
    if (ks && (!next_seq || !(ks & TSN2_COLL_MAJ_BIT))) next_seq = ks;
    tsn2_coll_index(c->idx, c->icap - 1, tsn2_svz_hash_in(k), e);
  }
  c->obj_seq = next_seq;
}
static inline void tsn2_coll_sync(TsnColl2 *c) {
  if (__builtin_expect(tsn2_coll_needs_sync(c), 0)) tsn2_coll_rehash_sync(c);
}
TSN2_HOT int64_t tsn2_coll_find(TsnColl2 *c, TsnV k) {
  if (!c->icap) return -1;
  tsn2_coll_sync(c);
  if (__builtin_expect(tsn2_isstr(k), 1)) {
    TsnStr2 *s = tsn2_s(k);
    uint32_t h = s->hash ? s->hash : tsn2_str_hash(s), hc = TSN2_CH(h);
    uint64_t x = c->idx[hc & (c->icap - 1)];
    if (!x) return -1;
    if (TSN2_CH((uint32_t)(x >> 32)) == hc && !TSN2_CISTOMB(x)) {
      uint32_t e = (uint32_t)x - 1;
      TsnV q = TSN2_CK(c, e);
      if (__builtin_expect(q == k, 1)) return (int64_t)e;
      if (tsn2_isstr(q)) {
        TsnStr2 *qs = tsn2_s(q);
        if (!(s->interned && qs->interned) && qs->len == s->len) {
          if (__builtin_expect(qs->kind == TSN2_S1 && s->kind == TSN2_S1, 1)) {
            if (tsn2_mem_eq(qs->b, s->b, s->len)) return (int64_t)e;
          } else if (tsn2_str_eq(qs, s)) return (int64_t)e;
        }
      }
    }
    return x & TSN2_CPASS ? tsn2_coll_at(c, k, h) : -1;
  }
  k = tsn2_coll_key(k);
  if (tsn2_isnum(k)) {
    double d = tsn2_d(k);
    if (__builtin_expect(d >= -2147483648.0 && d <= 2147483647.0 && d == (double)(int32_t)d, 1)) {
      uint32_t h = (uint32_t)(int32_t)d, hc = TSN2_CH(h);
      uint64_t x = c->idx[hc & (c->icap - 1)];
      if (!x) return -1;
      if (TSN2_CH((uint32_t)(x >> 32)) == hc && !TSN2_CISTOMB(x) && TSN2_CK(c, (uint32_t)x - 1) == k) return (int64_t)((uint32_t)x - 1);
      return x & TSN2_CPASS ? tsn2_coll_at(c, k, h) : -1;
    }
  }
  return tsn2_coll_at(c, k, tsn2_svz_hash_in(k));
}
static inline void tsn2_coll_index(uint64_t *idx, uint32_t m, uint32_t h, uint32_t e) {
  h = TSN2_CH(h);
  uint32_t j = h & m, p = h;
  while (idx[j] && !TSN2_CISTOMB(idx[j])) { idx[j] |= TSN2_CPASS; TSN2_CPROBE(j, p, m); }
  idx[j] = (idx[j] & TSN2_CPASS) | (uint64_t)h << 32 | (e + 1);
}
// a new index of icap slots; kept: the entries are where they were (the old index has their hashes)
TSN2_FN void tsn2_coll_reindex(TsnColl2 *c, uint32_t icap, bool kept) {
  // the index is a GC block of raw words (zeroed); the table arrays are value blocks; c may be old: barriers on the pointers
  uint64_t *idx = (uint64_t *)tsn2_alloc(TSN2_GK_RAW, sizeof(uint64_t) * icap);
  if (tsn2_coll_needs_sync(c)) kept = false;
  if (kept) {
    for (uint32_t i = 0; i < c->icap; i++) {
      uint64_t x = c->idx[i];
      if (x && !TSN2_CISTOMB(x) && TSN2_CK(c, (uint32_t)x - 1) != TSN2_DELETED) tsn2_coll_index(idx, icap - 1, TSN2_CH((uint32_t)(x >> 32)), (uint32_t)x - 1);
    }
  } else {
    uint64_t next_seq = 0;
    for (uint32_t e = 0; e < c->used; e++) {
      TsnV ck = TSN2_CK(c, e);
      if (ck != TSN2_DELETED) {
        uint64_t ks = tsn2_coll_key_seq(ck);
        if (ks && (!next_seq || !(ks & TSN2_COLL_MAJ_BIT))) next_seq = ks;
        tsn2_coll_index(idx, icap - 1, tsn2_svz_hash_in(ck), e);
      }
    }
    c->obj_seq = next_seq;
  }
  c->icap = icap; c->idx = idx; tsn2_wb(&c->idx);
}
// the epoch ends: what happened to the positions is rem
TSN2_FN void tsn2_coll_epoch(TsnColl2 *c, uint32_t *rem) {
  TsnCollEp2 *n = (TsnCollEp2 *)tsn2_alloc(TSN2_GK_REFS, sizeof *n), *e = c->ep;
  if (e) { e->rem = rem; tsn2_wb(&e->rem); e->next = n; tsn2_wb(&e->next); }
  c->ep = n; tsn2_wb(&c->ep);
}
// the position pos of epoch *ep in the current epoch
TSN2_FN __attribute__((noinline)) uint32_t tsn2_coll_catchup(TsnCollEp2 **ep, uint32_t pos) {
  TsnCollEp2 *e = *ep;
  for (; e->next; e = e->next) {
    if (e->rem == TSN2_EP_CLEAR) { pos = 0; continue; }
    uint32_t lo = 0, hi = e->rem[0];   // how many of the removed positions are before pos
    while (lo < hi) { uint32_t mid = lo + (hi - lo) / 2; if (e->rem[1 + mid] < pos) lo = mid + 1; else hi = mid; }
    pos -= lo;
  }
  *ep = e;
  return pos;
}
// the live entries move together
TSN2_FN __attribute__((noinline)) void tsn2_coll_squeeze(TsnColl2 *c) {
  uint32_t w = 0, *rem = c->ep ? (uint32_t *)tsn2_alloc(TSN2_GK_RAW, sizeof(uint32_t) * (1 + (size_t)(c->used - c->live))) : NULL;
  for (uint32_t r = 0; r < c->used; r++) {
    if (TSN2_CK(c, r) == TSN2_DELETED) { if (rem) rem[++rem[0]] = r; continue; }
    TSN2_CK(c, w) = TSN2_CK(c, r); if (c->st == 2) TSN2_CV(c, w) = TSN2_CV(c, r);
    w++;
  }
  // the tail keeps no stale references (a weak table's arrays are not traced: a stale key there would dangle)
  for (uint32_t r = w; r < c->used; r++) { TSN2_CK(c, r) = TSN2_DELETED; if (c->st == 2) TSN2_CV(c, r) = TSN2_UNDEF; }
  c->used = w; c->first = 0;
  tsn2_wb_range(c->keys, w * c->st);
  if (rem) tsn2_coll_epoch(c, rem);
}
TSN2_FN void tsn2_coll_add(TsnColl2 *c, TsnV k, TsnV v) {
  tsn2_coll_sync(c);
  k = tsn2_coll_key(k);
  uint32_t h = tsn2_isstr(k) ? (tsn2_s(k)->hash ? tsn2_s(k)->hash : tsn2_str_hash(tsn2_s(k))) : tsn2_svz_hash_in(k);
  int64_t e = tsn2_coll_at(c, k, h);
  if (e >= 0) { if (c->st == 2) { TSN2_CV(c, e) = v; tsn2_wb(&TSN2_CV(c, e)); } return; }
  if (c->used == c->cap) {
    bool kept = true;
    if (c->live < c->used / 2) { tsn2_coll_squeeze(c); kept = false; }
    else {
      uint32_t ncap = c->cap ? c->cap * 2 : 8;
      TsnV *nk = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * ncap * c->st);
      if (c->used) memcpy(nk, c->keys, sizeof(TsnV) * c->used * c->st);
      c->keys = nk; tsn2_wb(&c->keys);
      c->cap = ncap;
    }
    tsn2_coll_reindex(c, c->cap * 2, kept);
  }
  uint64_t ks = tsn2_coll_key_seq(k);
  if (ks && (!c->obj_seq || !(ks & TSN2_COLL_MAJ_BIT))) c->obj_seq = ks;
  if (tsn2_coll_needs_sync(c)) {
    tsn2_coll_rehash_sync(c);
    if (tsn2_isobj(k)) h = tsn2_svz_hash_in(k);
  }
  uint32_t at = c->used++;
  TSN2_CK(c, at) = k; tsn2_wb(&TSN2_CK(c, at));
  if (c->st == 2) { TSN2_CV(c, at) = v; tsn2_wb(&TSN2_CV(c, at)); }
  c->live++;
  tsn2_coll_index(c->idx, c->icap - 1, h, at);
}
TSN2_FN bool tsn2_coll_del(TsnColl2 *c, TsnV k) {
  tsn2_coll_sync(c);
  k = tsn2_coll_key(k);
  uint32_t h = tsn2_isstr(k) ? (tsn2_s(k)->hash ? tsn2_s(k)->hash : tsn2_str_hash(tsn2_s(k))) : tsn2_svz_hash_in(k);
  int64_t j = tsn2_coll_slot(c, k, h);
  if (j < 0) return false;
  uint32_t e = (uint32_t)c->idx[j] - 1;
  c->idx[j] = c->idx[j] & TSN2_CPASS ? TSN2_CPASS | TSN2_CTOMB : 0;
  TSN2_CK(c, e) = TSN2_DELETED; if (c->st == 2) TSN2_CV(c, e) = TSN2_UNDEF; c->live--;
  if (e == c->first) do c->first++; while (c->first < c->used && TSN2_CK(c, c->first) == TSN2_DELETED);
  return true;
}
TSN2_FN TsnColl2 *tsn2_coll_new(bool map, TsnObj2 *proto) {
  TsnHC2 *root = map ? tsn2_map_root : tsn2_set_root;
  TsnHC2 *h = proto == (map ? tsn2_map_proto : tsn2_set_proto) ? root : tsn2_hc_proot(1, map ? TSN2_K_MAP : TSN2_K_SET, proto);
  TsnColl2 *c = (TsnColl2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnColl2));
  c->hc = h;
  c->st = map ? 2 : 1;
  // The zeroed object is a valid empty table, also for weak collections.
  // Leave keys and idx null until the first insertion or bulk copy. An
  // iterator can already have an epoch when tsn2_coll_add grows from zero.
  return c;
}
TSN2_FN TsnColl2 *tsn2_this_coll(TsnV t, bool map, const char *m) {
  if (!tsn2_isobj(t) || tsn2_o(t)->hc->kind != (map ? TSN2_K_MAP : TSN2_K_SET)) {
    char b[200]; char *ts = tsn2_isobj(t) ? strdup("#<Object>") : tsn2_str_cstr(tsn2_tostr_s(t));
    snprintf(b, sizeof b, "Method %s.prototype.%s called on incompatible receiver %s", map ? "Map" : "Set", m, ts);
    tsn2_throw_type_r("%s", b); free(ts);
    return NULL;   // TypeError raised: callers return
  }
  return (TsnColl2 *)tsn2_o(t);
}
// ---- iteration into an array (Array.from, constructors) ----
TSN2_FN TsnV tsn2_coll_entry(TsnColl2 *c, uint32_t e, int kind) {
  if (kind == 0 || c->st == 1) return kind == 2 ? tsn2_new_arr(2, (TsnV[]){TSN2_CK(c, e), TSN2_CK(c, e)}) : TSN2_CK(c, e);
  if (kind == 1) return TSN2_CV(c, e);
  return tsn2_new_arr(2, (TsnV[]){TSN2_CK(c, e), TSN2_CV(c, e)});
}
// the next entry of a Map / Set iterator, or -1 (it is done for good)
TSN2_FN int64_t tsn2_colliter_at(TsnCollIter2 *it) {
  TsnColl2 *c = it->c;
  if (!c) return -1;
  if (it->ep->next) { it->pos = tsn2_coll_catchup(&it->ep, it->pos); tsn2_wb(&it->ep); }
  while (it->pos < c->used) { uint32_t e = it->pos++; if (TSN2_CK(c, e) != TSN2_DELETED) return e; }
  it->c = NULL; it->ep = NULL;
  return -1;
}
TSN2_FN TsnV tsn2_coll_to_array(TsnV v, bool *ok) {
  TsnObj2 *o = tsn2_o(v); *ok = true;
  TsnV r = tsn2_new_arr(0, NULL);
  if (o->hc->kind == TSN2_K_MAP || o->hc->kind == TSN2_K_SET) {
    TsnColl2 *c = (TsnColl2 *)o; int kind = o->hc->kind == TSN2_K_MAP ? 2 : 0;
    for (uint32_t e = 0; e < c->used; e++) if (TSN2_CK(c, e) != TSN2_DELETED) tsn2_arr_push1(r, tsn2_coll_entry(c, e, kind));
    return r;
  }
  if (o->hc->kind == TSN2_K_COLLITER) {
    TsnCollIter2 *it = (TsnCollIter2 *)o;
    if (it->kind >= 4) { TsnV x; while (tsn2_arriter_step(it, &x)) tsn2_arr_push1(r, x); return r; }
    for (int64_t e; (e = tsn2_colliter_at(it)) >= 0; ) tsn2_arr_push1(r, tsn2_coll_entry(it->c, (uint32_t)e, it->kind));
    return r;
  }
  *ok = false;
  return r;
}
TSN2_FN void tsn2_coll_fill_iter(TsnColl2 *c, bool map, TsnV items);   // tsn2_iter_lib.h
TSN2_FN void tsn2_coll_fill(TsnColl2 *c, bool map, TsnV it) {
  if (tsn2_nullish(it)) return;
  if (!c->used && tsn2_isobj(it) && tsn2_o(it)->hc->kind == (map ? TSN2_K_MAP : TSN2_K_SET)) {
    TsnColl2 *src = (TsnColl2 *)tsn2_o(it);
    if (!src->live) return;
    if (src->live == src->used) {
      uint32_t cap = src->cap, icap = src->icap;
      TsnV *k = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * cap * c->st);
      uint64_t *idx = (uint64_t *)tsn2_alloc(TSN2_GK_RAW, sizeof(uint64_t) * icap);
      src = (TsnColl2 *)tsn2_o(it);
      tsn2_coll_sync(src);
      if (src->used == src->live && src->cap == cap && src->icap == icap) {
        memcpy(k, src->keys, sizeof(TsnV) * src->used * c->st);
        memcpy(idx, src->idx, sizeof(uint64_t) * icap);
        tsn2_wb_range(k, (size_t)src->used * c->st);
        c->keys = k; tsn2_wb(&c->keys);
        c->idx = idx; tsn2_wb(&c->idx);
        c->cap = cap; c->icap = icap;
        c->used = src->used; c->live = src->live; c->first = src->first;
        c->obj_seq = src->obj_seq;
        return;
      }
    }
    uint32_t cap = 8;
    while (cap < src->live) cap *= 2;
    uint32_t icap = cap * 2;
    TsnV *k = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * cap * c->st);
    uint64_t *idx = (uint64_t *)tsn2_alloc(TSN2_GK_RAW, sizeof(uint64_t) * icap);
    src = (TsnColl2 *)tsn2_o(it);
    if (src->live <= cap) {
      uint32_t at = 0;
      uint64_t next_seq = 0;
      for (uint32_t e = src->first; e < src->used; e++) {
        TsnV ck = TSN2_CK(src, e);
        if (ck == TSN2_DELETED) continue;
        uint64_t ks = tsn2_coll_key_seq(ck);
        if (ks && (!next_seq || !(ks & TSN2_COLL_MAJ_BIT))) next_seq = ks;
        k[(size_t)at * c->st] = ck;
        if (c->st == 2) k[(size_t)at * 2 + 1] = TSN2_CV(src, e);
        tsn2_coll_index(idx, icap - 1, tsn2_svz_hash_in(ck), at);
        at++;
      }
      tsn2_wb_range(k, (size_t)at * c->st);
      c->keys = k; tsn2_wb(&c->keys);
      c->idx = idx; tsn2_wb(&c->idx);
      c->cap = cap; c->icap = icap;
      c->used = at; c->live = at; c->first = 0;
      c->obj_seq = next_seq;
      return;
    }
  }
  TsnV arr; bool ok = false;
  if (tsn2_isarr(it)) arr = it;
  else if (tsn2_isobj(it)) { arr = tsn2_coll_to_array(it, &ok); if (!ok) { tsn2_coll_fill_iter(c, map, it); return; } }
  else if (tsn2_isstr(it) && !map) arr = tsn2_array_from(NULL, TSN2_UNDEF, 1, &it);
  else { tsn2_raise_not_iterable(it); return; }
  TsnArr2 *a = tsn2_arr(arr);
  for (uint32_t i = 0; i < a->len; i++) {
    if (i + 4 < a->len && !map) { TsnV nx = tsn2_el(a, i + 4); if (tsn2_isstr(nx)) __builtin_prefetch(tsn2_s(nx)); }
    TsnV x = tsn2_el(a, i);
    if (!map) { tsn2_coll_add(c, x, TSN2_UNDEF); continue; }
    if (!tsn2_isobj(x)) { tsn2_raise_type_v("Iterator value ", x, " is not an entry object", false); return; }
    tsn2_coll_add(c, tsn2_get_elem(x, tsn2_num(0)), tsn2_get_elem(x, tsn2_num(1)));
  }
}
TSN2_NATIVE(tsn2_map_call) { TSN2_UNUSED; tsn2_throw_type_r("%s", "Constructor Map requires 'new'"); return TSN2_UNDEF; }
TSN2_NATIVE(tsn2_set_call) { TSN2_UNUSED; tsn2_throw_type_r("%s", "Constructor Set requires 'new'"); return TSN2_UNDEF; }
TSN2_FN TsnV tsn2_map_ctor(struct TsnFn2 *self_, int argc, const TsnV *argv, TsnV nt) {
  (void)self_; TsnColl2 *c = tsn2_coll_new(true, tsn2_proto_from_ctor(nt, tsn2_map_proto));
  tsn2_coll_fill(c, true, TSN2_ARG(0));
  return tsn2_ov((TsnObj2 *)c);
}
TSN2_FN TsnV tsn2_set_ctor(struct TsnFn2 *self_, int argc, const TsnV *argv, TsnV nt) {
  (void)self_; TsnColl2 *c = tsn2_coll_new(false, tsn2_proto_from_ctor(nt, tsn2_set_proto));
  tsn2_coll_fill(c, false, TSN2_ARG(0));
  return tsn2_ov((TsnObj2 *)c);
}
TSN2_NATIVE(tsn2_mapp_get) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, true, "get"); if (!c_) return TSN2_UNDEF; TsnColl2 *c = c_; int64_t e = tsn2_coll_find(c, TSN2_ARG(0)); return e < 0 ? TSN2_UNDEF : TSN2_CV(c, e); }
TSN2_NATIVE(tsn2_mapp_set) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, true, "set"); if (!c_) return TSN2_UNDEF; tsn2_coll_add(c_, TSN2_ARG(0), TSN2_ARG(1)); return t; }
// Map.prototype.size / Set.prototype.size: accessors (reads of a collection's own `size` answer before the prototype walk,
// tsn2_kind_get; these serve super.size, a reflective read, the property's descriptor)
TSN2_NATIVE(tsn2_mapp_size) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, true, "size"); if (!c_) return TSN2_UNDEF; return tsn2_num(c_->live); }
TSN2_NATIVE(tsn2_setp_size) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, false, "size"); if (!c_) return TSN2_UNDEF; return tsn2_num(c_->live); }
TSN2_FN TsnV tsn2_def_acc(TsnV ov, TsnV key, TsnV f, bool setter, uint8_t a);   // tsn2_class.h
TSN2_NATIVE(tsn2_mapp_has) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, true, "has"); if (!c_) return TSN2_UNDEF; return tsn2_bool(tsn2_coll_find(c_, TSN2_ARG(0)) >= 0); }
TSN2_NATIVE(tsn2_mapp_delete) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, true, "delete"); if (!c_) return TSN2_UNDEF; return tsn2_bool(tsn2_coll_del(c_, TSN2_ARG(0))); }
TSN2_NATIVE(tsn2_setp_add) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, false, "add"); if (!c_) return TSN2_UNDEF; tsn2_coll_add(c_, TSN2_ARG(0), TSN2_UNDEF); return t; }
TSN2_NATIVE(tsn2_setp_has) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, false, "has"); if (!c_) return TSN2_UNDEF; return tsn2_bool(tsn2_coll_find(c_, TSN2_ARG(0)) >= 0); }
TSN2_NATIVE(tsn2_setp_delete) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, false, "delete"); if (!c_) return TSN2_UNDEF; return tsn2_bool(tsn2_coll_del(c_, TSN2_ARG(0))); }
TSN2_FN void tsn2_coll_clear(TsnColl2 *c) {
  if (!c->used) return;
  if (c->ep) tsn2_coll_epoch(c, TSN2_EP_CLEAR);
  if (c->cap > 64) {   // a new small table
    TsnV *k = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * 8 * c->st);
    c->used = c->live = c->first = 0; c->obj_seq = 0;
    c->keys = k; tsn2_wb(&c->keys);
    c->cap = 8;
    tsn2_coll_reindex(c, 16, false);
    return;
  }
  for (uint32_t i = 0; i < c->used * c->st; i++) c->keys[i] = TSN2_UNDEF;
  memset(c->idx, 0, sizeof(uint64_t) * c->icap);
  c->used = c->live = c->first = 0; c->obj_seq = 0;
}
TSN2_NATIVE(tsn2_mapp_clear) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, true, "clear"); if (!c_) return TSN2_UNDEF; tsn2_coll_clear(c_); return TSN2_UNDEF; }
TSN2_NATIVE(tsn2_setp_clear) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, false, "clear"); if (!c_) return TSN2_UNDEF; tsn2_coll_clear(c_); return TSN2_UNDEF; }
TSN2_FN TsnV tsn2_coll_foreach(TsnV t, int argc, const TsnV *argv, bool map) {
  TsnColl2 *c = tsn2_this_coll(t, map, "forEach"); if (!c) return TSN2_UNDEF;
  TsnV cb = TSN2_ARG(0), ta = TSN2_ARG(1);
  if (!tsn2_need_fn_r(cb)) return TSN2_UNDEF;
  if (!c->ep) tsn2_coll_epoch(c, NULL);
  TsnCollEp2 *ep = c->ep;
  for (uint32_t pos = c->first; ; ) {
    if (ep->next) pos = tsn2_coll_catchup(&ep, pos);
    if (pos >= c->used) break;
    uint32_t e = pos++;
    if (TSN2_CK(c, e) == TSN2_DELETED) continue;
    TsnV args[3] = { map ? TSN2_CV(c, e) : TSN2_CK(c, e), TSN2_CK(c, e), t };
    tsn2_call(cb, ta, 3, args);
    if (tsn2_pend) break;   // the callback threw
  }
  return TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_mapp_foreach) { TSN2_UNUSED; return tsn2_coll_foreach(t, argc, argv, true); }
TSN2_NATIVE(tsn2_setp_foreach) { TSN2_UNUSED; return tsn2_coll_foreach(t, argc, argv, false); }
TSN2_FN TsnV tsn2_coll_iter(TsnColl2 *c, int kind) {
  if (!c->ep) tsn2_coll_epoch(c, NULL);
  TsnCollIter2 *it = (TsnCollIter2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnCollIter2));
  it->hc = c->st == 1 ? tsn2_setiter_root : tsn2_colliter_root; it->c = c; it->pos = c->first; it->kind = kind; it->ep = c->ep;
  return tsn2_ov((TsnObj2 *)it);
}
TSN2_FN TsnV tsn2_coll_reiter(TsnColl2 *c) { TsnV v = tsn2_coll_iter(c, 1); tsn2_o(v)->hc = tsn2_reiter_root; return v; }
TSN2_NATIVE(tsn2_mapp_keys) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, true, "keys"); if (!c_) return TSN2_UNDEF; return tsn2_coll_iter(c_, 0); }
TSN2_NATIVE(tsn2_mapp_values) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, true, "values"); if (!c_) return TSN2_UNDEF; return tsn2_coll_iter(c_, 1); }
TSN2_NATIVE(tsn2_mapp_entries) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, true, "entries"); if (!c_) return TSN2_UNDEF; return tsn2_coll_iter(c_, 2); }
TSN2_NATIVE(tsn2_setp_values) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, false, "values"); if (!c_) return TSN2_UNDEF; return tsn2_coll_iter(c_, 1); }
TSN2_NATIVE(tsn2_setp_entries) { TSN2_UNUSED; TsnColl2 *c_ = tsn2_this_coll(t, false, "entries"); if (!c_) return TSN2_UNDEF; return tsn2_coll_iter(c_, 2); }
TSN2_FN TsnV tsn2_coll_iterable(TsnV v) {
  TsnObj2 *o = tsn2_o(v);
  if (o->hc->kind == TSN2_K_MAP) return tsn2_coll_iter((TsnColl2 *)o, 2);
  if (o->hc->kind == TSN2_K_SET) return tsn2_coll_iter((TsnColl2 *)o, 1);
  if (o->hc->kind == TSN2_K_COLLITER) return v;
  return TSN2_UNDEF;
}
TSN2_FN bool tsn2_colliter_step(TsnV itv, TsnV *out) {
  TsnCollIter2 *it = (TsnCollIter2 *)tsn2_o(itv);
  if (it->kind >= 4) return tsn2_arriter_step(it, out);
  int64_t e = tsn2_colliter_at(it);
  if (e < 0) return false;
  *out = tsn2_coll_entry(it->c, (uint32_t)e, it->kind);
  return true;
}
TSN2_NATIVE(tsn2_colliter_next) {
  TSN2_UNUSED;
  if (!tsn2_isobj(t) || tsn2_o(t)->hc->kind != TSN2_K_COLLITER) { tsn2_throw_type_r("%s", "next method called on incompatible receiver"); return TSN2_UNDEF; }
  TsnCollIter2 *it = (TsnCollIter2 *)tsn2_o(t);
  static TsnHC2 *res_site; static TsnStr2 *kv[2];
  if (!kv[0]) { kv[0] = tsn2_iname("value"); kv[1] = tsn2_iname("done"); }
  if (it->kind >= 4) { TsnV x; bool more = tsn2_arriter_step(it, &x); return tsn2_new_obj(&res_site, 2, kv, (TsnV[]){ more ? x : TSN2_UNDEF, tsn2_bool(!more) }); }
  int64_t e = tsn2_colliter_at(it);
  if (e >= 0) return tsn2_new_obj(&res_site, 2, kv, (TsnV[]){ tsn2_coll_entry(it->c, (uint32_t)e, it->kind), TSN2_FALSE });
  return tsn2_new_obj(&res_site, 2, kv, (TsnV[]){ TSN2_UNDEF, TSN2_TRUE });
}

// ---- Set.prototype.union / intersection / difference / symmetricDifference / isSubsetOf / isSupersetOf / isDisjointFrom
// (ES2025 24.2.4): the argument is any set-like (GetSetRecord: size, has, keys read once, in that order); the result is a
// new %Set% (no species). Which side is walked follows the spec (this set when it is not larger, else other.keys()),
// so the calls of other's has / keys / next are the ones V8 makes. -0 from other's keys becomes +0 (tsn2_coll_add).
typedef struct { TsnV obj; double size; TsnV has; TsnV keys; } TsnSetRec2;
static inline bool tsn2_setrec_fn(TsnV f, const char *name) {
  if (tsn2_iscallable(f)) return true;
  char b[64]; snprintf(b, sizeof b, "string \"%s\" is not a function", name);
  tsn2_raise(1 /* TSN2_E_TYPE */, b);
  return false;
}
TSN2_FN bool tsn2_setrec(TsnV o, TsnSetRec2 *r, const char *m) {
  if (!tsn2_isobj(o)) { char b[96]; snprintf(b, sizeof b, "Set.prototype.%s argument must be an object", m); tsn2_raise(1, b); return false; }
  r->obj = o;
  TsnV sz = tsn2_getk(o, tsn2_iname("size")); if (tsn2_pend) return false;
  double n = sz == TSN2_UNDEF ? NAN : tsn2_tonum(sz); if (tsn2_pend) return false;
  if (n != n) { tsn2_raise(1, "The .size property is NaN"); return false; }
  n = n < 0 ? ceil(n) : floor(n);   // ToIntegerOrInfinity (infinities stay)
  if (n < 0) { char b[64]; snprintf(b, sizeof b, "'%.0f' is an invalid size", n); tsn2_raise(2 /* TSN2_E_RANGE */, b); return false; }
  r->size = n;
  r->has = tsn2_getk(o, tsn2_iname("has")); if (tsn2_pend || !tsn2_setrec_fn(r->has, "has")) return false;
  r->keys = tsn2_getk(o, tsn2_iname("keys")); if (tsn2_pend || !tsn2_setrec_fn(r->keys, "keys")) return false;
  return true;
}
// GetIteratorFromMethod(other, keys): an iterator record (tsn2_iter_generic_step / tsn2_iter_close), undefined on a throw
TSN2_FN TsnV tsn2_setrec_iter(TsnSetRec2 *r) {
  TsnV it = tsn2_call(r->keys, r->obj, 0, NULL); if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_isobj(it)) { tsn2_raise(1, "Result of the keys method is not an object"); return TSN2_UNDEF; }
  TsnV next = tsn2_getk(it, tsn2_iname("next")); if (tsn2_pend || !tsn2_setrec_fn(next, "next")) return TSN2_UNDEF;
  TsnV rec = tsn2_iter_new(it, TSN2_IT_GENERIC);
  TsnV *sl = &TSN2_IT(rec)->keys; *sl = next; tsn2_wb(sl);
  return rec;
}
// ToBoolean(Call(other.has, other, « e »))
static inline bool tsn2_setrec_has(TsnSetRec2 *r, TsnV e) {
  TsnV a[1] = { e };
  TsnV v = tsn2_call(r->has, r->obj, 1, a);
  return !tsn2_pend && tsn2_truthy(v);
}
TSN2_FN TsnColl2 *tsn2_set_copy(TsnColl2 *c) {
  TsnColl2 *n = tsn2_coll_new(false, tsn2_set_proto);
  for (uint32_t e = c->first; e < c->used; e++) if (TSN2_CK(c, e) != TSN2_DELETED) tsn2_coll_add(n, TSN2_CK(c, e), TSN2_UNDEF);
  return n;
}
// op: 0 union, 1 intersection, 2 difference, 3 symmetricDifference, 4 isSubsetOf, 5 isSupersetOf, 6 isDisjointFrom
TSN2_FN TsnV tsn2_set_op(TsnV t, int argc, const TsnV *argv, int op) {
  static const char *names[] = { "union", "intersection", "difference", "symmetricDifference", "isSubsetOf", "isSupersetOf", "isDisjointFrom" };
  TsnColl2 *c = tsn2_this_coll(t, false, names[op]); if (!c) return TSN2_UNDEF;
  TsnSetRec2 r;
  if (!tsn2_setrec(TSN2_ARG(0), &r, names[op])) return TSN2_UNDEF;
  double size = c->live;
  if (op == 4 && size > r.size) return TSN2_FALSE;
  if (op == 5 && size < r.size) return TSN2_FALSE;
  // difference with this set not larger: the copy's elements as they were (the has calls do not change what is walked)
  if (op == 2 && size <= r.size) {
    TsnColl2 *res = tsn2_set_copy(c);
    for (uint32_t e = 0, n = res->used; e < n; e++) {
      TsnV k = TSN2_CK(res, e);
      if (k == TSN2_DELETED) continue;
      bool in = tsn2_setrec_has(&r, k); if (tsn2_pend) return TSN2_UNDEF;
      if (in) tsn2_coll_del(res, k);
    }
    return tsn2_ov((TsnObj2 *)res);
  }
  // walk this set by position, seeing what the has calls add or delete: intersection, isSubsetOf, isDisjointFrom (when
  // this set is not larger than the other)
  if (((op == 1 || op == 6) && size <= r.size) || op == 4) {
    TsnColl2 *res = op == 1 ? tsn2_coll_new(false, tsn2_set_proto) : NULL;
    if (!c->ep) tsn2_coll_epoch(c, NULL);
    TsnCollEp2 *ep = c->ep;
    for (uint32_t pos = c->first; ; ) {
      if (ep->next) pos = tsn2_coll_catchup(&ep, pos);
      if (pos >= c->used) break;
      TsnV e = TSN2_CK(c, pos++);
      if (e == TSN2_DELETED) continue;
      bool in = tsn2_setrec_has(&r, e); if (tsn2_pend) return TSN2_UNDEF;
      if (op == 1 && in) tsn2_coll_add(res, e, TSN2_UNDEF);
      else if (op == 4 && !in) return TSN2_FALSE;
      else if (op == 6 && in) return TSN2_FALSE;
    }
    return op >= 4 ? TSN2_TRUE : tsn2_ov((TsnObj2 *)res);
  }
  // walk other.keys()
  TsnV it = tsn2_setrec_iter(&r); if (tsn2_pend) return TSN2_UNDEF;
  TsnColl2 *res = op == 1 ? tsn2_coll_new(false, tsn2_set_proto) : op <= 3 ? tsn2_set_copy(c) : NULL;
  while (tsn2_iter_generic_step(it)) {
    TsnV k = TSN2_IT(it)->cur;
    switch (op) {
    case 0: tsn2_coll_add(res, k, TSN2_UNDEF); break;
    case 1: if (tsn2_coll_find(c, k) >= 0) tsn2_coll_add(res, k, TSN2_UNDEF); break;
    case 2: tsn2_coll_del(res, k); break;
    case 3: if (tsn2_coll_find(c, k) >= 0) tsn2_coll_del(res, k); else tsn2_coll_add(res, k, TSN2_UNDEF); break;
    case 5: if (tsn2_coll_find(c, k) < 0) { tsn2_iter_close(it); return tsn2_pend ? TSN2_UNDEF : TSN2_FALSE; } break;
    case 6: if (tsn2_coll_find(c, k) >= 0) { tsn2_iter_close(it); return tsn2_pend ? TSN2_UNDEF : TSN2_FALSE; } break;
    }
  }
  if (tsn2_pend) return TSN2_UNDEF;
  return op >= 4 ? TSN2_TRUE : tsn2_ov((TsnObj2 *)res);
}
TSN2_NATIVE(tsn2_setp_union) { TSN2_UNUSED; return tsn2_set_op(t, argc, argv, 0); }
TSN2_NATIVE(tsn2_setp_intersection) { TSN2_UNUSED; return tsn2_set_op(t, argc, argv, 1); }
TSN2_NATIVE(tsn2_setp_difference) { TSN2_UNUSED; return tsn2_set_op(t, argc, argv, 2); }
TSN2_NATIVE(tsn2_setp_symdiff) { TSN2_UNUSED; return tsn2_set_op(t, argc, argv, 3); }
TSN2_NATIVE(tsn2_setp_subset) { TSN2_UNUSED; return tsn2_set_op(t, argc, argv, 4); }
TSN2_NATIVE(tsn2_setp_superset) { TSN2_UNUSED; return tsn2_set_op(t, argc, argv, 5); }
TSN2_NATIVE(tsn2_setp_disjoint) { TSN2_UNUSED; return tsn2_set_op(t, argc, argv, 6); }

TSN2_FN TSN2_RCOLD void tsn2_coll_init(void) {
  tsn2_map_proto = tsn2_new_plain(16); tsn2_set_proto = tsn2_new_plain(16); tsn2_colliter_proto = tsn2_new_plain(4);
  tsn2_map_root = tsn2_hc_newroot(1, TSN2_K_MAP, tsn2_map_proto);
  tsn2_set_root = tsn2_hc_newroot(1, TSN2_K_SET, tsn2_set_proto);
  tsn2_colliter_root = tsn2_hc_newroot(1, TSN2_K_COLLITER, tsn2_colliter_proto);
  tsn2_defn(tsn2_colliter_proto, "next", tsn2_colliter_next);
  tsn2_setiter_proto = tsn2_new_plain(4);
  tsn2_setiter_root = tsn2_hc_newroot(1, TSN2_K_COLLITER, tsn2_setiter_proto);
  tsn2_defn(tsn2_setiter_proto, "next", tsn2_colliter_next);
  tsn2_reiter_proto = tsn2_new_plain(4);
  tsn2_reiter_root = tsn2_hc_newroot(1, TSN2_K_COLLITER, tsn2_reiter_proto);
  tsn2_defn(tsn2_reiter_proto, "next", tsn2_colliter_next);
  if (tsn2_grp_coll) tsn2_grp_coll();
}
// the Map / Set group (src/emit_c.rs group_inits): their methods and constructors (the prototypes and classes are made
// above for the runtime's own uses)
TSN2_FN TSN2_RCOLD void tsn2_coll_grp(void) {
  TsnObj2 *m = tsn2_map_proto;
  (tsn2_defn)(m, "get", tsn2_mapp_get); (tsn2_defn)(m, "set", tsn2_mapp_set); (tsn2_defn)(m, "has", tsn2_mapp_has);
  (tsn2_defn)(m, "delete", tsn2_mapp_delete); (tsn2_defn)(m, "clear", tsn2_mapp_clear); (tsn2_defn)(m, "forEach", tsn2_mapp_foreach);
  (tsn2_defn)(m, "keys", tsn2_mapp_keys); (tsn2_defn)(m, "values", tsn2_mapp_values); (tsn2_defn)(m, "entries", tsn2_mapp_entries);
  TsnObj2 *s = tsn2_set_proto;
  (tsn2_defn)(s, "add", tsn2_setp_add); (tsn2_defn)(s, "has", tsn2_setp_has); (tsn2_defn)(s, "delete", tsn2_setp_delete);
  (tsn2_defn)(s, "clear", tsn2_setp_clear); (tsn2_defn)(s, "forEach", tsn2_setp_foreach);
  (tsn2_defn)(s, "values", tsn2_setp_values); (tsn2_defn)(s, "keys", tsn2_setp_values); (tsn2_defn)(s, "entries", tsn2_setp_entries);
  (tsn2_defn)(s, "union", tsn2_setp_union); (tsn2_defn)(s, "intersection", tsn2_setp_intersection); (tsn2_defn)(s, "difference", tsn2_setp_difference);
  (tsn2_defn)(s, "symmetricDifference", tsn2_setp_symdiff); (tsn2_defn)(s, "isSubsetOf", tsn2_setp_subset);
  (tsn2_defn)(s, "isSupersetOf", tsn2_setp_superset); (tsn2_defn)(s, "isDisjointFrom", tsn2_setp_disjoint);
  tsn2_def_acc(tsn2_ov(m), tsn2_sv(tsn2_iname("size")), tsn2_closure(tsn2_mapp_size, "get size", 0, NULL), false, TSN2_A_NOENUM);
  tsn2_def_acc(tsn2_ov(s), tsn2_sv(tsn2_iname("size")), tsn2_closure(tsn2_setp_size, "get size", 0, NULL), false, TSN2_A_NOENUM);
  TsnV mc = tsn2_native_ctor("Map", tsn2_map_call, tsn2_map_ctor), sc = tsn2_native_ctor("Set", tsn2_set_call, tsn2_set_ctor);
  tsn2_defv(tsn2_o(mc), "prototype", tsn2_ov(m), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_o(sc), "prototype", tsn2_ov(s), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(m, "constructor", mc, TSN2_A_NOENUM); tsn2_defv(s, "constructor", sc, TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "Map", mc, TSN2_A_NOENUM); tsn2_defv(tsn2_global, "Set", sc, TSN2_A_NOENUM);
}
// GC tracers (rt/tsn2_gc.h): the entry arrays are value blocks, the index a raw block
TSN2_FN void tsn2_coll_trace(void *p) {
  TsnColl2 *c = (TsnColl2 *)p;
  tsn2_visit_inline((TsnObj2 *)c, 1);
  tsn2_visit_p((void **)(void *)&c->keys); tsn2_visit_p((void **)(void *)&c->idx); tsn2_visit_p((void **)(void *)&c->ep);
}
TSN2_FN void tsn2_colliter_trace(void *p) { TsnCollIter2 *it = (TsnCollIter2 *)p; tsn2_visit_inline((TsnObj2 *)it, 1); tsn2_visit_p((void **)(void *)&it->c); tsn2_visit_p((void **)(void *)&it->ep); }
TSN2_GC_KIND(TSN2_K_MAP, tsn2_coll_trace)
TSN2_GC_KIND(TSN2_K_SET, tsn2_coll_trace)
TSN2_GC_KIND(TSN2_K_COLLITER, tsn2_colliter_trace)

// A stack iterator cannot be exposed to a custom @@iterator or next.
// Check values, too: replacing a data property need not change its shape.
typedef struct TsnIterMethods2 {
  TsnHC2 *hc, *parent;
  uint32_t iter, next;
  TsnV iter_fn, next_fn;
} TsnIterMethods2;
TSN2_VAR TsnIterMethods2 tsn2_coll_methods[2];
static inline bool tsn2_colliter_plain(bool map) {
  TsnObj2 *p = map ? tsn2_colliter_proto : tsn2_setiter_proto;
  const TsnIterMethods2 *m = &tsn2_coll_methods[map];
  return p->hc == m->hc && p->s[m->next] == m->next_fn &&
         p->hc->proto->hc == m->parent && p->hc->proto->s[m->iter] == m->iter_fn;
}

// `for (x of m.keys())` (and values / entries; destructuring too) where that call's only use is the iteration record in the
// frame (src/lir_iter.rs, OOp::IterHereKV): when m is a Map / Set without own properties whose prototype's method is a
// built-in iterator method (a data property), the Map / Set Iterator goes into the frame's buffer `k` (TSN2_KV_WORDS words)
// instead of the heap — only the record holds it until IteratorClose (tsn2_iter_lib.h), and the collector sees its map and
// epoch through the conservative scan of the frame. Otherwise the method is called as `m.keys()` would, and the record
// made from its result. Cache only the factory slot. A write to an existing data property may leave both
// the class and prototype epoch unchanged, so recheck its value at each call.
#define TSN2_KV_WORDS 8
typedef struct TsnKVC2 { TsnHC2 *h, *ph; uint64_t ep; int slot; TsnStr2 *k; TsnIC2 ic; } TsnKVC2;
TSN2_FN TsnV tsn2_get_iterator_kv_at(TsnIter2 *it, uint64_t *k, TsnV o, const char *name, TsnKVC2 *c) {
  if (tsn2_isobj(o)) {
    TsnObj2 *ob = tsn2_o(o); TsnHC2 *h = ob->hc;
    bool map = h->kind == TSN2_K_MAP;
    if (map || h->kind == TSN2_K_SET) {
      TsnObj2 *p = map ? tsn2_map_proto : tsn2_set_proto;
      if (h != c->h || p->hc != c->ph || c->ep != tsn2_proto_epoch) {
        if (!c->k) c->k = tsn2_iname(name);
        c->h = h; c->ph = p->hc; c->ep = tsn2_proto_epoch; c->slot = -1;
        if (h->proto == p && !h->nkeys && !((h->oflags | p->hc->oflags) & TSN2_HC_DICT)) {
          int i = tsn2_hc_find(p->hc, c->k);
          if (i >= 0 && !(tsn2_hc_attr(p->hc, (uint32_t)i) & TSN2_A_ACC)) c->slot = i;
        }
      }
      int kind = -1;
      if (c->slot >= 0 && tsn2_colliter_plain(map)) {
        TsnV f = *tsn2_slot(p, (uint32_t)c->slot);
        if (tsn2_isfn(f)) {
          TsnCode2 fc = ((TsnFn2 *)tsn2_o(f))->code;
          kind = map ? (fc == tsn2_mapp_keys ? 0 : fc == tsn2_mapp_values ? 1 : fc == tsn2_mapp_entries ? 2 : -1)
                     : (fc == tsn2_setp_values ? 1 : fc == tsn2_setp_entries ? 2 : -1);
        }
      }
      if (kind >= 0) {
        TsnColl2 *cl = (TsnColl2 *)ob;
        if (!cl->ep) tsn2_coll_epoch(cl, NULL);
        k[1] = (uint64_t)(sizeof(TsnCollIter2) / 8) | ((uint64_t)TSN2_GK_OBJ << 32) | (0x57ACull << 48);   // (tsn2_stk.h TSN2_STK_HDR)
        TsnCollIter2 *ci = (TsnCollIter2 *)(void *)(k + 2);
        ci->hc = cl->st == 1 ? tsn2_setiter_root : tsn2_colliter_root; ci->s0 = TSN2_UNDEF; ci->c = cl; ci->pos = cl->first; ci->kind = kind; ci->ep = cl->ep;
        TsnV r = tsn2_iter_init(it, tsn2_ov((TsnObj2 *)ci), TSN2_IT_COLL);
        it->stk = TSN2_IT_STK_KV;
        return r;
      }
    }
  }
  if (!c->k) c->k = tsn2_iname(name);
  TsnV r = tsn2_call_method(o, c->k, &c->ic, 0, NULL);
  if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_get_iterator_at(it, r);
}
_Static_assert(sizeof(TsnCollIter2) + 16 <= TSN2_KV_WORDS * 8, "TSN2_KV_WORDS");
#endif
