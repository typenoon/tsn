// tsn2_gc.h — the v2 collector, part 1: heap state, allocation fast path, write barrier, root registration.
// Included by tsn2.h right after the value representation; the collector itself is tsn2_gc_impl.h (after the object model).
//
// CONTRACT for runtime C code (conservative stack, precise heap; docs/REPORT-v2gc.md "Design"):
//  1. GC pointers (TsnV, TsnObj2 *, TsnStr2 *, element/overflow buffers, interior pointers into a block such as string
//     bytes or &a->el[i]) may live freely in C locals, arguments and registers. The collector spills the registers and
//     scans the machine stack conservatively; a block referenced from the stack is pinned (never moved; this collector
//     moves nothing at all today), so no rooting and no re-deriving after an allocation.
//  2. GC pointers stored in malloc'd memory are invisible to the collector. Keep such data in GC blocks (tsn2_alloc with
//     TSN2_GK_VALS, or TSN2_GK_OBJ with an hc->kind that has a case in tsn2_trace_block) or register a trace callback
//     (tsn2_gc_tracer) for the table. A new hc->kind without a tracer case stops the collector with a message.
//     A temporary malloc'd array of values that lives during one call may instead be scanned conservatively for its scope:
//     TSN2_TMP_ROOTS(ptr, count). A C struct that mixes values, raw pointers to GC blocks and plain data can be a
//     TSN2_GK_CONS block (words that are not values traced conservatively) or, without plain data but small numbers,
//     TSN2_GK_REFS; no word may be half of an old one (a bool over a value); stores into it after an allocation still need tsn2_wb. A new object layout registers its tracer with TSN2_GC_KIND(kind, fn) in its own file.
//  3. Statics/globals (.data/.bss) are scanned conservatively; tsn2_gc_root / tsn2_gc_root_obj register a slot precisely.
//     Hidden classes are made only by tsn2_hc_new (registered: hc->proto and the key each class added are traced).
//     Strings are GC blocks; strings interned from C bytes (tsn2_intern / tsn2_iname / tsn2_cs) are permanent and may be
//     stored without a barrier; other strings follow rule 4.
//  4. Write barrier: after storing a value that may be a heap pointer into an existing block, call tsn2_wb(&slot)
//     (tsn2_wb_range for a run). Stores into a block allocated since the last call that may allocate need none.
//  5. tsn2_alloc returns zeroed memory and may collect. tsn2_alloc_noinit returns uninitialised memory: write every word
//     before anything that may allocate or call (see its comment).
//
// ALLOCATION ENTRY FOR LIR (2026-12-07; defined in tsn2_gc_impl.h, after the object model):
//   static inline TsnObj2 *tsn2_alloc_obj(TsnHC2 *h, uint32_t cap);
//       An object of hidden class h; cap must equal h->cap and should be a C constant at the call site (the size folds:
//       the fast path is a bump, a compare, one 64-bit header store and the store of h). Checked under -DTSN2_VERIFY.
//   static inline TsnObj2 *tsn2_alloc_obj_noinit(TsnHC2 *h, uint32_t cap);
//       The same, slots NOT zeroed (round 3): the caller stores every slot 0 .. cap-1 (also those beyond the class's keys)
//       before the next operation that may allocate or call. Under TSN2_GC_STRESS / TSN2_GC_VERIFY the slots come back
//       poisoned and the heap verifier stops at one left unwritten. (tsn2_alloc_obj zeroes with a few constant stores that
//       gcc drops where the caller overwrites them, so the gain is small; use it where every slot is written anyway.)
//   static inline TsnFn2 *tsn2_alloc_fn(TsnHC2 *h, TsnCode2 code, uint32_t nenv);
//       A function object of class h with nenv env words (hc, code and nenv set; everything else zero).
//   Rules: the slots (and env words) come back zeroed. The caller stores every slot the class declares before the next
//   operation that may allocate OR call (a callee can allocate). Until then the stores into the fresh block need no
//   barrier; after that, tsn2_wb as usual. Both may collect (slow path when the current hole is used up); under
//   TSN2_GC_STRESS every call takes the slow path, so stress still collects at each allocation. Zero must stay a
//   harmless word for the tracer (it is +0.0 as a value, NULL as a raw pointer): a half-initialised block is never
//   reached by a collection when the rule above is followed, so this is belt and braces. Generated code never inlines
//   the bump itself (the heap layout stays out of generated code and out of the unit cache key). TSN2_GC_STRESS=N collects every N allocations and verifies the
//     heap after each collection (a block reachable from the heap but freed — a missing barrier — stops with a message).
//
// Heap: one reserved range of formatted blocks (8-byte header: payload words, kind, mark), non-moving. Allocation bumps
// through a "hole" (a free run of the heap, zeroed when taken); exact-size free lists for small blocks; a first-fit list for
// the rest. Generations by sticky mark bits: a block allocated since the last collection is young (mark 0); a minor
// collection marks the young blocks reachable from the stack, the registered roots and the dirty cards (old blocks are not
// traced) and sweeps only the ranges allocated since the last collection; a major collection marks everything with a new
// epoch value and sweeps the whole heap, coalescing free neighbours.
#ifndef TSN2_GC_H
#define TSN2_GC_H
#include <sys/mman.h>
#include <time.h>

// TSN2_GK_CONS: a runtime struct mixing values, raw block pointers and raw numbers (generator frames, timers): words tagged
// as values are values, every other word is traced conservatively, like the stack
// TSN2_GK_REFS: a runtime struct whose words are values, pointers to blocks (their payloads) and small numbers (promise states,
// reactions, jobs)
enum { TSN2_GK_FREE = 0, TSN2_GK_OBJ = 1, TSN2_GK_STR = 2, TSN2_GK_VALS = 3, TSN2_GK_RAW = 4, TSN2_GK_CONS = 5, TSN2_GK_REFS = 6 };
// header mark bits: low 2 bits = epoch (0 young; 1 or 2 old epoch); bit 2 = permanent pin; bit 3 = forwarded;
// bit 4 = transient conservative pin (cleared each major GC); bit 5 = nursery CONS logged
#define TSN2_M_EPOCH 3u
#define TSN2_M_PIN   4u
#define TSN2_M_FWD   8u
#define TSN2_M_TPIN  16u
// block header: payload words, kind (TSN2_GK_*), mark (TSN2_M_* flags + epoch)
typedef struct TsnGcHdr2 { uint32_t words; uint8_t kind, mark; uint16_t aux; } TsnGcHdr2;
#define TSN2_HDR(p) ((TsnGcHdr2 *)(void *)(p) - 1)
// The origin census (TSN_V2_ACC_ORIGIN=1 at build time, rt/tsn2_acccnt.h): an object made by the runtime itself is marked
// with a reserved origin in its header's aux (unused for every block but arrays). Nothing in an ordinary build.
#ifdef TSN2_ORG
#define TSN2_ORG_JSON 0xFFF0
#define TSN2_ORG_LITTREE 0xFFF1
#define TSN2_ORG_MARK(o, id) (TSN2_HDR(o)->aux = (id))
#else
#define TSN2_ORG_MARK(o, id) ((void)0)
#endif
// the generated code's inline caches (TsnIC2 / TsnPIC2 / class caches: no pointer the collector owns — classes are
// malloc'd, a PIC's slot pointer is used only while its prototype epoch holds) live in a zero-filled section of their own
// that the conservative scan of .data/.bss skips (tsn2_scan_statics). ("#" ends gcc's own section flags: NOBITS, as .bss)
#ifdef __APPLE__
#define TSN2_ICSEC __attribute__((section("__DATA,tsn2_ic")))
#elif defined(__clang__)
#define TSN2_ICSEC __attribute__((section("tsn2_ic")))
#elif defined(__aarch64__) || defined(__arm__)
#define TSN2_ICSEC __attribute__((section("tsn2_ic,\"aw\",%nobits//")))
#else
#define TSN2_ICSEC __attribute__((section("tsn2_ic,\"aw\",@nobits#")))
#endif

// Cards of 128 bytes (REPORT-v2bun round 4): the nursery is bumped through the holes between survivors (tsn2_hole_take), a
// few hundred bytes each in yaml, so the initialising stores into young blocks dirty cards that old blocks share, and a minor
// collection traces those old blocks again. With 512-byte cards yaml's minors scanned ~25 000 dirty cards each; 128-byte
// cards halve that and the minor time drops by a quarter. The table is heap / 128 bytes (1 MiB for a 128 MiB heap).
#ifndef TSN2_CARD_SHIFT
#define TSN2_CARD_SHIFT 7
#endif
#define TSN2_CARD_BYTES ((size_t)1 << TSN2_CARD_SHIFT)
#define TSN2_HEAP_RESERVE (16ull << 30)
#define TSN2_NBUCKET 128             // exact free lists for blocks of 1..127 granules (8 bytes, header included)
#define TSN2_NBIN 128                // larger ones: lists by size, four per power of two (tsn2_bin)
#define TSN2_LARGE_BYTES (32u << 10) // larger blocks get a block of their own (not bumped through a hole)
#define TSN2_MQ 16                   // (a power of two)
#define TSN2_HOLE_GRANULES 4096      // a hole taken from the top of the heap: 32 KiB
// List holes and reuse promotion remainders down to 40 bytes. A hole used for
// bump allocation must also accommodate the 32-byte TSN2_ZERO_SLACK below.
#define TSN2_HOLE_MIN 5
// Dedicated nursery (Bartlett mostly-copying): page-tiled contiguous region separate from [lo, hi)
#define TSN2_NPAGE_SHIFT 12
#define TSN2_NPAGE_BYTES ((size_t)1 << TSN2_NPAGE_SHIFT)   // 4 KiB nursery page granularity
#define TSN2_NURSERY_DEF_RESERVE (512ull << 20)            // 512 MiB virtual nursery reservation (MAP_NORESERVE)
#define TSN2_NCHUNK_BYTES (32u << 10)                      // 32 KiB start-bit stride within nursery bump runs
#define TSN2_PROMO_GRANULES 8192                           // 64 KiB dense sequential promotion chunks in old space

typedef struct TsnRange2 { char *a, *b; } TsnRange2;
typedef void (*TsnTraceFn2)(void *data);   // calls tsn2_visit_v / tsn2_visit_p on each slot of its table
typedef struct TsnTracer2 { TsnTraceFn2 fn; void *data; } TsnTracer2;
typedef struct TsnTmpRoots2 { struct TsnTmpRoots2 *prev; const void *a; size_t n; } TsnTmpRoots2;
// weak references found while marking: step (may be NULL) marks what became reachable (ephemerons; returns true if it
// marked anything), clear drops what stayed unreachable (tsn2_gc_is_live)
typedef struct TsnWeak2 { void *obj; bool (*step)(void *obj); void (*clear)(void *obj); } TsnWeak2;
typedef void (*TsnKindTrace2)(void *obj);
struct TsnObj2;
typedef struct TsnGc2 {
  char *top, *lim;                            // bump pointer of the current nursery run (or old hole under TSN2_ESC); lim NULL in stress mode
  char *hole_start, *hole_end;                // the current bump run [hole_start, hole_end) (in nursery, or old hole under TSN2_ESC)
  char *fresh;                                // [fresh, reserve end) of old space was never handed out: it reads as zero
  char *lo, *hi;                              // old space: [lo, hi) is a sequence of formatted blocks
  // dedicated nursery [nlo, nlo + nreserve), outside [lo, lo + TSN2_HEAP_RESERVE)
  char *nlo, *nhi, *nfresh;                   // nursery base, high-water mark, ever-touched high-water mark
  size_t nreserve, nnpages;                   // nursery reservation bytes and 4 KiB page count
  uint8_t *npage;                             // per-4 KiB page state: 0 FREE, 1 ACTIVE, 2 PINNED (quarantined old)
  uint64_t *nstarts;                          // 1 bit per 8-byte granule in nursery: block starts
  size_t nscan, nfirst_free;                  // page scan cursor and lowest possibly-FREE page index in nursery
  TsnRange2 *nruns; size_t nnruns, cnruns;    // active nursery runs allocated since last minor GC
  void **ncons; size_t nncons, cncons;        // active nursery CONS / suspended GEN blocks (for Phase 1 pre-pinning)
  char **pinned; size_t npinned, cpinned;     // live quarantined pinned nursery block headers (on npage == 2 pages)
  char **pinned_refs; size_t npinned_refs, cpinned_refs;   // subset of pinned[] that can hold heap pointers (remembered set)
  char **pinned_cons; size_t npinned_cons, cpinned_cons;   // subset of pinned[] that are CONS or embedded-frame GEN
  size_t npinned_pages, pinned_bytes;         // count of npage == 2 pages and live bytes in them
  size_t nursery_bytes;                       // bytes allocated in closed nursery runs since last minor GC
  char *promo_top, *promo_end;                // dense sequential old-space promotion cursor (formatted FREE block between GCs)
  size_t *dcards; size_t ndcards, cdcards;    // dirty old-space cards collected in minor GC (shared by Phase 1 & Phase 2)
  uint8_t *cards;                             // one byte per TSN2_CARD_BYTES of old space
  uint8_t *ymap;                              // during a minor collection: one byte per 4 KiB of old space, a large young block overlaps it
  uint64_t *starts;                           // one bit per granule of old space: a block (allocated or free) starts here
  void *bucket[TSN2_NBUCKET];                 // free blocks of exactly g granules (header + payload)
  void *big[TSN2_NBIN];                       // free blocks of >= TSN2_NBUCKET granules, by size
  uint64_t bigmap[TSN2_NBIN / 64];            // which of them are not empty
  uint64_t bktmap[TSN2_NBUCKET / 64];         // the same of bucket
  size_t smallg;                              // granules in the buckets from TSN2_HOLE_MIN up
  void *mq[TSN2_MQ]; unsigned mqi;            // references met while marking whose headers are being fetched (tsn2_gc_mark)
  TsnRange2 *young; size_t nyoung, cyoung;    // old-space young ranges (>= 32 KiB large blocks, or holes under TSN2_ESC)
  size_t young_bytes, young_budget;           // bytes allocated since the last collection (closed ranges); minor GC trigger
  char *stack_base;                           // the top of the scanned stack (main's frame)
  TsnV **roots; uint32_t nroots, croots;      // global tagged roots
  struct TsnObj2 ***oroots; uint32_t noroots, coroots;  // global object-pointer roots
  TsnTracer2 *tracers; uint32_t ntracers, ctracers;     // trace callbacks of runtime tables
  TsnTmpRoots2 *tmps;                                   // scoped temporary arrays (TSN2_TMP_ROOTS)
  TsnWeak2 *weak; size_t nweak, cweak;                  // weak objects met in this collection
  TsnKindTrace2 kinds[128];                             // tracers of object layouts by hc->kind (TSN2_GC_KIND)
  void (*sweepers[16])(void); uint32_t nsweepers;       // weak caches: dropped what died, after marking (tsn2_gc_after_mark)
  void **grey; size_t ngrey, cgrey;           // marked blocks still to trace
  uint8_t epoch, cur;                         // mark value of the old blocks; the value this collection marks with
  int phase;                                  // 0 mutator, 1 minor, 2 major, 3 heap verification
  int minor_stage;                            // during phase == 1: 1 = Phase 1 (pin conservative), 2 = Phase 2 (copy & update)
  int inited, inhibit, stats, verify;
  long stress, stress_n;
  double growth;                              // heap growth factor between major collections (TSN2_GC_GROWTH)
  size_t used, next_major, old_min;           // bytes in allocated blocks; major collection when used exceeds next_major
  size_t live_major, raw_major;               // bytes live after the last major collection; of them in raw blocks (TSN2_GK_RAW)
  // statistics
  uint64_t n_minor, n_major, alloc_bytes, freed_minor, ns_minor, ns_major, peak, stack_hits;
  uint64_t n_promoted, n_pinned_evac;         // nursery survivors copied to old space / pinned in place
  uint64_t reloc_seq, reloc_major_seq;        // minor+major / major-only nursery-to-old relocation epochs
  uint64_t max_minor, max_major, ns_start;    // longest pauses; start time (TSN2_GC_STATS)
  uint64_t n_walk;                            // header steps of tsn2_block_at in young ranges without start bits
  uint64_t n_cards;                           // dirty cards of old blocks scanned by minor collections
  uint64_t ns_stress;                         // time spent in stress-mode collections (hidden from the program's clocks)
} TsnGc2;
TSN2_VAR TsnGc2 tsn2_gc;

TSN2_FN void *tsn2_gc_slow(uint8_t kind, size_t words, bool zero);
TSN2_FN void *tsn2_alloc_old(uint8_t kind, size_t bytes, bool zero);
TSN2_FN void tsn2_gc_pin_interior(const void *p);
TSN2_FN void tsn2_gc_note_cons(void *p);
TSN2_FN void tsn2_gc_note_cons_interior(const void *p);
TSN2_FN void tsn2_gc_note_pinned_refs(void *p);
TSN2_FN void *tsn2_gc_fwd_of(void *p);
TSN2_FN void tsn2_gc_turn(void);   // the event loop between two macrotasks (tsn2_gc_impl.h: minor collections at turn boundaries)
TSN2_FN void tsn2_gc_turns_on(void);
static inline bool tsn2_gc_isold(const void *p) { return (uintptr_t)p - (uintptr_t)tsn2_gc.lo < (uintptr_t)(tsn2_gc.hi - tsn2_gc.lo); }
static inline bool tsn2_gc_isnursery(const void *p) { return tsn2_gc.nlo && (uintptr_t)p - (uintptr_t)tsn2_gc.nlo < tsn2_gc.nreserve; }
static inline void tsn2_gc_pin(const void *p) {
  if (p && tsn2_gc_isnursery(p)) TSN2_HDR(p)->mark |= TSN2_M_PIN;
}
// the escape census (TSN_V2_ESC_COUNT=1 at build time; tsn2_esc.h): every block handed out and every barrier are seen
#ifdef TSN2_ESC
typedef struct TsnEsc2 { const char *op, *where; uint32_t flags, idx; } TsnEsc2;
TSN2_VAR TsnEsc2 *tsn2_esc_cur; TSN2_VAR uint32_t tsn2_esc_dep; TSN2_VAR int tsn2_esc_walk;
TSN2_FN void *tsn2_esc_new(void *p, uint8_t kind, size_t w);
TSN2_FN void tsn2_esc_store(const void *slot);
TSN2_FN void tsn2_esc_store_range(const void *p, size_t n);
TSN2_FN void tsn2_esc_child(void *p);
#define TSN2_ESC_NEW(p, k, w) tsn2_esc_new((p), (k), (w))
#else
#define TSN2_ESC_NEW(p, k, w) (p)
#endif
#define TSN2_ZERO_SLACK 32   // the fast path may zero up to 32 bytes past a small block: lim stays that far below the hole's end
static inline void tsn2_start_set(const char *h) {
  size_t g = (size_t)(h - tsn2_gc.lo) >> 3;
  tsn2_gc.starts[g >> 6] |= 1ull << (g & 63);
}
static inline void tsn2_nstart_set(const char *h) {
  size_t g = (size_t)(h - tsn2_gc.nlo) >> 3;
  tsn2_gc.nstarts[g >> 6] |= 1ull << (g & 63);
}

// Allocate a block of `bytes` payload bytes whose contents are NOT initialised. May collect.
// The caller writes every payload word (zero, a value, raw data) before the next operation that may allocate or call:
// the tracer reads every word of a VALS / OBJ / CONS / rope block, so a collection must never see stale words. RAW and
// flat STR payloads may stay unwritten as far as the collector is concerned (it never reads them).
// Fast path: bump through the current nursery run, one 64-bit header store (words | kind << 32; mark and aux 0).
static inline void *tsn2_alloc_noinit(uint8_t kind, size_t bytes) {
  size_t w = (bytes + 7) >> 3;
  if (!w) w = 1;
  if (__builtin_constant_p(kind) && kind == TSN2_GK_CONS) return TSN2_ESC_NEW(tsn2_gc_slow(kind, w, false), kind, w);
  char *p = tsn2_gc.top, *np = p + 8 + (w << 3);
  if (__builtin_expect(np > tsn2_gc.lim, 0)) return TSN2_ESC_NEW(tsn2_gc_slow(kind, w, false), kind, w);
  tsn2_gc.top = np;
  uint64_t hd = (uint64_t)w | (uint64_t)kind << 32;
  memcpy(p, &hd, 8);
  return TSN2_ESC_NEW(p + 8, kind, w);
}
// Allocate a zeroed block of `bytes` payload bytes. May collect. The block zeroes itself (for a constant size: a few
// stores into the line the bump touches anyway); the slow path zeroes large blocks only below the heap's high-water mark
// (fresh pages from the system are zero already).
static inline void *tsn2_alloc(uint8_t kind, size_t bytes) {
  size_t w = (bytes + 7) >> 3;
  if (!w) w = 1;
  if (__builtin_constant_p(kind) && kind == TSN2_GK_CONS) return TSN2_ESC_NEW(tsn2_gc_slow(kind, w, true), kind, w);
  char *p = tsn2_gc.top, *np = p + 8 + (w << 3);
  if (__builtin_expect(np > tsn2_gc.lim, 0)) return TSN2_ESC_NEW(tsn2_gc_slow(kind, w, true), kind, w);
  tsn2_gc.top = np;
  uint64_t hd = (uint64_t)w | (uint64_t)kind << 32;
  memcpy(p, &hd, 8);
  if (__builtin_constant_p(w) || w > 8) memset(p + 8, 0, w << 3);
  else if (w <= 4) memset(p + 8, 0, 32);   // a small variable size: four words, no libc call (lim keeps TSN2_ZERO_SLACK bytes of the run spare)
  else { memset(p + 8, 0, 32); memset(np - 32, 0, 32); }   // 5..8 words (cap 4..7 objects, collections): two overlapping 32 B stores inside [p + 8, np)
  return TSN2_ESC_NEW(p + 8, kind, w);
}

// Two adjacent blocks bumped at once (kinds k1 / k2, w1 / w2 >= 1 payload words, NOT initialised: the caller writes every
// word as for tsn2_alloc_noinit): returns the first's payload; the second's is w1 + 1 words after it. To the collector they
// are two ordinary blocks, each after its own header (no interior pointer: either may die or be kept alone). Never
// collects: NULL when the current hole has no room for both (and always under stress), and the caller allocates them one
// by one. (An array and its elements: one bump instead of two.)
static inline void *tsn2_alloc2_noinit(uint8_t k1, size_t w1, uint8_t k2, size_t w2) {
#ifdef TSN2_ESC
  (void)k1; (void)w1; (void)k2; (void)w2;
  return NULL;   // (the census classifies a block by its class word, written after the second block is handed out: one by one)
#else
  char *p = tsn2_gc.top, *np = p + 16 + ((w1 + w2) << 3);
  if (__builtin_expect(!tsn2_gc.lim || np > tsn2_gc.lim, 0)) return NULL;
  tsn2_gc.top = np;
  char *q = p + 8 + (w1 << 3);
  uint64_t h1 = (uint64_t)w1 | (uint64_t)k1 << 32, h2 = (uint64_t)w2 | (uint64_t)k2 << 32;
  memcpy(p, &h1, 8); memcpy(q, &h2, 8);
  return p + 8;
#endif
}

// Grow the large block whose payload starts at p to nw payload words in place, when the memory right after it is free (the
// top of the heap, or a free block of the big list). The new words read as zero; the block keeps its address, mark and
// cards. Returns false (nothing changed) otherwise: the caller copies into a new block. tsn2_gc_impl.h.
TSN2_FN bool tsn2_gc_try_extend(void *p, size_t nw);

// The monotonic clock as the program sees it (event loop, performance.now, process.hrtime / uptime): under
// TSN2_GC_STRESS the time spent in the stress collections is left out, so a collection per allocation does not change
// what a program observes through timers and clocks (timer order, elapsed-time checks); without stress it is the real clock.
static inline void tsn2_clock_mono(struct timespec *ts) {
  clock_gettime(CLOCK_MONOTONIC, ts);
  if (__builtin_expect(tsn2_gc.ns_stress != 0, 0)) {
    uint64_t t = (uint64_t)ts->tv_sec * 1000000000u + (uint64_t)ts->tv_nsec - tsn2_gc.ns_stress;
    ts->tv_sec = (time_t)(t / 1000000000u); ts->tv_nsec = (long)(t % 1000000000u);
  }
}
// Write barrier: dirty the card of a slot just written (stores outside the heap are ignored by the range check).
#ifdef TSN2_VERIFY
TSN2_FN void tsn2_stk_wbchk(const void *slot);   // tsn2_stk.h
TSN2_FN void tsn2_stk_wbchk_range(const void *p, size_t n);
TSN2_FN void tsn2_stk_visitchk(uint64_t v);
#endif
static inline void tsn2_wb(const void *slot) {
  uintptr_t d = (uintptr_t)slot - (uintptr_t)tsn2_gc.lo;
  if (d < TSN2_HEAP_RESERVE) tsn2_gc.cards[d >> TSN2_CARD_SHIFT] = 1;
#ifdef TSN2_VERIFY
  if (d < TSN2_HEAP_RESERVE) tsn2_stk_wbchk(slot);   // no object on the stack is ever stored into the heap (tsn2_stk.h)
#endif
#ifdef TSN2_ESC
  if (d < TSN2_HEAP_RESERVE && !tsn2_gc.phase) tsn2_esc_store(slot);
#endif
}
// barrier for a run of slots [p, p + n)
static inline void tsn2_wb_range(const void *p, size_t n) {
  if (!n) return;
  uintptr_t d = (uintptr_t)p - (uintptr_t)tsn2_gc.lo;
  if (d >= TSN2_HEAP_RESERVE) return;
  uintptr_t e = d + n * 8 - 1;
  memset(tsn2_gc.cards + (d >> TSN2_CARD_SHIFT), 1, (e >> TSN2_CARD_SHIFT) - (d >> TSN2_CARD_SHIFT) + 1);
#ifdef TSN2_VERIFY
  tsn2_stk_wbchk_range(p, n);
#endif
#ifdef TSN2_ESC
  if (!tsn2_gc.phase) tsn2_esc_store_range(p, n);
#endif
}

// The stack is scanned from the collector up to `base` (generated main passes its own frame address first thing).
TSN2_FN void tsn2_gc_stack_base(void *base) { if (!tsn2_gc.stack_base) tsn2_gc.stack_base = (char *)base; }

TSN2_FN void tsn2_gc_root(TsnV *slot) {
  if (tsn2_gc.nroots == tsn2_gc.croots) { tsn2_gc.croots = tsn2_gc.croots ? tsn2_gc.croots * 2 : 64; tsn2_gc.roots = (TsnV **)realloc(tsn2_gc.roots, sizeof(TsnV *) * tsn2_gc.croots); }
  tsn2_gc.roots[tsn2_gc.nroots++] = slot;
}
TSN2_FN void tsn2_gc_root_obj(struct TsnObj2 **slot) {
  if (tsn2_gc.noroots == tsn2_gc.coroots) { tsn2_gc.coroots = tsn2_gc.coroots ? tsn2_gc.coroots * 2 : 64; tsn2_gc.oroots = (struct TsnObj2 ***)realloc(tsn2_gc.oroots, sizeof(void *) * tsn2_gc.coroots); }
  tsn2_gc.oroots[tsn2_gc.noroots++] = slot;
}
#define TSN2_CAT_(a, b) a##b
#define TSN2_CAT(a, b) TSN2_CAT_(a, b)
static inline void tsn2_tmp_pop(TsnTmpRoots2 *t) { tsn2_gc.tmps = t->prev; }
// scan the n words at a conservatively until the end of the enclosing scope
#define TSN2_TMP_ROOTS(a, n)                                                                                        \
  TsnTmpRoots2 TSN2_CAT(tsn2_tmp_, __LINE__) __attribute__((cleanup(tsn2_tmp_pop))) = { tsn2_gc.tmps, (a), (n) }; \
  tsn2_gc.tmps = &TSN2_CAT(tsn2_tmp_, __LINE__)
// the tracer of object kind K (hc->kind) for blocks of TSN2_GK_OBJ: fn(obj) visits its GC fields (tsn2_visit_v / _p,
// tsn2_visit_inline for the named-property slots)
// (registered once: by the runtime's unit of a multi-unit program, tsn2_linkage.h)
#if TSN2_RT_UNIT
#define TSN2_GC_KIND(K, FN) \
  __attribute__((constructor)) static void TSN2_CAT(tsn2_gc_kind_reg_, __COUNTER__)(void) { tsn2_gc.kinds[K] = FN; }
#else
#define TSN2_GC_KIND(K, FN)
#endif
// fn runs in every collection after marking, before the sweep: a weak table drops its entries whose blocks are dead
// (tsn2_gc_alive_p). Register once.
TSN2_FN void tsn2_gc_after_mark(void (*fn)(void)) {
  if (tsn2_gc.nsweepers == 16) { fputs("tsn: gc: too many weak tables\n", stderr); abort(); }
  tsn2_gc.sweepers[tsn2_gc.nsweepers++] = fn;
}
TSN2_FN void tsn2_gc_tracer(TsnTraceFn2 fn, void *data) {
  if (tsn2_gc.ntracers == tsn2_gc.ctracers) { tsn2_gc.ctracers = tsn2_gc.ctracers ? tsn2_gc.ctracers * 2 : 16; tsn2_gc.tracers = (TsnTracer2 *)realloc(tsn2_gc.tracers, sizeof(TsnTracer2) * tsn2_gc.ctracers); }
  tsn2_gc.tracers[tsn2_gc.ntracers++] = (TsnTracer2){ fn, data };
}
#endif
