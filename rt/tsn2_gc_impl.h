// tsn2_gc_impl.h — the v2 collector, part 2: free lists and holes, conservative stack scan, precise tracing by object
// layout, minor (young ranges) and major (whole heap) mark-sweep, heap verification, stress mode. Included by tsn2.h after
// the object model. Design and contract: tsn2_gc.h, docs/REPORT-v2gc.md.
//
// Environment:
//   TSN2_GC_STRESS=N   collect every N allocations (every 16th of those a major collection) and verify the heap after
//                      each major collection and every 16th minor one; freed memory is filled with a poison pattern, so a use of a block the collector did not see
//                      (a GC pointer held only in malloc'd memory) reads garbage instead of the old value
//   TSN2_GC_VERIFY=1   verify the heap after each collection without stress
//   TSN2_GC_NURSERY=B  minor collection after B bytes allocated (default: from 1 MiB, growing with the old space); the sizes here
//                      take a K / M / G suffix (256M, 256MB, 256MiB: 256 MiB)
//   TSN2_GC_OLD_MIN=B  the heap may grow to max(B, 2 x the live bytes after the last major collection) before the next
//                      major collection (default 8 MiB)
//   TSN2_GC_GROWTH=F   the next major collection when the old bytes exceed F x the live bytes after the last one (default 2)
//   TSN2_GC_STATS=1    print collection statistics to stderr at exit (2: and what was allocated, by layout: tsn2_gchist.h)
//   TSN2_GC_IDLE=0     do not give memory back while the program waits (tsn2_gc_idle.h)
//   TSN2_GC=0          never collect (allocation only)
#ifndef TSN2_GC_IMPL_H
#define TSN2_GC_IMPL_H
#include <sys/resource.h>
#ifdef __APPLE__
#include <mach-o/getsect.h>
#include <mach-o/ldsyms.h>
#include <setjmp.h>
#include <unistd.h>
#endif

#define TSN2_PTRMASK 0x0000FFFFFFFFFFFFull
#define TSN2_POISON 0xDBDBDBDBDBDBDBDBull   // freed memory and unwritten tsn2_alloc_noinit payloads under verification
#ifdef TSN2_GC_PHASES
TSN2_VAR uint64_t tsn2_gc_cnt[12];   // (TSN2_GC_STATS: the `gc: counts` line) young ranges, minor free runs (<128 B, <1 KiB, more), releases, holes from
                                     // lists / small blocks / the top, hole bytes, retired small rests, listed rests, released bytes
#define TSN2_CNT(i, n) (tsn2_gc_cnt[i] += (n))
#else
#define TSN2_CNT(i, n) ((void)0)
#endif

TSN2_FN void tsn2_gc_die(const char *m) { tsn2_flush(); fprintf(stderr, "tsn: gc: %s\n", m); abort(); }
static inline bool tsn2_gc_isheap(const void *p) { return tsn2_gc_isold(p) || tsn2_gc_isnursery(p); }
TSN2_FN uint64_t tsn2_gc_ns(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return (uint64_t)t.tv_sec * 1000000000u + (uint64_t)t.tv_nsec; }

TSN2_FN void *tsn2_gc_map(size_t n) {
#ifndef MAP_ANONYMOUS
#define MAP_ANONYMOUS MAP_ANON
#endif
#ifndef MAP_NORESERVE
#define MAP_NORESERVE 0
#endif
  void *p = mmap(NULL, n, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
  if (p == MAP_FAILED) tsn2_gc_die("cannot reserve the heap");
  return p;
}
// a size from the environment: bytes, or with a K / M / G suffix (KB, MiB, ... too: TSN2_GC_NURSERY=256MB is 256 MiB, not 256 bytes)
TSN2_FN size_t tsn2_gc_envsize(const char *n, size_t def) {
  const char *e = getenv(n); if (!e) return def;
  char *end; unsigned long long v = strtoull(e, &end, 10);
  switch (*end | 0x20) { case 'k': v <<= 10; break; case 'm': v <<= 20; break; case 'g': v <<= 30; break; default: break; }
  return v > 0 ? (size_t)v : def;
}
TSN2_VAR bool tsn2_turn_on, tsn2_turn_pend, tsn2_turn_miss;   // minor collections at turn boundaries (tsn2_gc_turn, below)
#ifdef TSN2_EMBED
// Completed host calls that allocated since the previous collection.
TSN2_VAR uint64_t tsn2_embed_last_total;
TSN2_VAR uint32_t tsn2_embed_entries;
#endif
TSN2_VAR size_t tsn2_nursery_max;   // the nursery size TSN2_GC_NURSERY fixes, or 0
TSN2_VAR size_t tsn2_gc_next_span, tsn2_gc_idle_span;   // heap span (hi - lo) triggers for major / idle-major collection
TSN2_VAR size_t tsn2_gc_next_pin_pages, tsn2_gc_idle_pin_pages;   // dynamic pinned-nursery-page thresholds for major / idle-major GC
TSN2_VAR void *tsn2_gc_big_tail[TSN2_NBIN];             // tail pointers for big[] so high-address blocks go to the back
TSN2_VAR size_t tsn2_gc_mid_bytes;                      // free bytes in large-buffer bins [TSN2_MID_LO, TSN2_MID_HI) (32..256 KiB)
#define TSN2_MID_LO 20u                                 // tsn2_bin(4096)  = 32 KiB
#define TSN2_MID_HI 32u                                 // tsn2_bin(32768) = 256 KiB
#define TSN2_MID_CAP (16u << 20)                        // drain 32..256 KiB bins before carving >= 256 KiB once surplus exceeds 16 MiB
// Transparent huge pages: reserve MADV_HUGEPAGE for the contiguous dedicated nursery so transient churn runs on 2 MiB
// pages with minimal TLB/page-fault overhead; keep old space under MADV_NOHUGEPAGE so 4 KiB interior page releases
// return RSS cleanly without khugepaged re-collapsing fragmented runs. While idle, nursery also switches to NOHUGEPAGE
// so free nursery pages can be released cleanly. TSN2_GC_THP=0 disables THP everywhere.
TSN2_VAR bool tsn2_thp_on, tsn2_nur_thp_on, tsn2_thp_off, tsn2_old_frag;
TSN2_FN void tsn2_gc_old_thp(bool on) {
  if (tsn2_thp_off || tsn2_thp_on == on) return;
  tsn2_thp_on = on;
#ifdef MADV_HUGEPAGE
  madvise(tsn2_gc.lo, TSN2_HEAP_RESERVE, on ? MADV_HUGEPAGE : MADV_NOHUGEPAGE);
#endif
}
TSN2_FN void tsn2_gc_nur_thp(bool on) {
  if (tsn2_thp_off || !tsn2_gc.nlo || tsn2_nur_thp_on == on) return;
  tsn2_nur_thp_on = on;
#ifdef MADV_HUGEPAGE
  madvise(tsn2_gc.nlo, tsn2_gc.nreserve, on ? MADV_HUGEPAGE : MADV_NOHUGEPAGE);
#endif
}
TSN2_FN void tsn2_gc_thp(bool on) {
  if (!on) { tsn2_gc_old_thp(false); tsn2_gc_nur_thp(false); }
  else {
    tsn2_gc_nur_thp(true);
    // Keep unfragmented old space on THP so >= 32 KiB buffers & dense promotion get 2 MiB pages; switch old space
    // to MADV_NOHUGEPAGE only once fragmented (`tsn2_old_frag`) so 4 KiB page releases stay un-collapsed.
    if (!tsn2_old_frag) tsn2_gc_old_thp(true);
  }
}
TSN2_FN TSN2_RCOLD void tsn2_gc_init(void) {
  tsn2_gc.inited = 1;
  // the nursery (bytes allocated between minor collections): TSN2_GC_NURSERY fixes it; by default it starts at 1 MiB
  // and doubles at each minor collection up to tsn2_nursery_cap (REPORT-v2gc round 2 item 4), so a short run (--version) does not
  // carry 16 MiB of garbage and an allocating program reaches the full size after 4 minor collections
  tsn2_gc.young_budget = tsn2_gc_envsize("TSN2_GC_NURSERY", 1u << 20);
  tsn2_nursery_max = getenv("TSN2_GC_NURSERY") ? tsn2_gc.young_budget : 0;   // 0: tsn2_nursery_cap
  { const char *g = getenv("TSN2_GC"); tsn2_gc.inhibit = g && g[0] == '0'; }   // TSN2_GC=0: never collect
  const char *e = getenv("TSN2_GC_STRESS");
  tsn2_gc.stress = e ? atol(e) : 0;
  e = getenv("TSN2_GC_VERIFY");
  tsn2_gc.verify = tsn2_gc.stress > 0 || (e && *e && *e != '0');
  tsn2_gc.lo = tsn2_gc.hi = tsn2_gc.fresh = (char *)tsn2_gc_map(TSN2_HEAP_RESERVE);
  { const char *t = getenv("TSN2_GC_THP"); tsn2_thp_off = t && t[0] == '0'; }
#ifndef TSN2_ESC
  {
    size_t nres = TSN2_NURSERY_DEF_RESERVE;
    if (tsn2_nursery_max && tsn2_nursery_max * 2 > nres)
      nres = (tsn2_nursery_max * 2 + (2u << 20) - 1) & ~(size_t)((2u << 20) - 1);
    tsn2_gc.nlo = tsn2_gc.nhi = tsn2_gc.nfresh = (char *)tsn2_gc_map(nres);
    tsn2_gc.nreserve = nres;
    tsn2_gc.nnpages = nres >> TSN2_NPAGE_SHIFT;
    tsn2_gc.npage = (uint8_t *)tsn2_gc_map(tsn2_gc.nnpages);
    tsn2_gc.nstarts = (uint64_t *)tsn2_gc_map(nres >> 6);
  }
  tsn2_gc_nur_thp(true);
  tsn2_gc_old_thp(true);
#else
  tsn2_gc_old_thp(true);
#endif
  tsn2_gc.cards = (uint8_t *)tsn2_gc_map(TSN2_HEAP_RESERVE >> TSN2_CARD_SHIFT);
  tsn2_gc.starts = (uint64_t *)tsn2_gc_map(TSN2_HEAP_RESERVE >> 6);
  tsn2_gc.ymap = (uint8_t *)tsn2_gc_map(TSN2_HEAP_RESERVE >> 12);
  e = getenv("TSN2_GC_STATS");
  tsn2_gc.stats = e ? atoi(e) : 0;   // (2: the allocation histogram too, tsn2_gchist.h)
  if (tsn2_gc.stats) tsn2_gc.ns_start = tsn2_gc_ns();
  tsn2_gc.old_min = tsn2_gc_envsize("TSN2_GC_OLD_MIN", 8u << 20);
  tsn2_gc.next_major = tsn2_gc.old_min;
  tsn2_gc_next_span = tsn2_gc_idle_span = tsn2_gc.old_min * 4;
  tsn2_gc_next_pin_pages = (16u << 20) >> TSN2_NPAGE_SHIFT;
  tsn2_gc_idle_pin_pages = (4u << 20) >> TSN2_NPAGE_SHIFT;
  { const char *g = getenv("TSN2_GC_GROWTH"); tsn2_gc.growth = g && atof(g) > 1 ? atof(g) : 2.0; }
  tsn2_gc.epoch = 1;
  tsn2_gc.reloc_seq = 1;
  tsn2_gc.reloc_major_seq = 1;
  if (!tsn2_gc.stack_base) tsn2_gc.stack_base = (char *)__builtin_frame_address(0);   // no main of ours: best effort
}

// ---- block starts bitmap, free lists, holes, nursery pages & dense promotion cursor ----
static inline size_t tsn2_gi(const char *h) { return (size_t)(h - tsn2_gc.lo) >> 3; }
static inline void tsn2_start_clr(const char *h) { size_t g = tsn2_gi(h); tsn2_gc.starts[g >> 6] &= ~(1ull << (g & 63)); }
static inline size_t tsn2_ngi(const char *h) { return (size_t)(h - tsn2_gc.nlo) >> 3; }
TSN2_FN void tsn2_nstarts_clear(const char *a, const char *b) {
  size_t g0 = tsn2_ngi(a), g1 = tsn2_ngi(b);
  if (g0 >= g1) return;
  size_t w0 = g0 >> 6, w1 = (g1 - 1) >> 6;
  uint64_t m0 = ~0ull << (g0 & 63), m1 = ((g1 & 63) ? (1ull << (g1 & 63)) - 1 : ~0ull);
  if (w0 == w1) { tsn2_gc.nstarts[w0] &= ~(m0 & m1); return; }
  tsn2_gc.nstarts[w0] &= ~m0;
  if (w1 > w0 + 1) memset(&tsn2_gc.nstarts[w0 + 1], 0, (w1 - w0 - 1) * 8);
  tsn2_gc.nstarts[w1] &= ~m1;
}
// Header of the nursery block containing address `a` (NULL if none). Every active/pinned nursery page span has a
// start bit at its beginning and every <= TSN2_NCHUNK_BYTES inside active runs, so walking is bounded by 32 KiB.
TSN2_FN char *tsn2_nblock_at(const char *a) {
  size_t g = tsn2_ngi(a), w = g >> 6;
  uint64_t m = tsn2_gc.nstarts[w] & (((g & 63) == 63) ? ~0ull : ((1ull << ((g & 63) + 1)) - 1));
  while (!m) { if (!w) return NULL; m = tsn2_gc.nstarts[--w]; }
  char *h = tsn2_gc.nlo + ((w * 64 + 63 - (size_t)__builtin_clzll(m)) << 3);
  char *lim = tsn2_gc.nlo + tsn2_gc.nreserve;
  for (;;) {
    char *e = h + ((size_t)((TsnGcHdr2 *)(void *)h)->words + 1) * 8;
    if (e > a) return h;
    if (e >= lim || e <= h) return NULL;
    h = e;
    tsn2_nstart_set(h);
    tsn2_gc.n_walk++;
  }
}
TSN2_FN void tsn2_gc_pin_interior(const void *p) {
  if (!p || !tsn2_gc_isnursery(p)) return;
  char *h = tsn2_nblock_at((const char *)p);
  if (h && ((TsnGcHdr2 *)(void *)h)->kind != TSN2_GK_FREE) ((TsnGcHdr2 *)(void *)h)->mark |= TSN2_M_PIN;
}
#define TSN2_M_NCONS 32u   // nursery block already recorded in tsn2_gc.ncons[] for Phase 1 pre-pinning
TSN2_FN void tsn2_gc_note_cons(void *p) {
  if (!p || !tsn2_gc_isheap(p)) return;
  TsnGcHdr2 *hd = TSN2_HDR(p);
  if (tsn2_gc_isnursery(p)) hd->mark |= TSN2_M_PIN;
  if (hd->mark & TSN2_M_NCONS) return;
  hd->mark |= TSN2_M_NCONS;
  if (tsn2_gc.nncons == tsn2_gc.cncons) {
    tsn2_gc.cncons = tsn2_gc.cncons ? tsn2_gc.cncons * 2 : 64;
    tsn2_gc.ncons = (void **)realloc(tsn2_gc.ncons, sizeof(void *) * tsn2_gc.cncons);
    if (!tsn2_gc.ncons) tsn2_oom();
  }
  tsn2_gc.ncons[tsn2_gc.nncons++] = p;
}
TSN2_FN void tsn2_gc_note_cons_interior(const void *p) {
  if (!p || !tsn2_gc_isnursery(p)) return;
  size_t pg = (size_t)((const char *)p - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
  if (tsn2_gc.npage[pg] == 2) return;   // already quarantined: Phase 1 scans all quarantined CONS/GEN blocks
  char *h = tsn2_nblock_at((const char *)p);
  if (h && ((TsnGcHdr2 *)(void *)h)->kind != TSN2_GK_FREE) tsn2_gc_note_cons(h + 8);
}
// header of the block containing heap address a (blocks tile [lo, hi) while the collector runs).
// Start bits are exact for old and free blocks. Blocks bumped through a hole since the last collection have none (the
// fast path does not set them; the sweep sets them for the survivors: REPORT-v2gc round 3 item 3), but every bit that is
// set is a true block start and each young range begins with one, so the nearest bit at or below a is a block start
// from which the headers are walked forward (at most one hole, <= 64 KiB, for a pointer into the young space), setting
// the bits it passes (true starts; a dead block's bit is cleared with its run by the sweep).
TSN2_FN char *tsn2_block_at(const char *a) {
  size_t g = tsn2_gi(a), w = g >> 6;
  uint64_t m = tsn2_gc.starts[w] & (((g & 63) == 63) ? ~0ull : ((1ull << ((g & 63) + 1)) - 1));
  while (!m) m = tsn2_gc.starts[--w];
  char *h = tsn2_gc.lo + ((w * 64 + 63 - (size_t)__builtin_clzll(m)) << 3);
  for (;;) {   // (the starts walked over are recorded: the next lookup into this hole is short)
    char *e = h + ((size_t)((TsnGcHdr2 *)(void *)h)->words + 1) * 8;
    if (e > a) return h;
    h = e;
    tsn2_start_set(h);
    tsn2_gc.n_walk++;
  }
}
// the list of free blocks of g >= TSN2_NBUCKET (2^7) granules: a quarter of a power of two each
static inline unsigned tsn2_bin(size_t g) {
  unsigned e = 63 - (unsigned)__builtin_clzll((unsigned long long)g), b = (e - 7) * 4 + (unsigned)((g >> (e - 2)) & 3);
  return b < TSN2_NBIN ? b : TSN2_NBIN - 1;
}
// format [h, h + g granules) as a free block and put it on its list (a block below TSN2_HOLE_MIN is never taken — too
// small to bump through —: it stays formatted, unlisted, until a sweep joins it with a neighbour)
TSN2_FN void tsn2_free_put(char *h, size_t g) {
  TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
  hd->words = (uint32_t)(g - 1); hd->kind = TSN2_GK_FREE; hd->mark = 0;
  tsn2_start_set(h);
  if (g < TSN2_HOLE_MIN) return;
  void **link = (void **)(void *)(h + 8);
  if (g < TSN2_NBUCKET) { tsn2_gc.smallg += g; *link = tsn2_gc.bucket[g]; tsn2_gc.bucket[g] = h; tsn2_gc.bktmap[g >> 6] |= 1ull << (g & 63); }
  else {
    unsigned b = tsn2_bin(g);
    if (b >= TSN2_MID_LO && b < TSN2_MID_HI) tsn2_gc_mid_bytes += g * 8;
    if (!tsn2_gc.big[b]) { *link = NULL; tsn2_gc.big[b] = tsn2_gc_big_tail[b] = h; tsn2_gc.bigmap[b >> 6] |= 1ull << (b & 63); }
    else if (h < (char *)tsn2_gc.big[b]) { *link = tsn2_gc.big[b]; tsn2_gc.big[b] = h; }
    else { *link = NULL; *(void **)(void *)((char *)tsn2_gc_big_tail[b] + 8) = h; tsn2_gc_big_tail[b] = h; }
  }
}
// the first block of bucket[g], which is not empty
// (The link is in the block, which nothing has read since the sweep that freed it: the next block of the list is fetched
// while this one is used, so the next take of this size — holes are taken from one list in a row — finds it in the cache.
// yaml spent 7.5 % of its time waiting for that load; REPORT-v2bun round 4.)
static inline char *tsn2_bucket_take(size_t g) {
  char *h = (char *)tsn2_gc.bucket[g];
  if (g >= TSN2_HOLE_MIN) tsn2_gc.smallg -= g;
  if (!(tsn2_gc.bucket[g] = *(void **)(void *)(h + 8))) tsn2_gc.bktmap[g >> 6] &= ~(1ull << (g & 63));
  else __builtin_prefetch((char *)tsn2_gc.bucket[g] + 8, 1);
  return h;
}
// the first list at or after b that is not empty (TSN2_NBIN: none)
static inline unsigned tsn2_bin_next(unsigned b) {
  for (unsigned w = b >> 6; w < TSN2_NBIN / 64; w++) {
    uint64_t m = tsn2_gc.bigmap[w];
    if (w == b >> 6) m &= ~0ull << (b & 63);
    if (m) return w * 64 + (unsigned)__builtin_ctzll(m);
  }
  return TSN2_NBIN;
}
// take the block *pp, a link of list b, off it
static inline char *tsn2_bin_unlink(unsigned b, void **pp) {
  char *h = (char *)*pp;
  if (b >= TSN2_MID_LO && b < TSN2_MID_HI) tsn2_gc_mid_bytes -= ((size_t)((TsnGcHdr2 *)(void *)h)->words + 1) * 8;
  *pp = *(void **)(void *)(h + 8);
  if (!*pp) {
    if (pp == &tsn2_gc.big[b]) { tsn2_gc_big_tail[b] = NULL; tsn2_gc.bigmap[b >> 6] &= ~(1ull << (b & 63)); }
    else tsn2_gc_big_tail[b] = (char *)pp - 8;
  } else __builtin_prefetch((char *)*pp + 8, 1);   // (as tsn2_bucket_take)
  return h;
}
// a block of at least g granules of a list in [from, limit) (NULL: none found). In g's own list some are too small: the
// first 32 are looked at first; if none fits, a larger bin is tried; if no larger bin exists (only alternative is extending
// the heap via top_take), the rest of g's own list is searched so fitting blocks are never stranded behind smaller ones.
static inline char *tsn2_bin_take_lim(size_t g, unsigned from, unsigned limit) {
  unsigned own = g < TSN2_NBUCKET ? 0 : tsn2_bin(g), b = tsn2_bin_next(from > own ? from : own);
  if (b >= limit) return NULL;
  if (b == own && g > TSN2_NBUCKET) {
    void **pp = &tsn2_gc.big[b];
    for (int n = 0; n < 32 && *pp; n++, pp = (void **)(void *)((char *)*pp + 8))
      if ((size_t)((TsnGcHdr2 *)*pp)->words + 1 >= g) return tsn2_bin_unlink(b, pp);
    unsigned next = tsn2_bin_next(b + 1);
    if (next < limit) return tsn2_bin_unlink(next, &tsn2_gc.big[next]);
    for (; *pp; pp = (void **)(void *)((char *)*pp + 8))
      if ((size_t)((TsnGcHdr2 *)*pp)->words + 1 >= g) return tsn2_bin_unlink(b, pp);
    return NULL;
  }
  return b < limit ? tsn2_bin_unlink(b, &tsn2_gc.big[b]) : NULL;
}
static inline char *tsn2_bin_take(size_t g, unsigned from) { return tsn2_bin_take_lim(g, from, TSN2_NBIN); }
TSN2_FN char *tsn2_top_take(size_t g) {
  char *h = tsn2_gc.hi;
  if ((size_t)(h - tsn2_gc.lo) + g * 8 > TSN2_HEAP_RESERVE) { tsn2_flush(); fputs("tsn: out of memory\n", stderr); exit(134); }
  tsn2_gc.hi = h + g * 8;
  tsn2_start_set(h);
  return h;
}
// a free block of exactly g granules for a medium allocation (1..32 KiB) that did not fit in the active bump hole:
// prefer 1..32 KiB bins, drain 32..256 KiB whenever mid_bytes exceeds TSN2_MID_CAP BEFORE carving >=256 KiB blocks,
// then >=256 KiB coalesced blocks, then remaining 32..256 KiB, else top_take.
TSN2_FN char *tsn2_med_take(size_t g) {
  char *h = tsn2_bin_take_lim(g, 0, TSN2_MID_LO);
  if (!h && tsn2_gc_mid_bytes > TSN2_MID_CAP) h = tsn2_bin_take_lim(g, TSN2_MID_LO, TSN2_MID_HI);
  if (!h) h = tsn2_bin_take(g, TSN2_MID_HI);
  if (!h) h = tsn2_bin_take_lim(g, TSN2_MID_LO, TSN2_MID_HI);
  if (!h) return tsn2_top_take(g);
  size_t have = (size_t)((TsnGcHdr2 *)(void *)h)->words + 1;
  if (have > g) tsn2_free_put(h + g * 8, have - g);
  return h;
}
// a free block of exactly g granules (header address; its starts bit is set, the header is the caller's to write)
TSN2_FN char *tsn2_old_take(size_t g) {
  if (g < TSN2_NBUCKET && tsn2_gc.bucket[g]) return tsn2_bucket_take(g);
  char *h = tsn2_bin_take(g, 0);
  if (!h) return tsn2_top_take(g);
  size_t have = (size_t)((TsnGcHdr2 *)(void *)h)->words + 1;
  if (have > g) tsn2_free_put(h + g * 8, have - g);
  return h;
}
// a free run of at least g granules to bump through: a free block of 16 KiB or the next larger size there is (a large one is
// split), else of 8 KiB, ... else of 1 KiB, else fresh memory at the top, or the largest small one that fits when the small
// ones add up to more than half the old blocks (at most 32 MiB) and 4 MiB. (Objects bumped through holes of a few hundred bytes are scattered over
// the heap, every hole is a trip through the slow path, and its cards are shared with old blocks that a minor collection
// must trace: yaml is 8 % faster with this much left unused, and the heap is no larger; 20 % with all of it, for twice the memory.) (Large ones
// first: fewer runs, fewer trips through the slow path; minisearch is 16 % faster than with small ones first. But not from
// 32 KiB up: a hole's 32 KiB come back from the sweep a little smaller, so holes were cut from the freed blocks of large
// objects instead, whose successors then extended the heap: a server reading into 64 KiB buffers grew by 1 MiB a second
// until the next major collection.) Returns its start; *have = its granules.
// Small bump holes are capped at TSN2_HOLE_MAX = 4095 granules (32760 B, bin 19) so they NEVER land in bin 20 alongside
// large blocks (>= 32 KiB, >= 4096 granules). That cleanly separates small-hole bins (0..19) from large-block bins (20..127).
#define TSN2_HOLE_MAX (TSN2_HOLE_GRANULES - 1)
// a free run of at least g granules to bump through: prefer 4..32 KiB holes (bins 8..19, largest octave first), then
// 1..4 KiB holes (bins 0..7, largest octave first), then cut a hole from >=256 KiB coalesced blocks (bins 32..127, leaving
// >=224 KiB intact for large allocations). Medium large-object bins (32..256 KiB, bins 20..31) are protected from small-hole
// shredding unless they accumulate a large surplus beyond spare + 8 MiB, preventing I/O buffer / large-string span ratchets.
TSN2_FN char *tsn2_hole_take(size_t g, size_t *have) {
  size_t want = g > TSN2_HOLE_MAX ? g : TSN2_HOLE_MAX;
  unsigned b_4k = tsn2_bin(TSN2_HOLE_GRANULES / 8);   // bin 8 (4 KiB)
  size_t spare = (tsn2_gc.used - tsn2_gc.young_bytes) / 2;
  if (spare > 32u << 20) spare = 32u << 20;
  char *h = NULL;
  if (g < TSN2_NBUCKET) {
    uint64_t m = tsn2_gc.bigmap[0] & (((1ull << TSN2_MID_LO) - 1) & ~((1ull << b_4k) - 1));   // 4 KiB .. < 32 KiB (bins 8..19)
    unsigned b = TSN2_NBIN;
    if (m) { unsigned o = (63 - (unsigned)__builtin_clzll(m)) & ~3u; b = o + (unsigned)__builtin_ctzll(m >> o); }
    else if ((m = tsn2_gc.bigmap[0] & ((1ull << b_4k) - 1))) {                                 // 1 KiB .. < 4 KiB (bins 0..7)
      unsigned o = (63 - (unsigned)__builtin_clzll(m)) & ~3u; b = o + (unsigned)__builtin_ctzll(m >> o);
    } else if (tsn2_gc_mid_bytes > TSN2_MID_CAP
               && (m = tsn2_gc.bigmap[0] & (((1ull << TSN2_MID_HI) - 1) & ~((1ull << TSN2_MID_LO) - 1)))) {
      b = (unsigned)__builtin_ctzll(m);                                                        // drain surplus 32..256 KiB before carving >= 256 KiB
    } else b = tsn2_bin_next(TSN2_MID_HI);                                                     // >= 256 KiB (bins 32..127)
    if (b < TSN2_NBIN) h = tsn2_bin_unlink(b, &tsn2_gc.big[b]);
  } else {
    for (size_t f = TSN2_HOLE_GRANULES / 2; !h && f >= TSN2_HOLE_GRANULES / 8; f /= 2) h = tsn2_bin_take_lim(g, tsn2_bin(f), TSN2_MID_LO);
    for (size_t f = TSN2_HOLE_GRANULES / 16; !h && f >= TSN2_NBUCKET; f /= 2) h = tsn2_bin_take_lim(g, tsn2_bin(f), b_4k);
    if (!h && tsn2_gc_mid_bytes > TSN2_MID_CAP) h = tsn2_bin_take_lim(g, TSN2_MID_LO, TSN2_MID_HI);
    if (!h) h = tsn2_bin_take(g, TSN2_MID_HI);
  }
  if (!h && g < TSN2_NBUCKET && tsn2_gc.smallg * 8 > spare + (4u << 20)) for (size_t w = TSN2_NBUCKET / 64; w-- > 0;)
    if (tsn2_gc.bktmap[w]) {
      size_t b = w * 64 + 63 - (size_t)__builtin_clzll(tsn2_gc.bktmap[w]);
      if (b < g || b < TSN2_HOLE_MIN) break;
      *have = b;
      TSN2_CNT(6, 1); TSN2_CNT(8, b * 8);
      return tsn2_bucket_take(b);
    }
  if (!h) {
    uint64_t m = tsn2_gc.bigmap[0] & (((1ull << TSN2_MID_HI) - 1) & ~((1ull << TSN2_MID_LO) - 1));
    if (m) {
      unsigned b = (unsigned)__builtin_ctzll(m);
      h = tsn2_bin_unlink(b, &tsn2_gc.big[b]);
    }
  }
  if (h) {
    size_t n = (size_t)((TsnGcHdr2 *)(void *)h)->words + 1;
    if (n >= want + TSN2_HOLE_GRANULES / 2) { tsn2_free_put(h + want * 8, n - want); n = want; }
    *have = n;
    TSN2_CNT(5, 1); TSN2_CNT(8, n * 8);
    return h;
  }
  *have = want;
  TSN2_CNT(7, 1); TSN2_CNT(8, want * 8);
  return tsn2_top_take(want);
}
TSN2_FN void tsn2_young_log(char *a, char *b) {
  if (tsn2_gc.nyoung == tsn2_gc.cyoung) { tsn2_gc.cyoung = tsn2_gc.cyoung ? tsn2_gc.cyoung * 2 : 256; tsn2_gc.young = (TsnRange2 *)realloc(tsn2_gc.young, sizeof(TsnRange2) * tsn2_gc.cyoung); }
  tsn2_gc.young[tsn2_gc.nyoung++] = (TsnRange2){ a, b };
  tsn2_gc.young_bytes += (size_t)(b - a);
  tsn2_gc.used += (size_t)(b - a);
  if (tsn2_gc.used > tsn2_gc.peak) tsn2_gc.peak = tsn2_gc.used;
}
// Helper: pop the largest block from bucket[max(g, TSN2_HOLE_MIN)..127] into *have, or NULL if none.
static inline char *tsn2_promo_bucket_take(size_t g, size_t *have) {
  if (g >= TSN2_NBUCKET) return NULL;
  for (size_t w = TSN2_NBUCKET / 64; w-- > 0;)
    if (tsn2_gc.bktmap[w]) {
      size_t b = w * 64 + 63 - (size_t)__builtin_clzll(tsn2_gc.bktmap[w]);
      if (b < g || b < TSN2_HOLE_MIN) break;
      *have = b;
      return tsn2_bucket_take(b);
    }
  return NULL;
}
// Prefer an existing 1..4 KiB hole to consuming a larger run for small promotions.
// Otherwise drain surplus 32..256 KiB first, then reuse 1..32 KiB and bucket holes.
TSN2_FN char *tsn2_promo_chunk_take(size_t g, size_t *have) {
  size_t want = g > TSN2_PROMO_GRANULES ? g : TSN2_PROMO_GRANULES;
  char *h = NULL;
  if (g < TSN2_HOLE_GRANULES / 8) {
    const uint64_t map = tsn2_gc.bigmap[0];
    const unsigned stop = tsn2_bin(TSN2_HOLE_GRANULES / 8);
    const uint64_t low = (1ull << stop) - 1;
    const uint64_t high = ((1ull << TSN2_MID_LO) - 1) & ~low;
    // Only change the order when a larger run would otherwise be taken.
    if ((map & low) && ((map & high) || tsn2_gc_mid_bytes > (4u << 20))) {
      // Include only bins whose smallest block fits. Leave a partial bin to the usual search.
      const unsigned first = g <= TSN2_NBUCKET ? 0 : tsn2_bin(g - 1) + 1;
      const uint64_t fit = map & low & (~0ull << first);
      if (fit) {
        // Prefer 2..4 KiB over 1..2 KiB, then take the first fitting bin in that range.
        const unsigned octave = (63u - (unsigned)__builtin_clzll(fit)) & ~3u;
        const unsigned bin = octave + (unsigned)__builtin_ctzll(fit >> octave);
        h = tsn2_bin_unlink(bin, &tsn2_gc.big[bin]);
      }
    }
  }
  if (!h && tsn2_gc_mid_bytes > (4u << 20)) h = tsn2_bin_take_lim(g, TSN2_MID_LO, TSN2_MID_HI);
  if (!h && g <= TSN2_HOLE_MAX) {
    unsigned b_4k = tsn2_bin(TSN2_HOLE_GRANULES / 8);   // bin 8 (4 KiB)
    if (g < TSN2_NBUCKET) {
      uint64_t m = tsn2_gc.bigmap[0] & (((1ull << TSN2_MID_LO) - 1) & ~((1ull << b_4k) - 1));
      if (m) { unsigned o = (63 - (unsigned)__builtin_clzll(m)) & ~3u; unsigned b = o + (unsigned)__builtin_ctzll(m >> o); h = tsn2_bin_unlink(b, &tsn2_gc.big[b]); }
      else if ((m = tsn2_gc.bigmap[0] & ((1ull << b_4k) - 1))) {
        unsigned o = (63 - (unsigned)__builtin_clzll(m)) & ~3u; unsigned b = o + (unsigned)__builtin_ctzll(m >> o);
        h = tsn2_bin_unlink(b, &tsn2_gc.big[b]);
      }
    } else {
      for (size_t f = TSN2_HOLE_GRANULES / 2; !h && f >= TSN2_HOLE_GRANULES / 8; f /= 2) h = tsn2_bin_take_lim(g, tsn2_bin(f), TSN2_MID_LO);
      for (size_t f = TSN2_HOLE_GRANULES / 16; !h && f >= TSN2_NBUCKET; f /= 2) h = tsn2_bin_take_lim(g, tsn2_bin(f), b_4k);
    }
  }
  if (!h && tsn2_gc.smallg * 8 > (2u << 20)) {
    char *bh = tsn2_promo_bucket_take(g > 16 ? g : 16, have);
    if (bh) return bh;
  }
  if (!h) h = tsn2_bin_take_lim(g, TSN2_MID_LO, TSN2_MID_HI);
  if (!h) h = tsn2_bin_take(g, TSN2_MID_HI);
  if (!h) {
    char *bh = tsn2_promo_bucket_take(g, have);
    if (bh) return bh;
  }
  if (h) {
    size_t n = (size_t)((TsnGcHdr2 *)(void *)h)->words + 1;
    if (n >= want + TSN2_HOLE_GRANULES) { tsn2_free_put(h + want * 8, n - want); n = want; }
    *have = n;
    return h;
  }
  *have = want;
  return tsn2_top_take(want);
}
static inline void tsn2_promo_seal(void) {
  if (tsn2_gc.promo_top && tsn2_gc.promo_end > tsn2_gc.promo_top) {
    size_t g = (size_t)(tsn2_gc.promo_end - tsn2_gc.promo_top) >> 3;
    TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)tsn2_gc.promo_top;
    hd->words = (uint32_t)(g - 1); hd->kind = TSN2_GK_FREE; hd->mark = 0; hd->aux = 0;
    tsn2_start_set(tsn2_gc.promo_top);
  }
}
TSN2_FN char *tsn2_promo_alloc(size_t g) {
  if (g < TSN2_NBUCKET && tsn2_gc.smallg * 8 > (2u << 20)) {
    if (tsn2_gc.bucket[g]) return tsn2_bucket_take(g);
    if (tsn2_gc.smallg * 8 > (4u << 20) && g + TSN2_HOLE_MIN < TSN2_NBUCKET) {
      unsigned minb = (unsigned)(g + TSN2_HOLE_MIN);
      for (unsigned w = minb >> 6; w < TSN2_NBUCKET / 64; w++) {
        uint64_t m = tsn2_gc.bktmap[w];
        if (w == minb >> 6) m &= ~0ull << (minb & 63);
        if (m) {
          unsigned b = w * 64 + (unsigned)__builtin_ctzll(m);
          char *h = tsn2_bucket_take(b);
          tsn2_free_put(h + g * 8, b - g);
          return h;
        }
      }
    }
  }
  size_t bytes = g * 8;
  if (!tsn2_gc.promo_top || tsn2_gc.promo_top + bytes > tsn2_gc.promo_end) {
    if (tsn2_gc.promo_top && tsn2_gc.promo_end > tsn2_gc.promo_top) {
      size_t rem = (size_t)(tsn2_gc.promo_end - tsn2_gc.promo_top) >> 3;
      tsn2_free_put(tsn2_gc.promo_top, rem);
    }
    size_t have;
    char *s = tsn2_promo_chunk_take(g, &have);
    tsn2_gc.promo_top = s;
    tsn2_gc.promo_end = s + have * 8;
    if (tsn2_gc.hi > tsn2_gc.fresh) tsn2_gc.fresh = tsn2_gc.hi;
  }
  char *h = tsn2_gc.promo_top;
  tsn2_gc.promo_top = h + bytes;
  tsn2_start_set(h);
  tsn2_promo_seal();   // keep [lo, hi) validly tiled even during tsn2_scan_cards()
  return h;
}
// Allocate a pointer-free non-moving block directly in old space (interned strings, symbols, private names, wasm memory).
// Marked with current epoch (old) immediately; never triggers GC during collection, never enters nursery.
TSN2_FN void *tsn2_alloc_old(uint8_t kind, size_t bytes, bool zero) {
  if (!tsn2_gc.inited) tsn2_gc_init();
  size_t w = (bytes + 7) >> 3;
  if (!w) w = 1;
  size_t g = w + 1, sz = g * 8;
  char *h;
  if (g > TSN2_HOLE_MAX) {
    h = tsn2_old_take(g);
    if (tsn2_gc.hi > tsn2_gc.fresh) tsn2_gc.fresh = tsn2_gc.hi;
  } else {
    h = tsn2_promo_alloc(g);
    tsn2_promo_seal();
  }
  if (zero) memset(h + 8, 0, w * 8);
  TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
  hd->words = (uint32_t)w; hd->kind = kind; hd->mark = tsn2_gc.epoch; hd->aux = 0;
  tsn2_gc.used += sz;
  tsn2_gc.alloc_bytes += sz;
  if (tsn2_gc.used > tsn2_gc.peak) tsn2_gc.peak = tsn2_gc.used;
  return hd + 1;
}
// Close the current bump run (active nursery run, or old-space hole under TSN2_ESC).
TSN2_FN void tsn2_hole_retire(void) {
  if (!tsn2_gc.hole_end) return;
  if (tsn2_gc.nlo && tsn2_gc_isnursery(tsn2_gc.hole_start)) {
    char *a = tsn2_gc.hole_start, *b = tsn2_gc.top;
    if (b > a) {
      char *pe = (char *)(((uintptr_t)b + TSN2_NPAGE_BYTES - 1) & ~(uintptr_t)(TSN2_NPAGE_BYTES - 1));
      size_t p0 = (size_t)(a - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
      size_t p1 = (size_t)(pe - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
      memset(tsn2_gc.npage + p0, 1, p1 - p0);
      if (b < pe) {
        size_t g = (size_t)(pe - b) >> 3;
        TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)b;
        hd->words = (uint32_t)(g - 1); hd->kind = TSN2_GK_FREE; hd->mark = 0; hd->aux = 0;
        tsn2_nstart_set(b);
      }
      if (tsn2_gc.nnruns == tsn2_gc.cnruns) {
        tsn2_gc.cnruns = tsn2_gc.cnruns ? tsn2_gc.cnruns * 2 : 64;
        tsn2_gc.nruns = (TsnRange2 *)realloc(tsn2_gc.nruns, sizeof(TsnRange2) * tsn2_gc.cnruns);
        if (!tsn2_gc.nruns) tsn2_oom();
      }
      tsn2_gc.nruns[tsn2_gc.nnruns++] = (TsnRange2){ a, b };
      tsn2_gc.nursery_bytes += (size_t)(b - a);
      if (pe > tsn2_gc.nhi) tsn2_gc.nhi = pe;
      if (pe > tsn2_gc.nfresh) tsn2_gc.nfresh = pe;
      tsn2_gc.nscan = p1;
    }
    tsn2_gc.top = tsn2_gc.lim = tsn2_gc.hole_start = tsn2_gc.hole_end = NULL;
    return;
  }
  // Old-space hole path (used under TSN2_ESC)
  char *end = tsn2_gc.top;
  size_t g = (size_t)(tsn2_gc.hole_end - end) >> 3;
  if (g >= TSN2_NBUCKET) { TSN2_CNT(10, 1); tsn2_free_put(end, g); }
  else if (g) {
    TSN2_CNT(9, 1);
    TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)end;
    hd->words = (uint32_t)(g - 1); hd->kind = TSN2_GK_FREE; hd->mark = 0;
    tsn2_start_set(end);
    end = tsn2_gc.hole_end;
  }
  if (end > tsn2_gc.hole_start) tsn2_young_log(tsn2_gc.hole_start, end);
  tsn2_gc.top = tsn2_gc.lim = tsn2_gc.hole_start = tsn2_gc.hole_end = NULL;
}

// ---- marking ----
TSN2_FN void tsn2_grey_push(void *p) {
  if (tsn2_gc.ngrey == tsn2_gc.cgrey) { tsn2_gc.cgrey = tsn2_gc.cgrey ? tsn2_gc.cgrey * 2 : 1024; tsn2_gc.grey = (void **)realloc(tsn2_gc.grey, sizeof(void *) * tsn2_gc.cgrey); }
  tsn2_gc.grey[tsn2_gc.ngrey++] = p;
}
TSN2_VAR char *tsn2_gc_vblock;   // verification: the block whose slots are being checked (NULL: a root)
TSN2_FN void tsn2_gc_bad(const void *p, const char *what) {
  tsn2_flush();
  fprintf(stderr, "tsn: gc: %s (pointer %p", what, p);
  if (tsn2_gc_vblock) {   // one line: the referencing block (corpus tools keep the first line)
    TsnGcHdr2 *h = (TsnGcHdr2 *)(void *)tsn2_gc_vblock;
    fprintf(stderr, ", from block %p kind %d words %u", (void *)(h + 1), h->kind, h->words);
    if (h->kind == TSN2_GK_OBJ) {
      TsnHC2 *hc = ((TsnObj2 *)(void *)(h + 1))->hc;
      fprintf(stderr, " object kind 0x%x keys %u", hc->kind, hc->nkeys);
      if (hc->nkeys && hc->keys[0]->kind == TSN2_S1) fprintf(stderr, " first '%s'", hc->keys[0]->b);
    }
  } else fputs(", from a root or a registered tracer", stderr);
  fputs(")\n", stderr);
  abort();
}
// verification: p must be the payload of a live allocated block (in old space or on a quarantined pinned nursery page)
TSN2_FN __attribute__((noinline, cold)) void tsn2_gc_check(void *p) {
  TsnGcHdr2 *h = TSN2_HDR(p);
  if (tsn2_gc_isnursery(p)) {
    size_t pg = (size_t)((const char *)h - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
    if (tsn2_gc.npage[pg] != 2) tsn2_gc_bad(p, "dangling reference into freed or active nursery page");
    if (h->mark & TSN2_M_FWD) tsn2_gc_bad(p, "stale forwarding pointer left in live graph");
    if (tsn2_nblock_at((const char *)h) != (char *)h || h->kind == TSN2_GK_FREE || (h->mark & TSN2_M_EPOCH) != tsn2_gc.epoch)
      tsn2_gc_bad(p, "reference to invalid or dead pinned nursery block");
    return;
  }
  if ((char *)tsn2_block_at((char *)p - 8) != (char *)h || h->kind == TSN2_GK_FREE || (h->mark & TSN2_M_EPOCH) != tsn2_gc.epoch)
    tsn2_gc_bad(p, "heap reference to a freed or invalid block (missing write barrier?)");
}
// The major sweep reads bitmaps, not headers (REPORT-v2bun round 7): a block marked by a major collection sets its bit in
// tsn2_live (one bit per 16 bytes: a block is at least 16 bytes, so no two blocks share a bit — but a 1-granule free block, whose
// partner granule's start bit tells, see tsn2_major); its bytes are counted here, where the header is read anyway. Old and free
// blocks have start bits, and so has whatever follows an old block (an old or free block, the first block of a hole or a block of
// its own); a young block (bumped since the last minor collection: no start bit) sets its own and that of the block after it. So
// the next start bit after a live block is its end, and the sweep walks the start bits alone: a run of starts that are not live is
// one free block. The bitmap is heap / 128 bytes, given back after each sweep.
TSN2_VAR uint64_t *tsn2_live;
TSN2_VAR size_t tsn2_live_bytes, tsn2_live_raw;
// Newly-pinned nursery block headers discovered during the current minor GC
TSN2_VAR char **tsn2_npin_v; TSN2_VAR size_t tsn2_npin_n, tsn2_npin_c;
TSN2_VAR size_t tsn2_promo_bytes;   // bytes promoted (copied) from nursery to old space during the current minor GC
TSN2_FN __attribute__((noinline)) void tsn2_live_note(TsnGcHdr2 *h, bool young) {
  size_t u = (size_t)((char *)h - tsn2_gc.lo) >> 4, sz = ((size_t)h->words + 1) * 8;
  tsn2_live[u >> 6] |= 1ull << (u & 63);
  if (young) {
    tsn2_start_set((char *)h);
    if ((char *)h + sz < tsn2_gc.hi) tsn2_start_set((char *)h + sz);
  }
  tsn2_live_bytes += sz;
  if (h->kind == TSN2_GK_RAW) tsn2_live_raw += sz;
}
static inline bool tsn2_nursery_must_pin(const TsnGcHdr2 *hd) {
  if (hd->mark & (TSN2_M_PIN | TSN2_M_TPIN)) return true;
  if (hd->kind == TSN2_GK_CONS) return true;
  if (hd->kind == TSN2_GK_OBJ) {
    TsnHC2 *hc = ((const TsnObj2 *)(const void *)(hd + 1))->hc;
    if (hc && (hc->kind == 0x47 /* TSN2_K_GEN */ || (hc->oflags & TSN2_HC_PROTO))) return true;
  }
  return false;
}
TSN2_FN void tsn2_nursery_pin_mark(char *h, uint8_t pin_bit) {
  TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
  if (hd->kind == TSN2_GK_FREE) return;
  if (__builtin_expect((hd->mark & TSN2_M_FWD) != 0, 0)) tsn2_gc_bad(h + 8, "attempt to pin an already-forwarded nursery block");
  hd->mark |= pin_bit;
  if ((hd->mark & TSN2_M_EPOCH) == tsn2_gc.cur) return;
  hd->mark = (uint8_t)((hd->mark & (TSN2_M_PIN | TSN2_M_TPIN)) | tsn2_gc.cur);
  if (tsn2_npin_n == tsn2_npin_c) {
    tsn2_npin_c = tsn2_npin_c ? tsn2_npin_c * 2 : 128;
    tsn2_npin_v = (char **)realloc(tsn2_npin_v, sizeof(char *) * tsn2_npin_c);
    if (!tsn2_npin_v) tsn2_oom();
  }
  tsn2_npin_v[tsn2_npin_n++] = h;
  tsn2_gc.n_pinned_evac++;
  void *p = h + 8;
  if (hd->kind == TSN2_GK_OBJ || hd->kind == TSN2_GK_VALS || hd->kind == TSN2_GK_CONS || hd->kind == TSN2_GK_REFS
      || (hd->kind == TSN2_GK_STR && ((TsnStr2 *)p)->kind == TSN2_SROPE))
    tsn2_grey_push(p);
}
// Evacuate (copy) an unpinned nursery block sequentially into dense old space (phase 1: npage==1, phase 2: npage==2),
// or keep/mark it in place if pinned (permanent TSN2_M_PIN, active transient TSN2_M_TPIN, or non-relocatable layout).
TSN2_FN void *tsn2_nursery_evac(void *p, bool push_grey) {
  TsnGcHdr2 *hd = TSN2_HDR(p);
  if (hd->mark & TSN2_M_FWD) return *(void **)p;
  if (__builtin_expect(hd->kind == TSN2_GK_FREE, 0)) tsn2_gc_bad(p, "heap reference to a freed nursery block");
  if (tsn2_nursery_must_pin(hd)) {
    if (tsn2_gc.phase == 1) tsn2_nursery_pin_mark((char *)hd, 0);
    else if ((hd->mark & TSN2_M_EPOCH) != tsn2_gc.cur) {
      hd->mark = (uint8_t)((hd->mark & (TSN2_M_PIN | TSN2_M_TPIN)) | tsn2_gc.cur);
      size_t sz = ((size_t)hd->words + 1) * 8;
      tsn2_live_bytes += sz;
      if (hd->kind == TSN2_GK_RAW) tsn2_live_raw += sz;
      if (push_grey && (hd->kind == TSN2_GK_OBJ || hd->kind == TSN2_GK_VALS || hd->kind == TSN2_GK_CONS || hd->kind == TSN2_GK_REFS
          || (hd->kind == TSN2_GK_STR && ((TsnStr2 *)p)->kind == TSN2_SROPE)))
        tsn2_grey_push(p);
    }
    return p;
  }
  size_t g = (size_t)hd->words + 1, sz = g * 8;
  char *nh = tsn2_promo_alloc(g);
  memcpy(nh, hd, sz);
  TsnGcHdr2 *nhd = (TsnGcHdr2 *)(void *)nh;
  nhd->mark = tsn2_gc.cur;
  hd->mark = TSN2_M_FWD;
  void *np = nh + 8;
  *(void **)p = np;
  if (tsn2_gc.phase == 2) tsn2_live_note(nhd, false);
  else tsn2_promo_bytes += sz;
  tsn2_gc.n_promoted++;
  if (push_grey && (nhd->kind == TSN2_GK_OBJ || nhd->kind == TSN2_GK_VALS || nhd->kind == TSN2_GK_REFS
      || (nhd->kind == TSN2_GK_STR && ((TsnStr2 *)np)->kind == TSN2_SROPE)))
    tsn2_grey_push(np);
  return np;
}
TSN2_FN void *tsn2_gc_fwd_of(void *p) {
  if (p && tsn2_gc_isnursery(p) && (TSN2_HDR(p)->mark & TSN2_M_FWD)) return *(void **)p;
  return p;
}
static inline void tsn2_gc_update_v(TsnV *s) {
  TsnV v = *s, t = v >> 48;
  if (t != TSN2_STR && t != TSN2_OBJ && t != TSN2_BIG && t != TSN2_SYM) return;
  void *p = (void *)(uintptr_t)(v & TSN2_PTRMASK);
  void *np = tsn2_gc_fwd_of(p);
  if (np != p) *s = (v & ~TSN2_PTRMASK) | (uintptr_t)np;
}
static inline void tsn2_gc_mark_now(void *p) {
  TsnGcHdr2 *h = TSN2_HDR(p);
  if ((h->mark & TSN2_M_EPOCH) == tsn2_gc.cur) return;   // marked in this collection, or old during a minor collection
  if (__builtin_expect(h->kind == TSN2_GK_FREE, 0)) tsn2_gc_bad(p, "heap reference to a freed block (missing write barrier?)");
  uint8_t was = h->mark & TSN2_M_EPOCH;
  h->mark = (uint8_t)((h->mark & (TSN2_M_PIN | TSN2_M_TPIN)) | tsn2_gc.cur);
  if (tsn2_gc.phase == 1) tsn2_start_set((char *)h);   // old-space >= 32 KiB young block
  else if (tsn2_gc.phase == 2) {
    if (tsn2_gc_isold(p)) tsn2_live_note(h, !was);
    else { size_t sz = ((size_t)h->words + 1) * 8; tsn2_live_bytes += sz; if (h->kind == TSN2_GK_RAW) tsn2_live_raw += sz; }
  }
  if (h->kind == TSN2_GK_OBJ || h->kind == TSN2_GK_VALS || h->kind == TSN2_GK_CONS || h->kind == TSN2_GK_REFS || (h->kind == TSN2_GK_STR && ((TsnStr2 *)p)->kind == TSN2_SROPE)) tsn2_grey_push(p);
}
// a precise reference to the block at p (a payload address); outside the heap: not ours (interned strings, malloc'd data).
// The header is rarely in the cache: it is fetched while the next TSN2_MQ references are met (tsn2_drain takes the last ones).
static inline void tsn2_gc_mark(void *p) {
#ifdef TSN2_ESC
  if (tsn2_esc_walk) { tsn2_esc_child(p); return; }   // the escape census walks a block's references (tsn2_esc.h)
#endif
  if (!tsn2_gc_isheap(p)) return;
  if (__builtin_expect(tsn2_gc.phase == 3, 0)) { tsn2_gc_check(p); return; }
  if (tsn2_gc.phase == 1) {
    if (tsn2_gc_isnursery(p)) {
      if (tsn2_gc.npage[(size_t)((const char *)p - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT] == 1)
        tsn2_nursery_pin_mark((char *)TSN2_HDR(p), TSN2_M_PIN);   // by-value mark into active nursery must pin
      return;
    }
    if (!tsn2_gc.nyoung || !tsn2_gc.ymap[(size_t)((char *)p - 8 - tsn2_gc.lo) >> 12]) return;
  } else if (tsn2_gc_isold(p)) {   // major collection in old space: prefetch tsn2_live & starts
    size_t g = (size_t)((char *)p - 8 - tsn2_gc.lo) >> 3;
    __builtin_prefetch(&tsn2_live[g >> 7], 1); __builtin_prefetch(&tsn2_gc.starts[g >> 6], 1);
  }
  __builtin_prefetch(TSN2_HDR(p), 1);
  __builtin_prefetch((char *)p + 56);   // (and the line after the header's: a closure, a frame, an object of 7+ slots is read past it when traced)
  unsigned i = tsn2_gc.mqi++ & (TSN2_MQ - 1);
  void *q = tsn2_gc.mq[i];
  tsn2_gc.mq[i] = p;
  if (q) tsn2_gc_mark_now(q);
}
// a tagged slot (updates *s in place if an unpinned nursery target is promoted during minor GC)
static inline void tsn2_visit_v(TsnV *s) {
  TsnV v = *s, t = v >> 48;
  if (t != TSN2_STR && t != TSN2_OBJ && t != TSN2_BIG && t != TSN2_SYM) return;
  void *p = (void *)(uintptr_t)(v & TSN2_PTRMASK);
#ifdef TSN2_VERIFY
  if (t == TSN2_OBJ && !tsn2_gc_isheap(p)) tsn2_stk_visitchk(v);   // tsn2_stk.h
#endif
  if (tsn2_gc_isnursery(p)) {
    uint8_t st = tsn2_gc.npage[(size_t)((const char *)p - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT];
    if (tsn2_gc.phase == 1) {
      if (st == 1) {
        void *np = tsn2_nursery_evac(p, true);
        if (np != p) *s = (v & ~TSN2_PTRMASK) | (uintptr_t)np;
      }
      return;
    } else if (tsn2_gc.phase == 2 && st == 2) {
      void *np = tsn2_nursery_evac(p, true);
      if (np != p) *s = (v & ~TSN2_PTRMASK) | (uintptr_t)np;
      return;
    }
  } else if (tsn2_gc.phase == 1 && !tsn2_gc.nyoung) return;
  tsn2_gc_mark(p);
}
// a raw block-pointer slot (cell, overflow array, element buffer); NULL allowed (updates *s in place if promoted)
static inline void tsn2_visit_p(void **s) {
  void *p = *s;
  if (!p) return;
  if (tsn2_gc_isnursery(p)) {
    uint8_t st = tsn2_gc.npage[(size_t)((const char *)p - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT];
    if (tsn2_gc.phase == 1) {
      if (st == 1) {
        void *np = tsn2_nursery_evac(p, true);
        if (np != p) *s = np;
      }
      return;
    } else if (tsn2_gc.phase == 2 && st == 2) {
      void *np = tsn2_nursery_evac(p, true);
      if (np != p) *s = np;
      return;
    }
  } else if (tsn2_gc.phase == 1 && !tsn2_gc.nyoung) return;
  tsn2_gc_mark(p);
}
// mark/promote a block without tracing its contents (a weak table's arrays: their entries are handled by the table's weak step)
static inline void tsn2_gc_keep_p(void **s) {
#ifdef TSN2_ESC
  if (tsn2_esc_walk) return;
#endif
  void *p = *s;
  if (!p || tsn2_gc.phase == 3) return;
  if (tsn2_gc_isnursery(p)) {
    uint8_t st = tsn2_gc.npage[(size_t)((const char *)p - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT];
    if ((tsn2_gc.phase == 1 && st == 1) || (tsn2_gc.phase == 2 && st == 2)) {
      void *np = tsn2_nursery_evac(p, false);
      if (np != p) *s = np;
    }
    return;
  }
  if (!tsn2_gc_isheap(p)) return;
  TsnGcHdr2 *h = TSN2_HDR(p);
  if ((h->mark & TSN2_M_EPOCH) == tsn2_gc.cur) return;
  uint8_t was = h->mark & TSN2_M_EPOCH;
  h->mark = (uint8_t)((h->mark & (TSN2_M_PIN | TSN2_M_TPIN)) | tsn2_gc.cur);
  if (tsn2_gc.phase == 1) tsn2_start_set((char *)h);
  else if (tsn2_gc.phase == 2) {
    if (tsn2_gc_isold(p)) tsn2_live_note(h, !was);
    else { size_t sz = ((size_t)h->words + 1) * 8; tsn2_live_bytes += sz; if (h->kind == TSN2_GK_RAW) tsn2_live_raw += sz; }
  }
}
static inline void tsn2_gc_keep(void *p) { void *q = p; tsn2_gc_keep_p(&q); }
static inline bool tsn2_gc_alive_p_inline(const void *p) {
  if (!p) return true;
  if (tsn2_gc_isnursery(p)) {
    uint8_t st = tsn2_gc.npage[(size_t)((const char *)p - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT];
    if (st == 0) return false;
    if (tsn2_gc.phase == 1 && st == 2) return true;
    uint8_t m = TSN2_HDR(p)->mark;
    return (m & TSN2_M_FWD) != 0 || (m & TSN2_M_EPOCH) == tsn2_gc.cur;
  }
  if (!tsn2_gc_isold(p)) return true;
  return (TSN2_HDR(p)->mark & TSN2_M_EPOCH) == tsn2_gc.cur;
}
// is v alive in the collection being run (not a heap pointer, marked/forwarded, or old during a minor collection)?
static inline bool tsn2_gc_is_live(TsnV v) {
  TsnV t = v >> 48;
  if (t != TSN2_STR && t != TSN2_OBJ && t != TSN2_BIG && t != TSN2_SYM) return true;
  return tsn2_gc_alive_p_inline((void *)(uintptr_t)(v & TSN2_PTRMASK));
}
// a weak object met while marking (see TsnWeak2); not during verification
TSN2_FN void tsn2_gc_weak(void *obj, bool (*step)(void *), void (*clear)(void *)) {
#ifdef TSN2_ESC
  if (tsn2_esc_walk) return;
#endif
  if (tsn2_gc.nweak == tsn2_gc.cweak) { tsn2_gc.cweak = tsn2_gc.cweak ? tsn2_gc.cweak * 2 : 64; tsn2_gc.weak = (TsnWeak2 *)realloc(tsn2_gc.weak, sizeof(TsnWeak2) * tsn2_gc.cweak); }
  tsn2_gc.weak[tsn2_gc.nweak++] = (TsnWeak2){ obj, step, clear };
}
// Phase 1 pre-pin only (sets TSN2_M_PIN without marking live: used for active-nursery CONS/GEN blocks so dead ones don't retain)
TSN2_FN void tsn2_gc_pin_only(uint64_t w) {
  uint64_t t = w >> 48;
  if (t == TSN2_STR || t == TSN2_OBJ || t == TSN2_BIG || t == TSN2_SYM) w &= TSN2_PTRMASK;
  else if (t) return;
  const char *a = (const char *)(uintptr_t)w;
  if (!tsn2_gc_isnursery(a)) return;
  size_t pg = (size_t)(a - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
  uint8_t st = tsn2_gc.npage[pg];
  if (st != 1 && st != 2) return;
  char *h = tsn2_nblock_at(a);
  if (!h || ((TsnGcHdr2 *)(void *)h)->kind == TSN2_GK_FREE) return;
  ((TsnGcHdr2 *)(void *)h)->mark |= TSN2_M_PIN;
}
// a word of the stack, statics, tmp roots, or CONS block: a tagged or raw (possibly interior) pointer pins its block
// pin_bit: TSN2_M_TPIN (transient stack/static/tmp scan) or TSN2_M_PIN (permanent CONS/GEN raw word)
static inline void tsn2_gc_conservative_ex(uint64_t w, uint8_t pin_bit) {
  uint64_t t = w >> 48;
  if (t == TSN2_STR || t == TSN2_OBJ || t == TSN2_BIG || t == TSN2_SYM) w &= TSN2_PTRMASK;
  else if (t) return;
  const char *a = (const char *)(uintptr_t)w;
  if (tsn2_gc_isnursery(a)) {
    size_t pg = (size_t)(a - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
    uint8_t st = tsn2_gc.npage[pg];
    if (tsn2_gc.phase == 1) {
      if (st == 1) {
        char *h = tsn2_nblock_at(a);
        if (!h || ((TsnGcHdr2 *)(void *)h)->kind == TSN2_GK_FREE) return;
        tsn2_gc.stack_hits++;
        tsn2_nursery_pin_mark(h, pin_bit);
        return;
      }
      if (st != 2 || !(pin_bit & TSN2_M_PIN)) return;
      char *h = tsn2_nblock_at(a);
      if (!h || ((TsnGcHdr2 *)(void *)h)->kind == TSN2_GK_FREE) return;
      ((TsnGcHdr2 *)(void *)h)->mark |= pin_bit;
      tsn2_gc.stack_hits++;
      tsn2_gc_mark(h + 8);
      return;
    }
    if (st != 2) return;
    char *h = tsn2_nblock_at(a);
    if (!h || ((TsnGcHdr2 *)(void *)h)->kind == TSN2_GK_FREE) return;
    if (__builtin_expect((((TsnGcHdr2 *)(void *)h)->mark & TSN2_M_FWD) != 0, 0))
      tsn2_gc_bad(h + 8, "conservative pointer to an already-forwarded nursery block");
    ((TsnGcHdr2 *)(void *)h)->mark |= pin_bit;
    tsn2_gc.stack_hits++;
    tsn2_gc_mark(h + 8);
    return;
  }
  if (!tsn2_gc_isold(a)) return;
  if (tsn2_gc.phase == 1 && (!tsn2_gc.nyoung || !tsn2_gc.ymap[(size_t)(a - tsn2_gc.lo) >> 12])) return;
  char *h = tsn2_block_at(a);
  if (((TsnGcHdr2 *)(void *)h)->kind == TSN2_GK_FREE) return;
#ifdef TSN2_ESC
  if (tsn2_esc_walk) { tsn2_esc_child(h + 8); return; }
#endif
  tsn2_gc.stack_hits++;
  tsn2_gc_mark(h + 8);
}
static inline void tsn2_gc_conservative(uint64_t w) { tsn2_gc_conservative_ex(w, TSN2_M_PIN); }
// the inline slots of an object: slot cap-1 is the overflow array's pointer when the class has more keys than slots
TSN2_FN void tsn2_visit_inline(TsnObj2 *o, uint32_t cap) {
  TsnHC2 *hc = o->hc;
  bool ovf = hc->nkeys > hc->cap;
  for (uint32_t i = 0; i < cap; i++) {
    if (ovf && i == hc->cap - 1) tsn2_visit_p((void **)(void *)&o->s[i]);
    else tsn2_visit_v(&o->s[i]);
  }
}
TSN2_FN void tsn2_bytes_trace(TsnObj2 *o);  // tsn2_bytes.h
TSN2_FN void tsn2_trace_block(void *p) {
  TsnGcHdr2 *h = TSN2_HDR(p);
  switch (h->kind) {
  case TSN2_GK_VALS: { TsnV *s = (TsnV *)p; for (uint32_t i = 0; i < h->words; i++) tsn2_visit_v(&s[i]); return; }
  case TSN2_GK_STR: {   // a rope: its two parts (the right one is NULL once flattened)
    TsnStr2 *r = (TsnStr2 *)p;
    if (r->kind == TSN2_SROPE) {
      tsn2_visit_p((void **)(void *)&tsn2_ropep(r)[0]); tsn2_visit_p((void **)(void *)&tsn2_ropep(r)[1]);
      if (r->pad == TSN2_SLICE && tsn2_ropep(r)[1] && tsn2_gc.phase != 3) tsn2_sl_seen(r);   // (copied out after the collection: tsn2_str.h)
    }
    return;
  }
  case TSN2_GK_CONS: {   // (a value's block needs no search)
    TsnV *s = (TsnV *)p;
    for (uint32_t i = 0; i < h->words; i++) { if (s[i] >> 48) tsn2_visit_v(&s[i]); else tsn2_gc_conservative(s[i]); }
    return;
  }
  case TSN2_GK_REFS: {
    TsnV *s = (TsnV *)p;
    for (uint32_t i = 0; i < h->words; i++) { if (s[i] >> 48) tsn2_visit_v(&s[i]); else tsn2_visit_p((void **)(void *)&s[i]); }
    return;
  }
  case TSN2_GK_OBJ: {
    TsnObj2 *o = (TsnObj2 *)p;
    switch (o->hc->kind) {
    case TSN2_K_PLAIN: case 16 /* TSN2_K_ARGS */:
      if (__builtin_expect(o->hc->oflags & TSN2_HC_DICT, 0)) tsn2_visit_p((void **)(void *)&o->hc);   // its class is its own, a GC block (tsn2_dict.h)
      tsn2_visit_inline(o, o->hc->cap); return;
    case TSN2_K_ARRAY: { TsnArr2 *a = (TsnArr2 *)p; tsn2_visit_inline(o, 1); tsn2_visit_p((void **)(void *)&a->el); return; }
    case TSN2_K_FUNC: {
      TsnFn2 *f = (TsnFn2 *)p; tsn2_visit_inline(o, 1);
      if (f->flags & TSN2_FN_VALENV) for (uint32_t i = 0; i < f->nenv; i++) tsn2_visit_v(&f->env[i]);
      else   // cell pointers (but the values of vmask's slots); native closures also keep tagged values and raw state pointers there (tsn2_async.h)
        for (uint32_t i = 0; i < f->nenv; i++) { if (f->env[i] >> 48 || (i < 32 && f->vmask >> i & 1)) tsn2_visit_v(&f->env[i]); else tsn2_visit_p((void **)(void *)&f->env[i]); }
      return;
    }
    case TSN2_K_ACCPAIR: { TsnAcc2 *a = (TsnAcc2 *)p; tsn2_visit_v(&a->get); tsn2_visit_v(&a->set); return; }
    case TSN2_K_MODNS: tsn2_visit_inline(o, 2); return;   // keys + getters arrays (tsn2_modns.h)
    case TSN2_K_ITERREC: { TsnIter2 *r = (TsnIter2 *)p; tsn2_visit_v(&r->src); tsn2_visit_v(&r->keys); tsn2_visit_v(&r->cur); return; }
    default:
      if (o->hc->kind < 128 && tsn2_gc.kinds[o->hc->kind]) { tsn2_gc.kinds[o->hc->kind](p); return; }
      tsn2_gc_bad(p, "object layout without a tracer (TSN2_GC_KIND / tsn2_trace_block)");
    }
  }
  default: return;
  }
}
TSN2_FN void tsn2_drain(void) {
  do {
    // (a block is pushed with its header in the cache, but an array of 100 000 tasks pushes them all before the first is
    // traced: the ones met again deep in the stack have left it. The block eight below the top is fetched at each pop.)
    while (tsn2_gc.ngrey) {
      size_t n = --tsn2_gc.ngrey;
      void *p = tsn2_gc.grey[n];
      if (n >= 8) { const char *q = (const char *)tsn2_gc.grey[n - 8]; __builtin_prefetch(q - 8); __builtin_prefetch(q + 56); }
      tsn2_gc_vblock = (char *)p - 8; tsn2_trace_block(p);
    }
    for (unsigned i = 0; i < TSN2_MQ; i++) { void *q = tsn2_gc.mq[i]; if (q) { tsn2_gc.mq[i] = NULL; tsn2_gc_mark_now(q); } }
  } while (tsn2_gc.ngrey);
  tsn2_gc_vblock = NULL;
}
// after the strong marking: ephemeron steps until nothing new is marked, then the weak objects drop their dead referents
TSN2_FN bool tsn2_gc_alive_p(const void *p);
TSN2_FN void tsn2_gc_weak_done(void) {
  for (bool changed = true; changed;) {
    changed = false;
    for (size_t i = 0; i < tsn2_gc.nweak; i++)
      if (tsn2_gc.weak[i].step && tsn2_gc.weak[i].step(tsn2_gc.weak[i].obj)) { changed = true; tsn2_drain(); }
  }
  for (size_t i = 0; i < tsn2_gc.nweak; i++) tsn2_gc.weak[i].clear(tsn2_gc.weak[i].obj);
  tsn2_gc.nweak = 0;
  tsn2_intern_sweep(tsn2_gc_alive_p);
  for (uint32_t i = 0; i < tsn2_gc.nsweepers; i++) tsn2_gc.sweepers[i]();
}
// static data: .data and .bss of the program (module variables, caches, the runtime's prototypes and tables), but the
// collector's own state
#ifndef __APPLE__
extern char __data_start[] __attribute__((weak)), _end[] __attribute__((weak));
#endif
#if defined(TSN2_EMBED) && defined(__ELF__)
// Linker-defined header of the containing image. A host linker may split
// writable data across load segments or omit the usual CRT boundary symbols.
#include <elf.h>
extern const unsigned char __ehdr_start[] __attribute__((visibility("hidden")));
#endif
// (the words are filtered first with the heap bounds in registers — raw, or tagged BigInt / string / object / symbol, into
// [lo, hi) — and only those go through tsn2_gc_conservative: most words of the statics and of the stack are numbers, null
// pointers and pointers to malloc'd or static data. The scan was 20 us a collection for 0.1 MB of statics, 70 % of a
// TSN2_GC_STRESS=1 run of tests/v2/v2_lib_60_bigint_fold)
static inline bool tsn2_gc_maybe(uint64_t w, uintptr_t lo, uintptr_t n) {
  uint64_t t = w >> 48;
  return (t == 0 || t - TSN2_BIG <= 3) && (uintptr_t)(w & TSN2_PTRMASK) - lo < n;   // (TSN2_BIG .. 0xFFFD: BigInt, string, object, symbol)
}
static inline bool tsn2_gc_maybe2(uint64_t w, uintptr_t lo, uintptr_t n, uintptr_t nlo, uintptr_t nn) {
  uint64_t t = w >> 48;
  if (t != 0 && t - TSN2_BIG > 3) return false;
  uintptr_t a = (uintptr_t)(w & TSN2_PTRMASK);
  return (a - lo < n) || (a - nlo < nn);
}
TSN2_FN void tsn2_scan_range(const char *a, const char *b) {
  uintptr_t nlo = (uintptr_t)tsn2_gc.nlo, nn = tsn2_gc.nlo ? (uintptr_t)(tsn2_gc.nhi - tsn2_gc.nlo) : 0;
  const uint64_t *p = (const uint64_t *)(((uintptr_t)a + 7) & ~(uintptr_t)7);
  const uint64_t *e = (const uint64_t *)((uintptr_t)b & ~(uintptr_t)7);
  if (tsn2_gc.phase == 1 && !tsn2_gc.nyoung && nn) {
    for (; p < e; p++) if (__builtin_expect(tsn2_gc_maybe(*p, nlo, nn), 0)) tsn2_gc_conservative_ex(*p, TSN2_M_TPIN);
    return;
  }
  uintptr_t lo = (uintptr_t)tsn2_gc.lo, n = (uintptr_t)(tsn2_gc.hi - tsn2_gc.lo);
  if (nn) {
    for (; p < e; p++) if (__builtin_expect(tsn2_gc_maybe2(*p, lo, n, nlo, nn), 0)) tsn2_gc_conservative_ex(*p, TSN2_M_TPIN);
  } else {
    for (; p < e; p++) if (__builtin_expect(tsn2_gc_maybe(*p, lo, n), 0)) tsn2_gc_conservative_ex(*p, TSN2_M_TPIN);
  }
}
TSN2_SEC_BOUNDS(char, tsn2_ic);
TSN2_SEC_BOUNDS(char, tsn2_pics);
// The split build's position tables, function symbols and source entries (tsn2_pack.h) are `static const` records with no
// heap reference. With PACK they are NOLOAD after .bss, so _end lies past them: in a large daemon 27 MB of 36 MB between
// __data_start and _end, scanned at every collection (7 % of the agent scenario's load CPU, REPORT-v2str2 §4). (Other C names for
// the section bounds: tsn2_srcpos.h, tsn2_stack.h and tsn2_fnsrc.h declare them with their record types.)
TSN2_SEC_BOUNDS_AS(char, tsn2_sx_ptab0, tsn2_sx_ptab1, tsn2_ptab);
TSN2_SEC_BOUNDS_AS(char, tsn2_sx_fns0, tsn2_sx_fns1, tsn2_fns);
TSN2_SEC_BOUNDS_AS(char, tsn2_sx_fnstr0, tsn2_sx_fnstr1, tsn2_fnstr);
TSN2_SEC_BOUNDS_AS(char, tsn2_sx_src0, tsn2_sx_src1, tsn2_src);
#ifdef __APPLE__
TSN2_SEC_BOUNDS_AS(char, tsn2_sx_srcz0, tsn2_sx_srcz1, tsn2_srcz);
#endif
TSN2_VAR uint64_t tsn2_ns_statics;   // TSN2_GC_STATS: time in the conservative .data/.bss scan
TSN2_FN void tsn2_scan_statics_span(const char *lo, const char *hi) {
  if (!lo || hi <= lo) return;
#ifdef __APPLE__
  enum { NC = 8 };
  const char *cut[NC][2] = { { (const char *)&tsn2_gc, (const char *)&tsn2_gc + sizeof tsn2_gc }, { __start_tsn2_ic, __stop_tsn2_ic }, { __start_tsn2_pics, __stop_tsn2_pics },
                             { tsn2_sx_ptab0, tsn2_sx_ptab1 }, { tsn2_sx_fns0, tsn2_sx_fns1 }, { tsn2_sx_fnstr0, tsn2_sx_fnstr1 }, { tsn2_sx_src0, tsn2_sx_src1 }, { tsn2_sx_srcz0, tsn2_sx_srcz1 } };
#else
  enum { NC = 7 };
  const char *cut[NC][2] = { { (const char *)&tsn2_gc, (const char *)&tsn2_gc + sizeof tsn2_gc }, { __start_tsn2_ic, __stop_tsn2_ic }, { __start_tsn2_pics, __stop_tsn2_pics },
                             { tsn2_sx_ptab0, tsn2_sx_ptab1 }, { tsn2_sx_fns0, tsn2_sx_fns1 }, { tsn2_sx_fnstr0, tsn2_sx_fnstr1 }, { tsn2_sx_src0, tsn2_sx_src1 } };
#endif
  for (int i = 1; i < NC; i++) for (int j = i; j && cut[j - 1][0] > cut[j][0]; j--) for (int k = 0; k < 2; k++) { const char *x = cut[j][k]; cut[j][k] = cut[j - 1][k]; cut[j - 1][k] = x; }
  const char *at = lo;
  for (int i = 0; i < NC; i++) {
    const char *a = cut[i][0], *b = cut[i][1];
    if (!a || b <= at || a >= hi) continue;
    if (a > at) tsn2_scan_range(at, a);
    at = b;
  }
  if (at < hi) tsn2_scan_range(at, hi);
}
#ifdef __APPLE__
TSN2_FN size_t tsn2_statics_bytes(void) {
  unsigned long sz = 0, dsz = 0;
  getsegmentdata(&_mh_execute_header, "__DATA", &sz);
  getsegmentdata(&_mh_execute_header, "__DATA_DIRTY", &dsz);
  return (size_t)sz + (size_t)dsz;
}
#endif
TSN2_FN void tsn2_scan_statics(void) {
  uint64_t t0 = tsn2_gc.stats ? tsn2_gc_ns() : 0;
#ifdef __APPLE__
  unsigned long sz = 0;
  const char *d = (const char *)getsegmentdata(&_mh_execute_header, "__DATA", &sz);
  if (d && sz) tsn2_scan_statics_span(d, d + sz);
  unsigned long dsz = 0;
  const char *dd = (const char *)getsegmentdata(&_mh_execute_header, "__DATA_DIRTY", &dsz);
  if (dd && dsz) tsn2_scan_statics_span(dd, dd + dsz);
#elif defined(TSN2_EMBED) && defined(__ELF__)
  const Elf64_Ehdr *eh = (const Elf64_Ehdr *)__ehdr_start;
  const Elf64_Phdr *ph = (const Elf64_Phdr *)(__ehdr_start + eh->e_phoff);
  uintptr_t bias = 0;
  for (unsigned i = 0; i < eh->e_phnum; i++)
    if (ph[i].p_type == PT_LOAD && !ph[i].p_offset) { bias = (uintptr_t)eh - ph[i].p_vaddr; break; }
  for (unsigned i = 0; i < eh->e_phnum; i++) {
    if (ph[i].p_type != PT_LOAD || (ph[i].p_flags & (PF_R | PF_W)) != (PF_R | PF_W)) continue;
    const char *lo = (const char *)(bias + ph[i].p_vaddr);
    tsn2_scan_statics_span(lo, lo + ph[i].p_memsz);
  }
#else
  if (!__data_start || !_end) return;
  tsn2_scan_statics_span(__data_start, _end);
#endif
  if (t0) tsn2_ns_statics += tsn2_gc_ns() - t0;
}
// the machine stack from this frame up to main's (the caller spilled the callee-saved registers into its frame)
TSN2_FN __attribute__((noinline)) void tsn2_scan_stack(void) {
  uintptr_t a = ((uintptr_t)__builtin_frame_address(0)) & ~(uintptr_t)7, b = (uintptr_t)tsn2_gc.stack_base;
  uintptr_t lo = (uintptr_t)tsn2_gc.lo, n = (uintptr_t)(tsn2_gc.hi - tsn2_gc.lo);
  uintptr_t nlo = (uintptr_t)tsn2_gc.nlo, nn = tsn2_gc.nlo ? (uintptr_t)(tsn2_gc.nhi - tsn2_gc.nlo) : 0;
  if (tsn2_gc.phase == 1 && !tsn2_gc.nyoung && nn) {
    for (; a < b; a += 8) { uint64_t w = *(volatile uint64_t *)a; if (tsn2_gc_maybe(w, nlo, nn)) tsn2_gc_conservative_ex(w, TSN2_M_TPIN); }
  } else if (nn) {
    for (; a < b; a += 8) { uint64_t w = *(volatile uint64_t *)a; if (tsn2_gc_maybe2(w, lo, n, nlo, nn)) tsn2_gc_conservative_ex(w, TSN2_M_TPIN); }
  } else {
    for (; a < b; a += 8) { uint64_t w = *(volatile uint64_t *)a; if (tsn2_gc_maybe(w, lo, n)) tsn2_gc_conservative_ex(w, TSN2_M_TPIN); }
  }
}
// hidden classes (malloc'd, never collected): their prototypes, and the key each class added (a class's other keys are
// its ancestors' added keys: every key string a class uses stays alive)
// A class's proto and key are set when the class is made and never changed, and a collection marks them (sticky: old),
// so a minor collection visits only the classes made since the previous collection (tsn2_hcs_seen); a major one, all.
TSN2_VAR size_t tsn2_hcs_seen;
TSN2_FN void tsn2_pin_hcs(void) {
  for (size_t i = tsn2_hcs_seen; i < tsn2_nhcs; i++) {
    TsnHC2 *h = tsn2_hc_at(i);
    if (h->proto && tsn2_gc_isnursery(h->proto)) {
      TsnObj2 *pr = h->proto;
      if (tsn2_gc.npage[(size_t)((const char *)pr - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT] == 1)
        tsn2_nursery_pin_mark((char *)TSN2_HDR(pr), TSN2_M_PIN);
      if (pr->hc->nkeys > pr->hc->cap && pr->hc->cap) {
        void *ovf = (void *)(uintptr_t)pr->s[pr->hc->cap - 1];
        if (ovf && tsn2_gc_isnursery(ovf) && tsn2_gc.npage[(size_t)((const char *)ovf - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT] == 1)
          tsn2_nursery_pin_mark((char *)TSN2_HDR(ovf), TSN2_M_PIN);
      }
    }
    for (uint32_t j = h->parent ? h->parent->nkeys : 0; j < h->nkeys; j++) {
      TsnStr2 *k = h->keys[j];
      if (k && tsn2_gc_isnursery(k) && tsn2_gc.npage[(size_t)((const char *)k - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT] == 1)
        tsn2_nursery_pin_mark((char *)TSN2_HDR(k), TSN2_M_TPIN);
    }
  }
}
TSN2_FN void tsn2_visit_hcs(void) {
  for (size_t i = tsn2_gc.phase == 1 ? tsn2_hcs_seen : 0; i < tsn2_nhcs; i++) {
    TsnHC2 *h = tsn2_hc_at(i);
    tsn2_visit_p((void **)(void *)&h->proto);
    for (uint32_t j = h->parent ? h->parent->nkeys : 0; j < h->nkeys; j++) tsn2_visit_p((void **)(void *)&h->keys[j]);   // the keys it added
  }
}
TSN2_FN bool tsn2_gc_alive_p(const void *p) { return tsn2_gc_alive_p_inline(p); }
// GC roots registered by data: the program's module variables (section tsn2_roots: TsnV *) and function-object caches
// (tsn2_oroots: TsnObj2 **), src/emit_c_consts.rs
TSN2_SEC_BOUNDS(TsnV *const, tsn2_roots);
TSN2_SEC_BOUNDS(struct TsnObj2 **const, tsn2_oroots);
TSN2_FN void tsn2_visit_sec_roots(void) {
  if (__start_tsn2_roots) for (TsnV *const *r = __start_tsn2_roots; r < __stop_tsn2_roots; r++) tsn2_visit_v(*r);
  if (__start_tsn2_oroots) for (struct TsnObj2 **const *r = __start_tsn2_oroots; r < __stop_tsn2_oroots; r++) tsn2_visit_p((void **)(void *)*r);
}
static inline bool tsn2_gen_frame_done(const void *fr);   // tsn2_async.h
// Scan conservative (raw non-tagged) words of a CONS or embedded-frame GEN block during minor Phase 1
TSN2_FN void tsn2_cons_pin_words(void *p, bool mark_live) {
  TsnGcHdr2 *hd = TSN2_HDR(p);
  const TsnV *w = NULL;
  uint32_t nw = 0;
  if (hd->kind == TSN2_GK_CONS) {
    w = (const TsnV *)p; nw = hd->words;
  } else if (hd->kind == TSN2_GK_OBJ && ((TsnObj2 *)p)->hc->kind == 0x47 /* TSN2_K_GEN */) {
    TsnObj2 *o = (TsnObj2 *)p;
    uint32_t cap = o->hc->cap;
    void *fr = (void *)(uintptr_t)o->s[cap];
    if (fr == (void *)&o->s[cap + 1]) {
      // A completed generator never resumes and tsn2_gen_trace ignores its frame.
      // No raw frame pointer needs pinning before relocation. Keep marking unchanged.
      if (!mark_live && tsn2_gen_frame_done(fr)) return;
      w = (const TsnV *)fr;
      // nw sits in TsnGFrame2; bound conservatively by remaining words in block
      uint32_t rem = hd->words > (1 + cap + 1) ? hd->words - (1 + cap + 1) : 0;
      nw = rem;
    }
  }
  for (uint32_t i = 0; i < nw; i++) {
    if (!(w[i] >> 48)) { if (mark_live) tsn2_gc_conservative(w[i]); else tsn2_gc_pin_only(w[i]); }
  }
}
TSN2_FN void tsn2_visit_exact_roots(void) {
  for (uint32_t i = 0; i < tsn2_gc.nroots; i++) tsn2_visit_v(tsn2_gc.roots[i]);
  for (uint32_t i = 0; i < tsn2_gc.noroots; i++) tsn2_visit_p((void **)(void *)tsn2_gc.oroots[i]);
  tsn2_visit_sec_roots();
#ifdef TSN2_VERIFY
  if (tsn2_empty_ro) {
    TsnObj2 *eo = tsn2_o(tsn2_empty_ro);
    if (eo->hc->kind != TSN2_K_PLAIN || eo->hc->nkeys != 0 || eo->hc->oflags != 0 || eo->hc->proto != tsn2_object_proto) {
      fprintf(stderr, "tsn2: verify failed: tsn2_empty_ro mutated (kind=%u nkeys=%u oflags=%u)\n", eo->hc->kind, eo->hc->nkeys, eo->hc->oflags);
      abort();
    }
  }
#endif
  tsn2_visit_hcs();
  for (uint32_t i = 0; i < tsn2_gc.ntracers; i++) tsn2_gc.tracers[i].fn(tsn2_gc.tracers[i].data);
}
TSN2_FN void tsn2_visit_roots(void) {
  tsn2_scan_stack();
  tsn2_scan_statics();
  for (TsnTmpRoots2 *t = tsn2_gc.tmps; t; t = t->prev) tsn2_scan_range((const char *)t->a, (const char *)t->a + t->n * 8);
  tsn2_visit_exact_roots();
}
// The barrier does not tell old from young blocks, so initialising stores into young blocks (pushes into a fresh array,
// stores into a new object after a call) dirty cards of the young ranges too. Those cards hold no old block: clear them
// before the scan (a card shared with an old neighbour at a range's edge stays). REPORT-v2gc round 3 item 2.
// (Only the cards that are dirty are written: a page of the table no store ever dirtied stays the system's zero page.)
TSN2_FN void tsn2_cards_zero(uint8_t *a, size_t n) {
  for (; n && ((uintptr_t)a & 7); a++, n--) if (*a) *a = 0;
  for (; n >= 8; a += 8, n -= 8) { uint64_t w; memcpy(&w, a, 8); if (w) memset(a, 0, 8); }
  for (; n; a++, n--) if (*a) *a = 0;
}
TSN2_FN void tsn2_cards_clear_young(void) {
  for (size_t r = 0; r < tsn2_gc.nyoung; r++) {
    // (a large block of raw data on its own — a buffer — has no slot a store could dirty a card for)
    if (tsn2_gc.young[r].b - tsn2_gc.young[r].a >= (64 << 10) && ((TsnGcHdr2 *)(void *)tsn2_gc.young[r].a)->kind == TSN2_GK_RAW
        && tsn2_gc.young[r].a + ((size_t)((TsnGcHdr2 *)(void *)tsn2_gc.young[r].a)->words + 1) * 8 == tsn2_gc.young[r].b) continue;
    size_t c0 = ((size_t)(tsn2_gc.young[r].a - tsn2_gc.lo) + TSN2_CARD_BYTES - 1) >> TSN2_CARD_SHIFT;
    size_t c1 = (size_t)(tsn2_gc.young[r].b - tsn2_gc.lo) >> TSN2_CARD_SHIFT;
    if (c1 > c0) tsn2_cards_zero(tsn2_gc.cards + c0, c1 - c0);
  }
}
// old-to-young edges: the old blocks overlapping dirty cards (value arrays: the slots inside the card). Clears the cards.
typedef uint64_t __attribute__((may_alias)) TsnWord2;
#include "tsn2_gchist.h"
TSN2_FN void tsn2_run_sort(TsnWord2 *v, size_t n, size_t w);
// Gather dirty old-space cards once (clearing them); in Phase 1 pin conservative targets of old CONS/GEN blocks on them.
TSN2_FN void tsn2_cards_gather_and_pin(void) {
  if (tsn2_gc.nyoung) {
    tsn2_run_sort((TsnWord2 *)(void *)tsn2_gc.young, tsn2_gc.nyoung, 2);
    tsn2_cards_clear_young();
  }
  tsn2_gc.ndcards = 0;
  char *top = tsn2_gc.hi;
  size_t ncards = ((size_t)(top - tsn2_gc.lo) + TSN2_CARD_BYTES - 1) >> TSN2_CARD_SHIFT;
  for (size_t c = 0; c < ncards; c++) {
    if ((c & 7) == 0 && c + 8 <= ncards) { uint64_t w; memcpy(&w, tsn2_gc.cards + c, 8); if (!w) { c += 7; continue; } }
    if (!tsn2_gc.cards[c]) continue;
    tsn2_gc.cards[c] = 0;
    if (tsn2_gc.ndcards == tsn2_gc.cdcards) {
      tsn2_gc.cdcards = tsn2_gc.cdcards ? tsn2_gc.cdcards * 2 : 256;
      tsn2_gc.dcards = (size_t *)realloc(tsn2_gc.dcards, sizeof(size_t) * tsn2_gc.cdcards);
      if (!tsn2_gc.dcards) tsn2_oom();
    }
    tsn2_gc.dcards[tsn2_gc.ndcards++] = c;
  }
  tsn2_gc.n_cards += tsn2_gc.ndcards;
  if (!tsn2_gc.nlo || !tsn2_gc.ndcards) return;
  // Phase 1 pass over dirty old cards: pin conservative raw-word targets of old CONS and embedded-frame GEN blocks
  char *lh = NULL, *lend = NULL;
  size_t yr = 0;
  for (size_t i = 0; i < tsn2_gc.ndcards; i++) {
    size_t cc = tsn2_gc.dcards[i];
    char *cs = tsn2_gc.lo + (cc << TSN2_CARD_SHIFT), *ce = cs + TSN2_CARD_BYTES < top ? cs + TSN2_CARD_BYTES : top;
    while (yr < tsn2_gc.nyoung && tsn2_gc.young[yr].b <= cs) yr++;
    char *h = lh && cs < lend ? lh
            : yr < tsn2_gc.nyoung && tsn2_gc.young[yr].a <= cs ? tsn2_gc.young[yr].b
            : tsn2_block_at(cs);
    while (h < ce) {
      TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
      char *end = h + ((size_t)hd->words + 1) * 8;
      if ((hd->mark & TSN2_M_EPOCH) == tsn2_gc.epoch && hd->kind != TSN2_GK_FREE && h != lh) {
        if (hd->kind == TSN2_GK_CONS || (hd->kind == TSN2_GK_OBJ && ((TsnObj2 *)(void *)(h + 8))->hc->kind == 0x47))
          tsn2_cons_pin_words(h + 8, true);
      }
      lh = h; lend = end; h = end;
    }
  }
}
// Phase 2 pass over gathered dirty old cards: trace all old blocks overlapping them (relocating unpinned nursery targets)
TSN2_FN void tsn2_scan_cards(void) {
  char *top = tsn2_gc.hi;
  char *lh = NULL, *lend = NULL;
  size_t yr = 0, nb = tsn2_gc.ndcards;
  const size_t *batch = tsn2_gc.dcards;
  for (size_t bi = 0; bi < nb; bi++) {
    if (bi + 4 < nb) {
      size_t g = batch[bi + 4] << (TSN2_CARD_SHIFT - 3), w = g >> 6;
      uint64_t m = tsn2_gc.starts[w] & (((g & 63) == 63) ? ~0ull : ((1ull << ((g & 63) + 1)) - 1));
      if (!m && w) m = tsn2_gc.starts[--w];
      if (m) { const char *ph = tsn2_gc.lo + ((w * 64 + 63 - (size_t)__builtin_clzll(m)) << 3); __builtin_prefetch(ph); __builtin_prefetch(ph + 64); }
      __builtin_prefetch(tsn2_gc.lo + (g << 3)); __builtin_prefetch(tsn2_gc.lo + (g << 3) + 64);
    }
    size_t cc = batch[bi];
    char *cs = tsn2_gc.lo + (cc << TSN2_CARD_SHIFT), *ce = cs + TSN2_CARD_BYTES < top ? cs + TSN2_CARD_BYTES : top;
    while (yr < tsn2_gc.nyoung && tsn2_gc.young[yr].b <= cs) yr++;
    char *h = lh && cs < lend ? lh
            : yr < tsn2_gc.nyoung && tsn2_gc.young[yr].a <= cs ? tsn2_gc.young[yr].b
            : tsn2_block_at(cs);
    while (h < ce) {
      TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
      char *end = h + ((size_t)hd->words + 1) * 8;
      if ((hd->mark & TSN2_M_EPOCH) == tsn2_gc.epoch && hd->kind != TSN2_GK_FREE) {
#ifdef TSN2_GC_PHASES
        if (__builtin_expect(tsn2_gc.stats > 1, 0)) tsn2_cardhist_note(h, h != lh);
#endif
        if (hd->kind == TSN2_GK_VALS) {
          TsnV *a = (TsnV *)(void *)(h + 8 > cs ? h + 8 : cs), *b = (TsnV *)(void *)(end < ce ? end : ce);
          for (; a < b; a++) tsn2_visit_v(a);
        } else if ((hd->kind == TSN2_GK_OBJ || hd->kind == TSN2_GK_CONS || hd->kind == TSN2_GK_REFS || hd->kind == TSN2_GK_STR) && h != lh) { tsn2_gc_vblock = h; tsn2_trace_block(h + 8); tsn2_gc_vblock = NULL; }
      }
      lh = h; lend = end;
      h = end;
    }
  }
}
// return the pages strictly inside [a, b) to the system (they read back as zero on Linux), when they are at least `min` bytes
TSN2_FN void tsn2_gc_release_min(char *a, char *b, size_t min) {
#ifdef __APPLE__
  uintptr_t pg = (uintptr_t)sysconf(_SC_PAGESIZE);
  if (pg < 4096) pg = 16384;
  uintptr_t pa = ((uintptr_t)a + pg - 1) & ~(pg - 1), pb = (uintptr_t)b & ~(pg - 1);
  if (pb > pa && pb - pa >= min) { madvise((void *)pa, pb - pa, MADV_FREE); TSN2_CNT(11, pb - pa); TSN2_CNT(4, 1); }
#else
  uintptr_t pa = ((uintptr_t)a + 4095) & ~(uintptr_t)4095, pb = (uintptr_t)b & ~(uintptr_t)4095;
  if (pb > pa && pb - pa >= min) { madvise((void *)pa, pb - pa, MADV_DONTNEED); TSN2_CNT(11, pb - pa); TSN2_CNT(4, 1); }
#endif
}
// (While the heap has transparent huge pages: whole 2 MiB pages only. Releasing part of one splits it, and the rest of it then
// faults back 4 KiB at a time when the heap grows into it again: minisearch took 76 000 page faults instead of 30 000, p-queue
// 14 000 instead of 7 000; REPORT-v2bun round 4. Peak RSS +0.5 %.)
TSN2_FN void tsn2_gc_release(char *a, char *b) {
  if (tsn2_thp_on) {
    a = (char *)(((uintptr_t)a + (2u << 20) - 1) & ~(uintptr_t)((2u << 20) - 1));
    b = (char *)((uintptr_t)b & ~(uintptr_t)((2u << 20) - 1));
    if (b <= a) return;
  }
  tsn2_gc_release_min(a, b, 256u << 10);
}
// clear the start bits of the granules [a, b) (word at a time)
TSN2_FN void tsn2_starts_clear(const char *a, const char *b) {
  size_t g0 = tsn2_gi(a), g1 = tsn2_gi(b);
  if (g0 >= g1) return;
  size_t w0 = g0 >> 6, w1 = (g1 - 1) >> 6;
  uint64_t m0 = ~0ull << (g0 & 63), m1 = ((g1 & 63) ? (1ull << (g1 & 63)) - 1 : ~0ull);
  if (w0 == w1) { tsn2_gc.starts[w0] &= ~(m0 & m1); return; }
  tsn2_gc.starts[w0] &= ~m0;
  if (w1 > w0 + 1) memset(&tsn2_gc.starts[w0 + 1], 0, (w1 - w0 - 1) * 8);
  tsn2_gc.starts[w1] &= ~m1;
}
// [run, e) is garbage (blocks whose start bits are still set): one free block (poisoned in verify mode). release: give
// its pages back to the system (major sweeps; a minor sweep keeps them: the young space is reused at once)
TSN2_FN void tsn2_free_run(char *run, char *e, bool release) {
  size_t g = (size_t)(e - run) >> 3;
  tsn2_starts_clear(run + 8, e);
  if (tsn2_gc.verify && g > 2) memset(run + 16, 0xDB, (g - 2) * 8);   // TSN2_POISON
  else if (release) tsn2_gc_release(run + 16, e);
  tsn2_free_put(run, g);
}
// sort n elements of w words by their first word: a merge sort of the runs already there. Young ranges and survivors come
// mostly in runs, up (bump allocation) or down (free blocks taken in the order they were freed), and their words differ.
TSN2_FN size_t tsn2_run_end(TsnWord2 *v, size_t n, size_t w, size_t i) {   // the end of the run at i (a falling one is turned round)
  size_t m = i + 1;
  if (m >= n) return m;
  if (v[m * w] >= v[i * w]) { while (m < n && v[m * w] >= v[(m - 1) * w]) m++; return m; }
  while (m < n && v[m * w] < v[(m - 1) * w]) m++;
  for (size_t a = i, b = m - 1; a < b; a++, b--) for (size_t x = 0; x < w; x++) { uint64_t t = v[a * w + x]; v[a * w + x] = v[b * w + x]; v[b * w + x] = t; }
  return m;
}
TSN2_FN void tsn2_run_sort(TsnWord2 *v, size_t n, size_t w) {
  if (!n) return;
  TsnWord2 *buf = NULL, *src = v, *dst = NULL;
  for (;;) {
    size_t i = 0, m = tsn2_run_end(src, n, w, 0);
    if (m >= n) break;
    if (!buf) { buf = (TsnWord2 *)malloc(n * w * 8); if (!buf) tsn2_oom(); }
    dst = src == v ? buf : v;
    for (;;) {
      size_t j = m < n ? tsn2_run_end(src, n, w, m) : m, a = i, b = m, o = i;
      while (a < m && b < j) {
        if (src[a * w] <= src[b * w]) { for (size_t x = 0; x < w; x++) dst[o * w + x] = src[a * w + x]; a++; }
        else { for (size_t x = 0; x < w; x++) dst[o * w + x] = src[b * w + x]; b++; }
        o++;
      }
      if (a < m) memcpy(dst + o * w, src + a * w, (m - a) * w * 8);
      else if (b < j) memcpy(dst + o * w, src + b * w, (j - b) * w * 8);
      if (j >= n) break;
      i = j; m = tsn2_run_end(src, n, w, i);
    }
    src = dst;
  }
  if (src != v) memcpy(v, src, n * w * 8);
  free(buf);
}
// mark (1) / unmark (0) the pages of the young ranges in ymap
TSN2_FN void tsn2_ymap_set(int v) {
  for (size_t r = 0; r < tsn2_gc.nyoung; r++) {
    size_t a = (size_t)(tsn2_gc.young[r].a - tsn2_gc.lo) >> 12, b = (size_t)(tsn2_gc.young[r].b - 1 - tsn2_gc.lo) >> 12;
    memset(tsn2_gc.ymap + a, v, b - a + 1);
  }
}
// TSN2_GC_STATS: time by phase (minor: roots, cards, marking from them, sweep; major: marking, sweep)
// (compiled in with -DTSN2_GC_PHASES only, e.g. tools/v2-libab.sh ABCF=-DTSN2_GC_PHASES: a program's .text stays as it was)
#ifdef TSN2_GC_PHASES
TSN2_VAR uint64_t tsn2_gc_ph[6];
#define TSN2_PH(i, t) do { if (tsn2_gc.stats) { uint64_t n_ = tsn2_gc_ns(); tsn2_gc_ph[i] += n_ - (t); (t) = n_; } } while (0)
#else
#define TSN2_PH(i, t) do { (void)(t); } while (0)
#endif
// Tile contiguous spans of pinned nursery pages (for sorted live block headers blks[0..nblks)):
// marks their 4 KiB pages npage=2, clears & rebuilds nstarts, and formats all gaps as TSN2_GK_FREE blocks.
// Returns total live bytes in blks[0..nblks).
TSN2_FN size_t tsn2_pin_tile_pages(char **blks, size_t nblks, size_t *new_pages_out) {
  size_t total_bytes = 0, npg = 0;
  size_t i = 0;
  while (i < nblks) {
    char *h0 = blks[i];
    size_t sz0 = ((size_t)((TsnGcHdr2 *)(void *)h0)->words + 1) * 8;
    size_t sp0 = (size_t)(h0 - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
    size_t sp1 = (size_t)(h0 + sz0 - 1 - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
    size_t j = i + 1;
    while (j < nblks) {
      char *hj = blks[j];
      size_t szj = ((size_t)((TsnGcHdr2 *)(void *)hj)->words + 1) * 8;
      size_t pj0 = (size_t)(hj - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
      size_t pj1 = (size_t)(hj + szj - 1 - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
      if (pj0 > sp1) break;
      if (pj1 > sp1) sp1 = pj1;
      j++;
    }
    for (size_t pg = sp0; pg <= sp1; pg++) {
      if (tsn2_gc.npage[pg] != 2) { tsn2_gc.npage[pg] = 2; npg++; }
    }
    char *span_a = tsn2_gc.nlo + (sp0 << TSN2_NPAGE_SHIFT);
    char *span_b = tsn2_gc.nlo + ((sp1 + 1) << TSN2_NPAGE_SHIFT);
    tsn2_nstarts_clear(span_a, span_b);
    char *cur = span_a;
    for (size_t k = i; k < j; k++) {
      char *h = blks[k];
      TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
      size_t sz = ((size_t)hd->words + 1) * 8;
      total_bytes += sz;
      if (h < cur) tsn2_gc_bad(h + 8, "overlapping pinned nursery block");
      if (h > cur) {
        size_t gg = (size_t)(h - cur) >> 3;
        TsnGcHdr2 *fhd = (TsnGcHdr2 *)(void *)cur;
        fhd->words = (uint32_t)(gg - 1); fhd->kind = TSN2_GK_FREE; fhd->mark = 0; fhd->aux = 0;
        tsn2_nstart_set(cur);
        if (tsn2_gc.verify && gg > 2) memset(cur + 16, 0xDB, (gg - 2) * 8);
      }
      tsn2_nstart_set(h);
      cur = h + sz;
    }
    if (cur < span_b) {
      size_t gg = (size_t)(span_b - cur) >> 3;
      TsnGcHdr2 *fhd = (TsnGcHdr2 *)(void *)cur;
      fhd->words = (uint32_t)(gg - 1); fhd->kind = TSN2_GK_FREE; fhd->mark = 0; fhd->aux = 0;
      tsn2_nstart_set(cur);
      if (tsn2_gc.verify && gg > 2) memset(cur + 16, 0xDB, (gg - 2) * 8);
    }
    i = j;
  }
  if (new_pages_out) *new_pages_out = npg;
  return total_bytes;
}
TSN2_FN void tsn2_pinned_classify(char *h) {
  TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
  if (hd->kind == TSN2_GK_RAW) return;
  if (hd->kind == TSN2_GK_STR && ((TsnStr2 *)(void *)(h + 8))->kind != TSN2_SROPE) return;
  if (tsn2_gc.npinned_refs == tsn2_gc.cpinned_refs) {
    tsn2_gc.cpinned_refs = tsn2_gc.cpinned_refs ? tsn2_gc.cpinned_refs * 2 : 128;
    tsn2_gc.pinned_refs = (char **)realloc(tsn2_gc.pinned_refs, sizeof(char *) * tsn2_gc.cpinned_refs);
    if (!tsn2_gc.pinned_refs) tsn2_oom();
  }
  tsn2_gc.pinned_refs[tsn2_gc.npinned_refs++] = h;
  if (hd->kind == TSN2_GK_CONS || (hd->kind == TSN2_GK_OBJ && ((TsnObj2 *)(void *)(h + 8))->hc->kind == 0x47)) {
    if (tsn2_gc.npinned_cons == tsn2_gc.cpinned_cons) {
      tsn2_gc.cpinned_cons = tsn2_gc.cpinned_cons ? tsn2_gc.cpinned_cons * 2 : 64;
      tsn2_gc.pinned_cons = (char **)realloc(tsn2_gc.pinned_cons, sizeof(char *) * tsn2_gc.cpinned_cons);
      if (!tsn2_gc.pinned_cons) tsn2_oom();
    }
    tsn2_gc.pinned_cons[tsn2_gc.npinned_cons++] = h;
  }
}
// Register a quarantined (npage == 2) nursery block in pinned_refs[] when its header kind transitions RAW -> VALS.
TSN2_FN void tsn2_gc_note_pinned_refs(void *p) {
  if (!p || !tsn2_gc_isnursery(p)) return;
  size_t pg = (size_t)((const char *)p - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
  if (tsn2_gc.npage[pg] != 2) return;
  char *h = (char *)TSN2_HDR(p);
  for (size_t i = tsn2_gc.npinned_refs; i-- > 0;) if (tsn2_gc.pinned_refs[i] == h) return;
  if (tsn2_gc.npinned_refs == tsn2_gc.cpinned_refs) {
    tsn2_gc.cpinned_refs = tsn2_gc.cpinned_refs ? tsn2_gc.cpinned_refs * 2 : 128;
    tsn2_gc.pinned_refs = (char **)realloc(tsn2_gc.pinned_refs, sizeof(char *) * tsn2_gc.cpinned_refs);
    if (!tsn2_gc.pinned_refs) tsn2_oom();
  }
  tsn2_gc.pinned_refs[tsn2_gc.npinned_refs++] = h;
}
TSN2_FN void tsn2_minor(void) {
  uint64_t t0 = tsn2_gc.stats ? tsn2_gc_ns() : 0, tp = t0;
  tsn2_gc.phase = 1;
  tsn2_gc.cur = tsn2_gc.epoch;
  uint64_t prev_prom = tsn2_gc.n_promoted;
  tsn2_npin_n = 0;
  tsn2_promo_bytes = 0;
  if (tsn2_gc.nyoung) tsn2_ymap_set(1);

  // ---- Phase 1 (Pin First): scan ALL conservative / non-relocatable sources before copying anything ----
  tsn2_gc.minor_stage = 1;
  tsn2_scan_stack();
  tsn2_scan_statics();
  for (TsnTmpRoots2 *t = tsn2_gc.tmps; t; t = t->prev) tsn2_scan_range((const char *)t->a, (const char *)t->a + t->n * 8);
  if (tsn2_gc.nlo) {
    tsn2_pin_hcs();
    // Quarantined old CONS/GEN blocks on npage == 2 pages: pin & mark their conservative raw targets
    for (size_t i = 0; i < tsn2_gc.npinned_cons; i++) {
      TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)tsn2_gc.pinned_cons[i];
      if (hd->kind == TSN2_GK_CONS || (hd->kind == TSN2_GK_OBJ && ((TsnObj2 *)(void *)(hd + 1))->hc->kind == 0x47))
        tsn2_cons_pin_words(hd + 1, true);
    }
    // Active-nursery CONS / suspended GEN blocks: pre-pin their conservative raw targets WITHOUT marking them live
    for (size_t i = 0; i < tsn2_gc.nncons; i++) tsn2_cons_pin_words(tsn2_gc.ncons[i], false);
  }
  TSN2_PH(0, tp);
  tsn2_cards_gather_and_pin();

  // ---- Phase 2 (Copy & Forward): relocate all unpinned live nursery blocks sequentially into old space ----
  tsn2_gc.minor_stage = 2;
  tsn2_visit_exact_roots();
  // Quarantined old pointer-bearing pinned nursery blocks (remembered set for mutations into pinned nursery pages)
  size_t prev_pinned_refs = tsn2_gc.npinned_refs;
  for (size_t i = 0; i < prev_pinned_refs; i++) {
    char *h = tsn2_gc.pinned_refs[i];
    TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
    if (hd->kind == TSN2_GK_RAW) continue;
    tsn2_gc_vblock = h; tsn2_trace_block(h + 8); tsn2_gc_vblock = NULL;
  }
  tsn2_scan_cards();
  TSN2_PH(1, tp);
  tsn2_drain();
  tsn2_gc_weak_done();
  if (tsn2_gc.n_promoted != prev_prom) { tsn2_gc.reloc_seq++; tsn2_gc.reloc_major_seq++; }
  TSN2_PH(2, tp);
  if (tsn2_gc.stats > 1) tsn2_gchist_walk(true);
  tsn2_promo_seal();
  if (tsn2_gc.nyoung) tsn2_ymap_set(0);

  // ---- Phase 3: quarantine newly-pinned nursery pages, wipe & reset unpinned nursery pages, sweep old young[] ----
  size_t new_pinned_bytes = 0;
  if (tsn2_gc.nlo) {
    if (tsn2_npin_n) {
      tsn2_run_sort((TsnWord2 *)(void *)tsn2_npin_v, tsn2_npin_n, 1);
      size_t added_pages = 0;
      new_pinned_bytes = tsn2_pin_tile_pages(tsn2_npin_v, tsn2_npin_n, &added_pages);
      tsn2_gc.npinned_pages += added_pages;
      tsn2_gc.pinned_bytes += new_pinned_bytes;
      if (tsn2_gc.npinned + tsn2_npin_n > tsn2_gc.cpinned) {
        size_t nc = tsn2_gc.cpinned ? tsn2_gc.cpinned * 2 : 256;
        while (nc < tsn2_gc.npinned + tsn2_npin_n) nc *= 2;
        tsn2_gc.pinned = (char **)realloc(tsn2_gc.pinned, sizeof(char *) * nc);
        if (!tsn2_gc.pinned) tsn2_oom();
        tsn2_gc.cpinned = nc;
      }
      memcpy(tsn2_gc.pinned + tsn2_gc.npinned, tsn2_npin_v, sizeof(char *) * tsn2_npin_n);
      tsn2_gc.npinned += tsn2_npin_n;
      for (size_t i = 0; i < tsn2_npin_n; i++) tsn2_pinned_classify(tsn2_npin_v[i]);
    }
    // Reset all unpinned active nursery pages (npage == 1 -> 0) in O(active pages)
    size_t min_free_pg = tsn2_gc.nnpages;
    for (size_t r = 0; r < tsn2_gc.nnruns; r++) {
      char *a = tsn2_gc.nruns[r].a;
      char *pe = (char *)(((uintptr_t)tsn2_gc.nruns[r].b + TSN2_NPAGE_BYTES - 1) & ~(uintptr_t)(TSN2_NPAGE_BYTES - 1));
      size_t p0 = (size_t)(a - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
      size_t p1 = (size_t)(pe - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
      for (size_t pg = p0; pg < p1; pg++) {
        if (tsn2_gc.npage[pg] == 1) {
          tsn2_gc.npage[pg] = 0;
          if (pg < min_free_pg) min_free_pg = pg;
          memset(&tsn2_gc.nstarts[pg << (TSN2_NPAGE_SHIFT - 9)], 0, TSN2_NPAGE_BYTES >> 6);
          if (tsn2_gc.verify) memset(tsn2_gc.nlo + (pg << TSN2_NPAGE_SHIFT), 0xDB, TSN2_NPAGE_BYTES);
        }
      }
    }
    size_t survived_nursery = tsn2_promo_bytes + new_pinned_bytes;
    tsn2_gc.used += survived_nursery;
    if (tsn2_gc.used > tsn2_gc.peak) tsn2_gc.peak = tsn2_gc.used;
    if (tsn2_gc.nursery_bytes > survived_nursery) tsn2_gc.freed_minor += tsn2_gc.nursery_bytes - survived_nursery;
    if (min_free_pg < tsn2_gc.nfirst_free) tsn2_gc.nfirst_free = min_free_pg;
    tsn2_gc.nscan = tsn2_gc.nfirst_free;
    tsn2_gc.nnruns = 0;
    tsn2_gc.nncons = 0;
    tsn2_gc.nursery_bytes = 0;
  }
  size_t freed = 0;
  TSN2_CNT(0, tsn2_gc.nyoung);
  for (size_t r = tsn2_gc.nyoung; r-- > 0;) {
    char *a = tsn2_gc.young[r].a, *b = tsn2_gc.young[r].b, *cur = a;
    if (r >= 3) {
      size_t pg = tsn2_gi(tsn2_gc.young[r - 3].a);
      for (uint64_t t = tsn2_gc.starts[pg >> 6] & (~0ull << (pg & 63)); t; t &= t - 1) __builtin_prefetch(tsn2_gc.lo + (((pg & ~(size_t)63) + (size_t)__builtin_ctzll(t)) << 3));
    }
    { TsnGcHdr2 *ha = (TsnGcHdr2 *)(void *)a;
      if (a + ((size_t)ha->words + 1) * 8 == b) {
        if (ha->kind != TSN2_GK_FREE && (ha->mark & TSN2_M_EPOCH) == tsn2_gc.epoch) continue;
        size_t g = (size_t)(b - a) >> 3;
        freed += (size_t)(b - a); TSN2_CNT(b - a < 128 ? 1 : b - a < 1024 ? 2 : 3, 1);
        if (tsn2_gc.verify && g > 2) memset(a + 16, 0xDB, (g - 2) * 8);
        tsn2_free_put(a, g);
        continue;
      } }
    for (size_t g = tsn2_gi(a), g1 = tsn2_gi(b); g < g1;) {
      size_t w = g >> 6;
      if (w + 2 <= (g1 - 1) >> 6) for (uint64_t t = tsn2_gc.starts[w + 2]; t; t &= t - 1) __builtin_prefetch(tsn2_gc.lo + (((w + 2) * 64 + (size_t)__builtin_ctzll(t)) << 3));
      uint64_t m = tsn2_gc.starts[w] & (~0ull << (g & 63));
      if (w == g1 >> 6) m &= (1ull << (g1 & 63)) - 1;
      for (; m; m &= m - 1) {
        char *s = tsn2_gc.lo + ((w * 64 + (size_t)__builtin_ctzll(m)) << 3);
        TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)s;
        if ((hd->mark & TSN2_M_EPOCH) != tsn2_gc.epoch) continue;
        if (s < cur) tsn2_gc_bad(s, "young survivor inside another block");
        if (s > cur) { freed += (size_t)(s - cur); TSN2_CNT(s - cur < 128 ? 1 : s - cur < 1024 ? 2 : 3, 1); tsn2_free_run(cur, s, false); }
        cur = s + ((size_t)hd->words + 1) * 8;
      }
      g = (w + 1) << 6;
    }
    if (cur < b) { freed += (size_t)(b - cur); TSN2_CNT(b - cur < 128 ? 1 : b - cur < 1024 ? 2 : 3, 1); tsn2_free_run(cur, b, false); }
    else if (cur > b) tsn2_gc_bad(cur, "young survivor beyond its range");
  }
  TSN2_PH(3, tp);
  tsn2_gc.used -= freed;
  tsn2_gc.freed_minor += freed;
  tsn2_gc.ndcards = 0;
  tsn2_gc.minor_stage = 0;
  tsn2_gc.phase = 0;
  tsn2_gc.n_minor++;
  if (tsn2_gc.stats) { uint64_t d = tsn2_gc_ns() - t0; tsn2_gc.ns_minor += d; if (d > tsn2_gc.max_minor) tsn2_gc.max_minor = d; }
}
TSN2_FN void tsn2_major(void) {
  uint64_t t0 = tsn2_gc.stats ? tsn2_gc_ns() : 0, tp = t0;
  // Release any reserved promotion tail into [lo, hi) so the major sweep coalesces it and can retract hi
  tsn2_promo_seal();
  tsn2_gc.promo_top = tsn2_gc.promo_end = NULL;
  tsn2_gc.phase = 2;
  tsn2_gc.cur = (uint8_t)(3 - tsn2_gc.epoch);
  if (!tsn2_live) tsn2_live = (uint64_t *)tsn2_gc_map(TSN2_HEAP_RESERVE >> 7);
  uint64_t prev_prom = tsn2_gc.n_promoted;
  tsn2_live_bytes = tsn2_live_raw = 0;
  // Clear transient pins on npage==2 blocks, then scan ALL conservative sources first before exact evacuation
  if (tsn2_gc.nlo) {
    for (size_t i = 0; i < tsn2_gc.npinned; i++) ((TsnGcHdr2 *)(void *)tsn2_gc.pinned[i])->mark &= (uint8_t)~TSN2_M_TPIN;
    tsn2_cards_gather_and_pin();
    tsn2_gc.ndcards = 0;
    for (size_t i = 0; i < tsn2_gc.npinned_cons; i++) {
      TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)tsn2_gc.pinned_cons[i];
      if (hd->kind == TSN2_GK_CONS || (hd->kind == TSN2_GK_OBJ && ((TsnObj2 *)(void *)(hd + 1))->hc->kind == 0x47))
        tsn2_cons_pin_words(hd + 1, false);
    }
  }
  tsn2_visit_roots();
  tsn2_drain();
  tsn2_gc_weak_done();
  if (tsn2_gc.n_promoted != prev_prom) { tsn2_gc.reloc_seq++; tsn2_gc.reloc_major_seq++; }
  // Seal any promotion chunk populated by evacuating unpinned npage==2 blocks before sweeping [lo, hi)
  tsn2_promo_seal();
  tsn2_gc.promo_top = tsn2_gc.promo_end = NULL;
  TSN2_PH(4, tp);
  if (tsn2_gc.stats > 1) tsn2_gchist_walk(true);
  // sweep old space: blocks not marked in this collection and free neighbours coalesce into one free block; free lists
  // are rebuilt in ascending address order (tail-append) so subsequent allocations pack toward lo and allow hi to retract
  memset(tsn2_gc.bucket, 0, sizeof tsn2_gc.bucket);
  tsn2_gc.smallg = 0;
  memset(tsn2_gc.bktmap, 0, sizeof tsn2_gc.bktmap);
  memset(tsn2_gc.big, 0, sizeof tsn2_gc.big);
  memset(tsn2_gc_big_tail, 0, sizeof tsn2_gc_big_tail);
  tsn2_gc_mid_bytes = 0;
  memset(tsn2_gc.bigmap, 0, sizeof tsn2_gc.bigmap);
  void **bkt_tail[TSN2_NBUCKET];
  for (unsigned i = 0; i < TSN2_NBUCKET; i++) bkt_tail[i] = &tsn2_gc.bucket[i];
  size_t live = tsn2_live_bytes, raw = tsn2_live_raw;
  char *top = tsn2_gc.hi, *run = NULL;
  for (size_t w = 0, w1 = (tsn2_gi(top) + 63) >> 6; w < w1; w++) {
    uint64_t m = tsn2_gc.starts[w];
    if (!m) continue;
    uint64_t lv = tsn2_live[w >> 1] >> ((w & 1) << 5);
    for (; m; m &= m - 1) {
      unsigned b = (unsigned)__builtin_ctzll(m);
      char *s = tsn2_gc.lo + ((w * 64 + b) << 3);
      if (s >= top) break;
      bool lb = lv >> (b >> 1) & 1;
      if (lb && (tsn2_gc.starts[w] >> (b ^ 1) & 1)) { TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)s; lb = hd->kind != TSN2_GK_FREE && (hd->mark & TSN2_M_EPOCH) == tsn2_gc.cur; }
      if (lb) {
        if (run) {
          size_t g = (size_t)(s - run) >> 3;
          tsn2_starts_clear(run + 8, s);
          if (tsn2_gc.verify && g > 2) memset(run + 16, 0xDB, (g - 2) * 8);
          TsnGcHdr2 *fhd = (TsnGcHdr2 *)(void *)run;
          fhd->words = (uint32_t)(g - 1); fhd->kind = TSN2_GK_FREE; fhd->mark = 0;
          tsn2_start_set(run);
          if (g >= TSN2_HOLE_MIN) {
            void **link = (void **)(void *)(run + 8);
            *link = NULL;
            if (g < TSN2_NBUCKET) { tsn2_gc.smallg += g; *bkt_tail[g] = run; bkt_tail[g] = link; tsn2_gc.bktmap[g >> 6] |= 1ull << (g & 63); }
            else {
              unsigned bn = tsn2_bin(g);
              if (bn >= TSN2_MID_LO && bn < TSN2_MID_HI) tsn2_gc_mid_bytes += g * 8;
              if (!tsn2_gc.big[bn]) { tsn2_gc.big[bn] = tsn2_gc_big_tail[bn] = run; tsn2_gc.bigmap[bn >> 6] |= 1ull << (bn & 63); }
              else { *(void **)(void *)((char *)tsn2_gc_big_tail[bn] + 8) = run; tsn2_gc_big_tail[bn] = run; }
            }
          }
          run = NULL;
        }
      }
      else if (!run) { run = s; __builtin_prefetch(s, 1); }
    }
  }
  // Sweep quarantined pinned nursery pages: reclaim any npage == 2 page whose pinned blocks all died.
  // Only re-tile pages that actually lost a dead block (avoids O(pinned_pages) re-tiling/poisoning when all survive).
  if (tsn2_gc.nlo && tsn2_gc.npinned) {
    size_t old_np = tsn2_gc.npinned, kept = 0;
    for (size_t i = 0; i < old_np; i++) {
      char *h = tsn2_gc.pinned[i];
      TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
      if (hd->kind != TSN2_GK_FREE && !(hd->mark & TSN2_M_FWD) && (hd->mark & TSN2_M_EPOCH) == tsn2_gc.cur) tsn2_gc.pinned[kept++] = h;
      else {
        size_t sz = ((size_t)hd->words + 1) * 8;
        size_t p0 = (size_t)(h - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
        size_t p1 = (size_t)(h + sz - 1 - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
        for (size_t pg = p0; pg <= p1; pg++) if (tsn2_gc.npage[pg] == 2) tsn2_gc.npage[pg] = 3;   // page had a death
      }
    }
    if (kept < old_np) {
      tsn2_gc.npinned = kept;
      tsn2_gc.npinned_refs = 0;
      tsn2_gc.npinned_cons = 0;
      // Propagate npage == 3 across any surviving multi-page block straddling a death-touched page so its
      // entire page span is cleanly re-tiled together (never leaving a neighbor on a shared page un-tiled).
      for (bool prop = true; prop;) {
        prop = false;
        for (size_t i = 0; i < kept; i++) {
          char *h = tsn2_gc.pinned[i];
          size_t sz = ((size_t)((TsnGcHdr2 *)(void *)h)->words + 1) * 8;
          size_t p0 = (size_t)(h - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
          size_t p1 = (size_t)(h + sz - 1 - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
          if (p0 == p1) continue;
          bool has3 = false, has2 = false;
          for (size_t pg = p0; pg <= p1; pg++) { if (tsn2_gc.npage[pg] == 3) has3 = true; else if (tsn2_gc.npage[pg] == 2) has2 = true; }
          if (has3 && has2) { for (size_t pg = p0; pg <= p1; pg++) tsn2_gc.npage[pg] = 3; prop = true; }
        }
      }
      // Collect only surviving blocks on death-touched (npage == 3) pages to re-tile, plus rebuild refs/cons lists
  tsn2_npin_n = 0;
      size_t live_bytes_pin = 0;
      for (size_t i = 0; i < kept; i++) {
        char *h = tsn2_gc.pinned[i];
        TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
        size_t sz = ((size_t)hd->words + 1) * 8;
        live_bytes_pin += sz;
        tsn2_pinned_classify(h);
        size_t p0 = (size_t)(h - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
        size_t p1 = (size_t)(h + sz - 1 - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
        bool touched = false;
        for (size_t pg = p0; pg <= p1; pg++) if (tsn2_gc.npage[pg] == 3) { touched = true; break; }
        if (touched) {
          if (tsn2_npin_n == tsn2_npin_c) {
            tsn2_npin_c = tsn2_npin_c ? tsn2_npin_c * 2 : 128;
            tsn2_npin_v = (char **)realloc(tsn2_npin_v, sizeof(char *) * tsn2_npin_c);
            if (!tsn2_npin_v) tsn2_oom();
          }
          tsn2_npin_v[tsn2_npin_n++] = h;
        }
      }
      tsn2_gc.pinned_bytes = live_bytes_pin;
      if (tsn2_npin_n) {
        tsn2_run_sort((TsnWord2 *)(void *)tsn2_npin_v, tsn2_npin_n, 1);
        tsn2_pin_tile_pages(tsn2_npin_v, tsn2_npin_n, NULL);
      }
      size_t np_hi = (size_t)(tsn2_gc.nhi - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
      size_t min_free = tsn2_gc.nfirst_free, freed_pages = 0;
      for (size_t pg = 0; pg < np_hi; pg++) {
        if (tsn2_gc.npage[pg] == 3) {
          tsn2_gc.npage[pg] = 0;
          freed_pages++;
          if (pg < min_free) min_free = pg;
          memset(&tsn2_gc.nstarts[pg << (TSN2_NPAGE_SHIFT - 9)], 0, TSN2_NPAGE_BYTES >> 6);
          if (tsn2_gc.verify) memset(tsn2_gc.nlo + (pg << TSN2_NPAGE_SHIFT), 0xDB, TSN2_NPAGE_BYTES);
        }
      }
      tsn2_gc.npinned_pages -= freed_pages;
      tsn2_gc.nfirst_free = min_free;
      tsn2_gc.nscan = min_free;
    }
    size_t np_next = tsn2_gc.npinned_pages * 2;
    size_t np_min = (16u << 20) >> TSN2_NPAGE_SHIFT;
    tsn2_gc_next_pin_pages = np_next > np_min ? np_next : np_min;
    tsn2_gc_idle_pin_pages = tsn2_gc.npinned_pages + tsn2_gc.npinned_pages / 4 + ((4u << 20) >> TSN2_NPAGE_SHIFT);
  }
#ifdef __APPLE__
  memset(tsn2_live, 0, ((size_t)(top - tsn2_gc.lo) >> 7) + 8);
#endif
  tsn2_gc_release_min((char *)tsn2_live, (char *)tsn2_live + ((size_t)(top - tsn2_gc.lo) >> 7) + 4096, 0);
  tsn2_cards_zero(tsn2_gc.cards, ((size_t)(top - tsn2_gc.lo) >> TSN2_CARD_SHIFT) + 1);
  tsn2_gc.epoch = tsn2_gc.cur;
  tsn2_gc.used = live;
  tsn2_gc.live_major = live;
  tsn2_gc.raw_major = raw;
  size_t grow = (size_t)((double)live * tsn2_gc.growth);
  if (tsn2_gc.growth == 2.0 && live > (32u << 20)) {
    size_t smooth = live + live / 3 + (8u << 20);
    if (smooth < grow) grow = smooth;
  }
  tsn2_gc.next_major = grow > tsn2_gc.old_min ? grow : tsn2_gc.old_min;
  // Retract hi over any free tail first so span_after reflects actual committed heap span.
  if (run) {
    tsn2_starts_clear(run, top);
    tsn2_gc.hi = run;
  }
  size_t span_after = (size_t)(tsn2_gc.hi - tsn2_gc.lo);
  size_t span_goal = tsn2_gc.next_major + tsn2_gc.next_major / 6 + tsn2_gc.young_budget;
  // Lower frag trigger to span_after > next_major + young_budget (for heaps > 32 MiB so small THP heaps don't thrash);
  // keep fragmented old-space under MADV_NOHUGEPAGE and release >= 4 KiB pure-free interior runs, applying `keep` to
  // top/largest reuse chunks first so hot working-set memory stays resident while stale interior holes are unmapped.
  bool frag = span_after > (32u << 20) && span_after > tsn2_gc.next_major + tsn2_gc.young_budget;
  if (tsn2_gc.nlo && span_after > (32u << 20)) { tsn2_old_frag = true; tsn2_gc_old_thp(false); }
  size_t keep = tsn2_gc.next_major > live ? tsn2_gc.next_major - live : 0;
  size_t max_keep = frag ? (4u << 20) : (24u << 20);
  if (keep > max_keep) keep = max_keep;
  if (!tsn2_gc.verify) {   // (verification keeps the poison in freed memory)
    if (frag) { tsn2_old_frag = true; tsn2_gc_old_thp(false); }
    else if (!tsn2_gc.nlo && span_after <= tsn2_gc.next_major) tsn2_old_frag = false;
    else if (span_after <= (32u << 20)) tsn2_old_frag = false;
    if (run && (size_t)(top - run) > keep) {
      if (frag) tsn2_gc_release_min(run + keep, top, 4096);
      else tsn2_gc_release(run + keep, top);
      keep = 0;
    } else if (run) keep -= (size_t)(top - run);
    for (unsigned l = TSN2_NBIN; l-- > 8;) for (char *b = (char *)tsn2_gc.big[l]; b; b = *(char **)(void *)(b + 8)) {
      size_t sz = ((size_t)((TsnGcHdr2 *)(void *)b)->words + 1) * 8;
      if (sz <= keep) { keep -= sz; continue; }
      if (frag) tsn2_gc_release_min(b + 16 + keep, b + sz, 4096);
      else tsn2_gc_release(b + 16 + keep, b + sz);
      keep = 0;
    }
  }
  // Cap next_span to max(span_goal, live * 1.5 + young_budget + 12 MiB) instead of ratcheting span_after + next_major;
  // if span_after already exceeds the cap (pinned high-address survivor), give modest headroom so we don't thrash.
  size_t span_cap = live + live / 2 + (12u << 20) + tsn2_gc.young_budget;
  if (span_goal > span_cap) span_cap = span_goal;
  size_t span_pad = tsn2_gc.next_major / 2 > (16u << 20) ? tsn2_gc.next_major / 2 : (16u << 20);
  tsn2_gc_next_span = span_after <= span_cap ? span_cap : span_after + span_pad;
  size_t idle_pad = live / 4 + (16u << 20);
  tsn2_gc_idle_span = span_after + idle_pad > span_goal ? span_after + idle_pad : span_goal;
  TSN2_PH(5, tp);
  tsn2_gc.phase = 0;
  tsn2_gc.n_major++;
  if (tsn2_gc.stats) { uint64_t d = tsn2_gc_ns() - t0; tsn2_gc.ns_major += d; if (d > tsn2_gc.max_major) tsn2_gc.max_major = d; }
}
// Heap verification (after a collection): old space and quarantined pinned nursery pages are cleanly tiled, zero active
// nursery pages remain, every live block has current epoch (and no forwarding flag), and every reference is valid.
TSN2_FN void tsn2_gc_verify(void) {
  tsn2_gc.phase = 3;
  char *h = tsn2_gc.lo;
  while (h < tsn2_gc.hi) {
    if (!(tsn2_gc.starts[tsn2_gi(h) >> 6] & (1ull << (tsn2_gi(h) & 63)))) tsn2_gc_bad(h, "block without a start bit");
    TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
    char *end = h + ((size_t)hd->words + 1) * 8;
    if (end > tsn2_gc.hi) tsn2_gc_bad(h, "block beyond the heap");
    for (char *q = h + 8; q < end && q < h + 4096; q += 8)
      if (tsn2_gc.starts[tsn2_gi(q) >> 6] & (1ull << (tsn2_gi(q) & 63))) tsn2_gc_bad(q, "start bit inside a block");
    if (hd->kind != TSN2_GK_FREE) {
      if ((hd->mark & TSN2_M_EPOCH) != tsn2_gc.epoch || (hd->mark & TSN2_M_FWD)) tsn2_gc_bad(h, "unswept or forwarded block in old space");
      if (hd->kind == TSN2_GK_VALS || hd->kind == TSN2_GK_CONS || hd->kind == TSN2_GK_REFS || hd->kind == TSN2_GK_OBJ) {
        tsn2_gc_vblock = h;
        for (uint32_t i = 0; i < hd->words; i++)
          if (((const uint64_t *)(void *)(h + 8))[i] == TSN2_POISON) tsn2_gc_bad(h + 8 + 8 * i, "unwritten word of a tsn2_alloc_noinit block");
      }
      tsn2_gc_vblock = h;
      tsn2_trace_block(h + 8);
      tsn2_gc_vblock = NULL;
    }
    h = end;
  }
  // Verify nursery: no npage == 1 active pages remain; every npage == 2 span is cleanly tiled with valid live blocks
  if (tsn2_gc.nlo) {
    size_t np_hi = (size_t)(tsn2_gc.nhi - tsn2_gc.nlo) >> TSN2_NPAGE_SHIFT;
    for (size_t pg = 0; pg < np_hi;) {
      if (tsn2_gc.npage[pg] == 1) tsn2_gc_bad(tsn2_gc.nlo + (pg << TSN2_NPAGE_SHIFT), "unwiped active nursery page after collection");
      if (tsn2_gc.npage[pg] != 2) { pg++; continue; }
      size_t pg1 = pg + 1;
      while (pg1 < np_hi && tsn2_gc.npage[pg1] == 2) pg1++;
      char *nh = tsn2_gc.nlo + (pg << TSN2_NPAGE_SHIFT), *nend = tsn2_gc.nlo + (pg1 << TSN2_NPAGE_SHIFT);
      while (nh < nend) {
        if (!(tsn2_gc.nstarts[tsn2_ngi(nh) >> 6] & (1ull << (tsn2_ngi(nh) & 63)))) tsn2_gc_bad(nh, "pinned nursery block without a start bit");
        TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)nh;
        char *end = nh + ((size_t)hd->words + 1) * 8;
        if (end > nend) tsn2_gc_bad(nh, "pinned nursery block beyond pinned span");
        if (hd->kind != TSN2_GK_FREE) {
          if ((hd->mark & TSN2_M_EPOCH) != tsn2_gc.epoch || (hd->mark & TSN2_M_FWD)) tsn2_gc_bad(nh, "invalid mark on pinned nursery block");
          if (hd->kind == TSN2_GK_VALS || hd->kind == TSN2_GK_CONS || hd->kind == TSN2_GK_REFS || hd->kind == TSN2_GK_OBJ) {
            tsn2_gc_vblock = nh;
            for (uint32_t i = 0; i < hd->words; i++)
              if (((const uint64_t *)(void *)(nh + 8))[i] == TSN2_POISON) tsn2_gc_bad(nh + 8 + 8 * i, "unwritten word in pinned nursery block");
          }
          tsn2_gc_vblock = nh;
          tsn2_trace_block(nh + 8);
          tsn2_gc_vblock = NULL;
        }
        nh = end;
      }
      pg = pg1;
    }
  }
  for (uint32_t i = 0; i < tsn2_gc.nroots; i++) tsn2_visit_v(tsn2_gc.roots[i]);
  for (uint32_t i = 0; i < tsn2_gc.noroots; i++) tsn2_visit_p((void **)(void *)tsn2_gc.oroots[i]);
  tsn2_visit_sec_roots();
#ifdef TSN2_VERIFY
  if (tsn2_empty_ro) {
    TsnObj2 *eo = tsn2_o(tsn2_empty_ro);
    if (eo->hc->kind != TSN2_K_PLAIN || eo->hc->nkeys != 0 || eo->hc->oflags != 0 || eo->hc->proto != tsn2_object_proto) {
      fprintf(stderr, "tsn2: verify failed: tsn2_empty_ro mutated (kind=%u nkeys=%u oflags=%u)\n", eo->hc->kind, eo->hc->nkeys, eo->hc->oflags);
      abort();
    }
  }
#endif
  tsn2_visit_hcs();
  for (uint32_t i = 0; i < tsn2_gc.ntracers; i++) tsn2_gc.tracers[i].fn(tsn2_gc.tracers[i].data);
  tsn2_gc.phase = 0;
}
// noinline with the registers spilled into this frame: the stack scan (called below it) sees every register value
TSN2_FN size_t tsn2_nursery_cap(void) {
  if (tsn2_nursery_max) return tsn2_nursery_max;   // fixed by TSN2_GC_NURSERY
  size_t raw = tsn2_gc.raw_major < tsn2_gc.next_major ? tsn2_gc.raw_major : tsn2_gc.next_major;
  size_t c = (tsn2_gc.next_major - raw) / 2;
  return c < (16u << 20) ? 16u << 20 : c > (64u << 20) ? 64u << 20 : c;
}
TSN2_FN __attribute__((noinline)) void tsn2_gc_collect(bool major) {
  tsn2_noindex_p = NULL;   // tsn2_chain_noindex_c remembers classes by address: not across a collection
  if (tsn2_gc.inhibit || tsn2_gc.phase) return;
#ifdef __APPLE__
  jmp_buf jb_; (void)setjmp(jb_); __asm__ volatile("" : : "r"(jb_) : "memory");
#else
  __builtin_unwind_init();
#endif
  tsn2_hole_retire();
  tsn2_gc.alloc_bytes += tsn2_gc.young_bytes + tsn2_gc.nursery_bytes;
  size_t old_used = tsn2_gc.used > tsn2_gc.young_bytes ? tsn2_gc.used - tsn2_gc.young_bytes : 0;
  if (major || old_used > tsn2_gc.next_major
      || (tsn2_gc_next_span && (size_t)(tsn2_gc.hi - tsn2_gc.lo) > tsn2_gc_next_span)
      || (tsn2_gc.nreserve && tsn2_gc.npinned_pages > tsn2_gc_next_pin_pages)) major = true;
  tsn2_turn_pend = false;
  if (major) {
    // Evacuate active nursery first so major GC sweeps old space + quarantined pinned pages cleanly
    if (tsn2_gc.nnruns > 0 || tsn2_gc.nyoung > 0) {
      tsn2_minor();
      tsn2_gc.nyoung = 0;
      tsn2_gc.young_bytes = 0;
      if (!tsn2_sl_busy) tsn2_sln = 0;   // major GC will re-collect only truly live slices
    }
    tsn2_major();
  } else {
    tsn2_minor();
  }
  tsn2_gc_thp(true);   // keep nursery on THP (and old space NOHUGEPAGE when nursery is enabled)
  tsn2_hcs_seen = tsn2_nhcs;
#ifdef TSN2_EMBED
  // Small repeated calls should not eventually pay for a full-sized nursery.
  // Estimate allocation pressure per allocating host call. Grow as usual above
  // 8 KiB, hold between 4 and 8 KiB, and halve at or below 4 KiB. Keeping
  // distinct thresholds avoids oscillation. An explicit size always wins.
  uint32_t entries = tsn2_embed_entries;
  tsn2_embed_entries = 0;
  if (!tsn2_nursery_max && entries >= tsn2_gc.young_budget / 8192) {
    if (entries >= tsn2_gc.young_budget / 4096 && tsn2_gc.young_budget > (1u << 20)) {
      size_t next = tsn2_gc.young_budget / 2;
      tsn2_gc.young_budget = next < (1u << 20) ? 1u << 20 : next;
    }
  } else
#endif
  if (!major) {
    size_t cap = tsn2_nursery_cap();
    if (tsn2_gc.young_budget < cap) {
      tsn2_gc.young_budget *= 2;
      if (tsn2_gc.young_budget > cap) tsn2_gc.young_budget = cap;
    }
  }
  tsn2_gc.nyoung = 0;
  tsn2_gc.young_bytes = 0;
  if (tsn2_gc.verify && (major || !tsn2_gc.stress || tsn2_gc.n_minor % 16 == 0)) tsn2_gc_verify();
  tsn2_sl_detach();
}
#include "tsn2_gc_idle.h"
TSN2_FN bool tsn2_stress_tick(void) {
  if (tsn2_gc.stress <= 0 || ++tsn2_gc.stress_n % tsn2_gc.stress) return false;
  uint64_t t0 = tsn2_gc_ns();
  tsn2_gc_collect(tsn2_gc.stress_n / tsn2_gc.stress % 16 == 0);
  tsn2_gc.ns_stress += tsn2_gc_ns() - t0;   // hidden from the program's clocks (tsn2_clock_mono)
  return true;
}
// zero [a, b), skipping what lies above the high-water mark (never handed out: zero pages of the reservation)
TSN2_FN void tsn2_zero(char *a, char *b) {
  if (b > tsn2_gc.fresh) b = tsn2_gc.fresh;
  if (b > a) memset(a, 0, (size_t)(b - a));
}
// Minor collections at turn boundaries (design-v2-ir §15.1): while the event loop runs, a nursery that is full is noted and
// collected when the macrotask ends (tsn2_gc_turn: the C stack is nearly empty, this turn's temporaries are dead), unless it
// grows by tsn2_turn_slack first (half the nursery, at most 8 MiB: a turn of the session stream allocates far less; with twice
// the nursery as the limit a long turn's one late collection raised p-queue's peak RSS 8 %, yaml's 15 %) — then it is collected
// at once, as before, and the rest of that turn collects as before too (a long turn — a benchmark's one microtask drain — keeps
// the old behaviour after one late collection). Off by default: TSN2_GC_TURN=1 turns it on; TSN2_GC_TURN_SLACK=<bytes> sets the
// slack. (Measured on a production Node.js daemon's session stream, the event-loop workload it was meant for — locked, 300 s:
// peak RSS 468 / 498 MB on against 302 / 314 off, CPU not lower, minor time 1524 / 1587 ms against 1387 / 1418; the library table 1.001.
// REPORT-v2bun round 6.)
TSN2_VAR uint64_t tsn2_turn_n, tsn2_turn_late;   // (TSN2_GC_STATS: collections at a turn boundary / at twice the nursery)
TSN2_VAR size_t tsn2_turn_slack;
TSN2_FN void tsn2_gc_turns_on(void) {
  const char *e = getenv("TSN2_GC_TURN"); tsn2_turn_on = e && e[0] == '1';
  tsn2_turn_slack = tsn2_gc_envsize("TSN2_GC_TURN_SLACK", 8u << 20);
}
TSN2_FN void tsn2_gc_turn(void) {
  tsn2_turn_miss = false;
  if (!tsn2_turn_pend) return;
  tsn2_turn_n++;
  tsn2_gc_collect(false);
}
// Find a contiguous run of FREE (npage == 0) nursery pages of length [need_pages, want_pages].
TSN2_FN bool tsn2_nursery_take_run(size_t need_pages, size_t want_pages, char **out_a, char **out_b) {
  size_t np = tsn2_gc.nnpages, start = tsn2_gc.nscan;
  if (start < tsn2_gc.nfirst_free) start = tsn2_gc.nfirst_free;
  for (int pass = 0; pass < 2; pass++) {
    size_t i = pass == 0 ? start : tsn2_gc.nfirst_free, lim = pass == 0 ? np : start;
    while (i < lim) {
      if (tsn2_gc.npage[i] != 0) { i++; continue; }
      size_t j = i + 1;
      while (j < lim && j - i < want_pages && tsn2_gc.npage[j] == 0) j++;
      if (j - i >= need_pages) {
        if (pass == 0 && i > tsn2_gc.nfirst_free && start == tsn2_gc.nfirst_free) tsn2_gc.nfirst_free = i;
        tsn2_gc.nscan = j;
        *out_a = tsn2_gc.nlo + (i << TSN2_NPAGE_SHIFT);
        *out_b = tsn2_gc.nlo + (j << TSN2_NPAGE_SHIFT);
        return true;
      }
      i = j;
    }
  }
  return false;
}
TSN2_FN void *tsn2_gc_slow(uint8_t kind, size_t w, bool zero) {
  if (!tsn2_gc.inited) tsn2_gc_init();
  size_t g = w + 1, bytes = g * 8;
  // Keep nfresh >= top so fast-path advances past nfresh are tracked before zeroing decisions
  if (tsn2_gc.nlo && tsn2_gc.hole_start && tsn2_gc_isnursery(tsn2_gc.hole_start) && tsn2_gc.top > tsn2_gc.nfresh)
    tsn2_gc.nfresh = tsn2_gc.top;
  if (!tsn2_gc.inhibit && !tsn2_stress_tick()) {
    size_t open = tsn2_gc.hole_start && tsn2_gc.top > tsn2_gc.hole_start ? (size_t)(tsn2_gc.top - tsn2_gc.hole_start) : 0;
    size_t young = tsn2_gc.young_bytes + tsn2_gc.nursery_bytes + open;
    if (young + bytes > tsn2_gc.young_budget) {
      if (tsn2_turn_on && !tsn2_turn_miss && young + bytes <= tsn2_gc.young_budget + (tsn2_gc.young_budget / 2 < tsn2_turn_slack ? tsn2_gc.young_budget / 2 : tsn2_turn_slack)) tsn2_turn_pend = true;
      else {
        if (tsn2_turn_pend) { tsn2_turn_miss = true; tsn2_turn_late++; }
        tsn2_gc_collect(false);
      }
    }
  }
  char *h;
  bool in_nursery = false;
  if (g > TSN2_HOLE_MAX) {   // large block (>= 32 KiB): allocated directly in old space
    h = tsn2_old_take(g);
    tsn2_young_log(h, h + bytes);
  } else if (tsn2_gc.nlo) {   // dedicated contiguous nursery for all < 32 KiB allocations
    if (tsn2_gc.hole_end && tsn2_gc.top + bytes <= tsn2_gc.hole_end) {
      h = tsn2_gc.top;
      tsn2_gc.top = h + bytes;
      tsn2_nstart_set(h);   // 32 KiB start-bit stride for bounded conservative lookup
      in_nursery = true;
    } else {
      tsn2_hole_retire();
      size_t need_pg = (bytes + TSN2_NPAGE_BYTES - 1) >> TSN2_NPAGE_SHIFT;
      size_t used_y = tsn2_gc.young_bytes + tsn2_gc.nursery_bytes;
      size_t rem_y = tsn2_gc.young_budget > used_y ? tsn2_gc.young_budget - used_y : 0;
      size_t want_pg = (rem_y + bytes + TSN2_NPAGE_BYTES - 1) >> TSN2_NPAGE_SHIFT;
      if (want_pg < need_pg) want_pg = need_pg;
      if (want_pg < 16) want_pg = 16;   // at least 64 KiB run
      char *ra, *rb;
      bool got = tsn2_nursery_take_run(need_pg, want_pg, &ra, &rb);
      if (!got && !tsn2_gc.inhibit) {
        tsn2_gc_collect(true);   // reclaim dead pinned nursery pages
        got = tsn2_nursery_take_run(need_pg, want_pg, &ra, &rb);
      }
      if (got) {
        tsn2_gc.hole_start = tsn2_gc.top = ra;
        tsn2_gc.hole_end = rb;
        if (rb > tsn2_gc.nhi) tsn2_gc.nhi = rb;
        tsn2_nstart_set(ra);
        h = ra;
        tsn2_gc.top = h + bytes;
        in_nursery = true;
      } else {
        // Pathological fallback if nursery is 100% live-pinned: allocate in old space
        h = tsn2_old_take(g);
        tsn2_young_log(h, h + bytes);
      }
    }
    if (in_nursery) {
      char *cl = tsn2_gc.top + TSN2_NCHUNK_BYTES;
      if (cl > tsn2_gc.hole_end) cl = tsn2_gc.hole_end;
      tsn2_gc.lim = (tsn2_gc.stress > 0 || cl <= tsn2_gc.top + TSN2_ZERO_SLACK) ? NULL : cl - TSN2_ZERO_SLACK;
    }
  } else if (g >= TSN2_NBUCKET && tsn2_gc.hole_end && tsn2_gc.top + bytes > tsn2_gc.hole_end
             && (size_t)(tsn2_gc.hole_end - tsn2_gc.top) >= TSN2_NBUCKET * 8) {
    h = tsn2_med_take(g);
    tsn2_young_log(h, h + bytes);
  } else {
    if (!tsn2_gc.hole_end || tsn2_gc.top + bytes > tsn2_gc.hole_end) {
      tsn2_hole_retire();
      size_t have;
      char *s = tsn2_hole_take(g, &have);
      tsn2_gc.hole_start = tsn2_gc.top = s;
      tsn2_gc.hole_end = s + have * 8;
      for (size_t o = 64, n = have * 8 < 512 ? have * 8 : 512; o < n; o += 64) __builtin_prefetch(s + o, 1);
    }
    h = tsn2_gc.top;
    tsn2_gc.top = h + bytes;
    tsn2_gc.lim = tsn2_gc.stress > 0 ? NULL : tsn2_gc.hole_end - TSN2_ZERO_SLACK;
  }
  if (in_nursery) {
    if (zero) {
      char *zb = h + bytes < tsn2_gc.nfresh ? h + bytes : tsn2_gc.nfresh;
      if (zb > h + 8) memset(h + 8, 0, (size_t)(zb - (h + 8)));
    } else if (tsn2_gc.verify) memset(h + 8, 0xDB, w * 8);
    if (h + bytes > tsn2_gc.nfresh) tsn2_gc.nfresh = h + bytes;
  } else {
    if (zero) tsn2_zero(h + 8, h + bytes);
    else if (tsn2_gc.verify) memset(h + 8, 0xDB, w * 8);
    if (tsn2_gc.hi > tsn2_gc.fresh) tsn2_gc.fresh = tsn2_gc.hi;
  }
  TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
  hd->words = (uint32_t)w; hd->kind = kind; hd->mark = 0; hd->aux = 0;
  if (tsn2_gc.nlo && kind == TSN2_GK_CONS) tsn2_gc_note_cons(hd + 1);
  if (tsn2_gc.verify && !in_nursery && (g > TSN2_HOLE_MAX || h == tsn2_gc.hole_start) && !(tsn2_gc.starts[tsn2_gi(h) >> 6] & (1ull << (tsn2_gi(h) & 63))))
    tsn2_gc_bad(h + 8, "a hole or a block of its own without a start bit");
  return hd + 1;
}
// tsn2_gc_try_extend (declared in tsn2_gc.h): array buffers that grow by doubling (push) take the free memory after them
// instead of a copy. Only blocks of their own (> TSN2_LARGE_BYTES: never bumped through a hole, so the memory after them
// is not a hole's bump area). The block stays where it is, so a raw pointer into it stays valid. A young block's range in
// the young log grows with it (the minor sweep walks headers within the ranges); an old block keeps its mark (the new
// words are zero: no pointers, nothing for the cards). Accounting grows by the delta.
TSN2_FN bool tsn2_gc_try_extend(void *p, size_t nw) {
  if (!p || !tsn2_gc.inited || tsn2_gc.phase) return false;
  char *h = (char *)p - 8;
  TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
  size_t ow = hd->words;
  if (nw <= ow) return nw == ow;
  if (ow + 1 <= TSN2_HOLE_MAX || nw > 0xFFFFFFF0u) return false;
  char *e = h + (ow + 1) * 8;
  size_t need = (nw - ow) * 8;
  if (tsn2_gc.hole_end && e >= tsn2_gc.hole_start && e < tsn2_gc.hole_end) return false;
  if (tsn2_gc.promo_top && e == tsn2_gc.promo_top) return false;
  bool young = (hd->mark & TSN2_M_EPOCH) != tsn2_gc.epoch;
  TsnRange2 *yr = NULL;
  if (young) {   // the range this block was logged with ends at e (searched from the newest)
    for (size_t r = tsn2_gc.nyoung; r-- > 0;) if (tsn2_gc.young[r].b == e) { yr = &tsn2_gc.young[r]; break; }
    if (!yr) return false;
  }
  if (e == tsn2_gc.hi) {
    if ((size_t)(e - tsn2_gc.lo) + need > TSN2_HEAP_RESERVE) return false;
    tsn2_gc.hi = e + need;
  } else {
    size_t g = tsn2_gi(e);
    if (!(tsn2_gc.starts[g >> 6] & (1ull << (g & 63)))) return false;
    TsnGcHdr2 *fh = (TsnGcHdr2 *)(void *)e;
    size_t fg = (size_t)fh->words + 1;
    if (fh->kind != TSN2_GK_FREE || fg < TSN2_NBUCKET || fg * 8 < need) return false;
    unsigned b = tsn2_bin(fg);
    void **pp = &tsn2_gc.big[b];
    for (int n = 0; *pp != (void *)e; n++, pp = (void **)(void *)((char *)*pp + 8)) if (!*pp || n == 256) return false;
    tsn2_bin_unlink(b, pp);
    tsn2_start_clr(e);
    if (fg * 8 > need) tsn2_free_put(e + need, fg - need / 8);
  }
  tsn2_zero(e, e + need);
  if (tsn2_gc.hi > tsn2_gc.fresh) tsn2_gc.fresh = tsn2_gc.hi;
  hd->words = (uint32_t)nw;
  if (yr) { yr->b = e + need; tsn2_gc.young_bytes += need; }
  tsn2_gc.used += need;
  if (tsn2_gc.used > tsn2_gc.peak) tsn2_gc.peak = tsn2_gc.used;
  return true;
}
// the allocation entries for LIR (contract in tsn2_gc.h)
static inline TsnObj2 *tsn2_alloc_obj(TsnHC2 *h, uint32_t cap) {
#ifdef TSN2_VERIFY
  if (cap != h->cap) tsn2_gc_die("tsn2_alloc_obj: cap differs from the class's inline capacity");
#endif
  TsnObj2 *o = (TsnObj2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnObj2) + sizeof(TsnV) * cap);
  o->hc = h;
  return o;
}
// the same with the slots NOT zeroed: the caller stores all cap slots (0 .. cap-1, not only the class's keys) before
// anything that may allocate or call (tsn2_gc.h, ALLOCATION ENTRY FOR LIR)
static inline TsnObj2 *tsn2_alloc_obj_noinit(TsnHC2 *h, uint32_t cap) {
#ifdef TSN2_VERIFY
  if (cap != h->cap) tsn2_gc_die("tsn2_alloc_obj_noinit: cap differs from the class's inline capacity");
#endif
  TsnObj2 *o = (TsnObj2 *)tsn2_alloc_noinit(TSN2_GK_OBJ, sizeof(TsnObj2) + sizeof(TsnV) * cap);
  o->hc = h;
  return o;
}
static inline TsnFn2 *tsn2_alloc_fn(TsnHC2 *h, TsnCode2 code, uint32_t nenv) {
  TsnFn2 *f = (TsnFn2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnFn2) + sizeof(TsnV) * nenv);
  f->hc = h; f->code = code; f->nenv = nenv;
  return f;
}
TSN2_FN void tsn2_gc_report(void) {
  if (!tsn2_gc.stats) return;
  size_t open = tsn2_gc.hole_start && tsn2_gc.top > tsn2_gc.hole_start ? (size_t)(tsn2_gc.top - tsn2_gc.hole_start) : 0;
  size_t pending = tsn2_gc.young_bytes + tsn2_gc.nursery_bytes + open;
  fprintf(stderr, "gc: %llu minor (%.1f ms), %llu major (%.1f ms); allocated %.1f MiB, freed by minor %.1f MiB, heap peak %.1f MiB, stack hits %llu, dirty cards %llu, header steps %llu, promoted %llu, pinned %llu (%zu pages)\n",
          (unsigned long long)tsn2_gc.n_minor, tsn2_gc.ns_minor / 1e6, (unsigned long long)tsn2_gc.n_major, tsn2_gc.ns_major / 1e6,
          (tsn2_gc.alloc_bytes + pending + 0.0) / 1048576, tsn2_gc.freed_minor / 1048576.0, tsn2_gc.peak / 1048576.0,
          (unsigned long long)tsn2_gc.stack_hits, (unsigned long long)tsn2_gc.n_cards, (unsigned long long)tsn2_gc.n_walk,
          (unsigned long long)tsn2_gc.n_promoted, (unsigned long long)tsn2_gc.n_pinned_evac, tsn2_gc.npinned_pages);
  struct rusage ru; getrusage(RUSAGE_SELF, &ru);
#ifdef __APPLE__
  fprintf(stderr, "gc: page faults %ld; conservative .data/.bss scan %.1f ms (%.1f MB)\n", ru.ru_minflt, tsn2_ns_statics / 1e6, (double)tsn2_statics_bytes() / 1e6);
#else
  fprintf(stderr, "gc: page faults %ld; conservative .data/.bss scan %.1f ms (%.1f MB)\n", ru.ru_minflt, tsn2_ns_statics / 1e6, (double)(_end - __data_start) / 1e6);
#endif
  double run = (tsn2_gc_ns() - tsn2_gc.ns_start) / 1e6, gc = (tsn2_gc.ns_minor + tsn2_gc.ns_major) / 1e6;
  fprintf(stderr, "gc: pauses max %.2f ms minor, %.2f ms major; gc %.1f ms of %.1f ms since start (%.1f%%)\n",
          tsn2_gc.max_minor / 1e6, tsn2_gc.max_major / 1e6, gc, run, run > 0 ? 100 * gc / run : 0);
  if (tsn2_turn_n || tsn2_turn_late) fprintf(stderr, "gc: minor collections at a turn boundary %llu, at twice the nursery %llu\n", (unsigned long long)tsn2_turn_n, (unsigned long long)tsn2_turn_late);
#ifdef TSN2_GC_PHASES
  fprintf(stderr, "gc: phases ms: minor roots %.1f, cards %.1f, marking %.1f, sweep %.1f; major marking %.1f, sweep %.1f\n",
          tsn2_gc_ph[0] / 1e6, tsn2_gc_ph[1] / 1e6, tsn2_gc_ph[2] / 1e6, tsn2_gc_ph[3] / 1e6, tsn2_gc_ph[4] / 1e6, tsn2_gc_ph[5] / 1e6);
  fprintf(stderr, "gc: counts: young ranges %llu; minor free runs <128 B %llu, <1 KiB %llu, more %llu; holes from lists %llu, small blocks %llu, top %llu (%.1f MiB); retired rests small %llu, listed %llu; released %llu times %.1f MiB; fresh %.1f MiB\n",
          (unsigned long long)tsn2_gc_cnt[0], (unsigned long long)tsn2_gc_cnt[1], (unsigned long long)tsn2_gc_cnt[2], (unsigned long long)tsn2_gc_cnt[3], (unsigned long long)tsn2_gc_cnt[5], (unsigned long long)tsn2_gc_cnt[6], (unsigned long long)tsn2_gc_cnt[7], tsn2_gc_cnt[8] / 1048576.0, (unsigned long long)tsn2_gc_cnt[9], (unsigned long long)tsn2_gc_cnt[10], (unsigned long long)tsn2_gc_cnt[4], tsn2_gc_cnt[11] / 1048576.0, (tsn2_gc.fresh - tsn2_gc.lo) / 1048576.0);
#endif
  fprintf(stderr, "gc: hidden classes %zu (%.1f MiB), %zu of them from a class with 64+ transitions\n", tsn2_nhcs, tsn2_nhcs * sizeof(TsnHC2) / 1048576.0, tsn2_hc_nfan);
  if (tsn2_gc.stats > 1) tsn2_gchist_report();
}
#endif
