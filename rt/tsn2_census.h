// Memory census at exit (docs/REPORT-v2pi.md §20), for measurement only:
//   TSN2_HEAP_CENSUS=1  after a major collection, the live GC heap by kind and count: objects by class kind (function
//                       objects split into user closures / class constructors / runtime functions; plain objects into
//                       prototypes and others), strings (flat / interned / rope), and the out-of-line blocks (value arrays,
//                       raw bytes, runtime structs) attributed to the first object kind found pointing at them; then the
//                       hidden classes (malloc: the class structs and their key / transition / attribute tables), malloc's
//                       totals (mallinfo2) and the process's mappings from /proc/self/smaps grouped (the program's
//                       text / rodata / data / bss, the GC reservation, the malloc heap, other anonymous memory, stacks,
//                       shared libraries). Printed to stderr, or appended to $TSN2_HEAP_CENSUS_OUT.
// Not from a signal handler (the collection is not async-signal-safe): exits by a signal print the counters only.
#ifndef TSN2_CENSUS_H
#define TSN2_CENSUS_H
#if TSN2_RT_UNIT   // the runtime unit only (tsn2_linkage.h): file-local helpers
TSN2_FN const char *tsn2_census_kname(uint32_t k) {
  switch (k) {
  case 0: return "plain object"; case 1: return "function"; case 2: return "array"; case 3: return "accessor pair";
  case 4: return "Map"; case 5: return "Set"; case 6: return "Error"; case 7: return "collection iterator"; case 8: return "Proxy";
  case 9: return "iterator record"; case 10: return "WeakMap"; case 11: return "WeakSet"; case 12: return "Date"; case 13: return "WeakRef";
  case 14: return "RegExp"; case 15: return "module namespace"; case 16: return "arguments"; case 17: return "primitive wrapper";
  case 20: return "ArrayBuffer"; case 21: return "typed array / Buffer / DataView"; case 0x46: return "Promise"; case 0x47: return "generator";
  case 0x48: return "async generator"; case 0x49: return "array iterator"; case 0x4c: return "async-from-sync iterator"; case 0x50: return "FinalizationRegistry"; case 0x51: return "Iterator Helper";
  default: return NULL;
  }
}
#ifdef __APPLE__
void tsn2_census_report(void) {}
#else
#include <malloc.h>
#include <unistd.h>
#include <elf.h>
#include <fcntl.h>
#include <sys/mman.h>

typedef struct TsnCensusRow2 { const char *name; size_t n, bytes; } TsnCensusRow2;
enum { TSN2_CEN_MAX = 96 };

// object categories: 0..63 by class kind, then the function / plain splits
enum { TSN2_CEN_FN_USER = 64, TSN2_CEN_FN_CLOSURE, TSN2_CEN_FN_CLASS, TSN2_CEN_FN_RT, TSN2_CEN_PROTO, TSN2_CEN_OTHERKIND, TSN2_CEN_NCAT };
TSN2_FN const char *tsn2_census_cname(int c, char *buf, size_t n) {
  switch (c) {
  case 1: return "function (other)";
  case TSN2_CEN_FN_USER: return "function: user, no captures";
  case TSN2_CEN_FN_CLOSURE: return "function: user closure (captures)";
  case TSN2_CEN_FN_CLASS: return "function: class constructor";
  case TSN2_CEN_FN_RT: return "function: runtime / built-in";
  case TSN2_CEN_PROTO: return "plain object: prototype (unshared class)";
  case TSN2_CEN_OTHERKIND: return "object of another kind";
  default: { const char *k = tsn2_census_kname((uint32_t)c); if (k) return k; snprintf(buf, n, "kind 0x%x", c); return buf; }
  }
}
TSN2_FN int tsn2_census_cat(TsnObj2 *o) {
  TsnHC2 *hc = o->hc;
  if (!hc) return TSN2_CEN_OTHERKIND;
  if (hc->kind == TSN2_K_FUNC) {
    TsnFn2 *f = (TsnFn2 *)o;
    if (f->flags & TSN2_FN_CLASS) return TSN2_CEN_FN_CLASS;
    if (!(f->flags & TSN2_FN_USER)) return TSN2_CEN_FN_RT;
    return f->nenv ? TSN2_CEN_FN_CLOSURE : TSN2_CEN_FN_USER;
  }
  if (hc->kind == TSN2_K_PLAIN && (hc->oflags & TSN2_HC_PROTO)) return TSN2_CEN_PROTO;
  return hc->kind < 64 ? (int)hc->kind : (hc->kind >= 0x40 && hc->kind < 0x60 ? (int)hc->kind - 0x40 + 32 : TSN2_CEN_OTHERKIND);
}
static inline bool tsn2_census_start(const char *p) {
  if (!tsn2_gc_isold(p) || p >= tsn2_gc.hi || ((uintptr_t)p & 7)) return false;
  size_t g = tsn2_gi(p);
  return (tsn2_gc.starts[g >> 6] >> (g & 63)) & 1;
}
TSN2_FN void tsn2_census_row(FILE *f, const char *name, size_t n, size_t bytes, size_t total) {
  fprintf(f, "  %-52s %9zu %11zu  %5.1f%%\n", name, n, bytes, total ? 100.0 * (double)bytes / (double)total : 0.0);
}
TSN2_FN int tsn2_census_cmp(const void *a, const void *b) {
  const TsnCensusRow2 *x = (const TsnCensusRow2 *)a, *y = (const TsnCensusRow2 *)b;
  return x->bytes < y->bytes ? 1 : x->bytes > y->bytes ? -1 : 0;
}

// the GC heap: called after a major collection (every block start has its bit; blocks tile [lo, hi))
TSN2_FNS void tsn2_census_gc(FILE *f) {
  tsn2_hole_retire();   // tsn2_sl_detach() after tsn2_major() may have opened a new bump hole
  size_t ng = (size_t)(tsn2_gc.hi - tsn2_gc.lo) >> 3;
  uint8_t *own = (uint8_t *)calloc(ng ? ng : 1, 1);   // per block start: 1 + the category of its first owner object
  if (!own) return;
  size_t on[TSN2_CEN_NCAT] = {0}, ob[TSN2_CEN_NCAT] = {0};
  // pass 1: objects; the blocks their words point at
  for (char *h = tsn2_gc.lo; h < tsn2_gc.hi;) {
    TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
    char *end = h + ((size_t)hd->words + 1) * 8;
    if (hd->kind == TSN2_GK_OBJ) {
      int c = tsn2_census_cat((TsnObj2 *)(void *)(h + 8));
      on[c]++; ob[c] += (size_t)(end - h);
      for (const uint64_t *w = (const uint64_t *)(void *)(h + 8); (const char *)w < end; w++) {
        char *p = (char *)(uintptr_t)(*w & TSN2_PTRMASK) - 8;
        if (!tsn2_census_start(p)) continue;
        uint8_t k = ((TsnGcHdr2 *)(void *)p)->kind;
        if ((k == TSN2_GK_VALS || k == TSN2_GK_RAW || k == TSN2_GK_CONS || k == TSN2_GK_REFS) && !own[tsn2_gi(p)]) own[tsn2_gi(p)] = (uint8_t)(1 + c);
      }
    }
    h = end;
  }
  // pass 2: the other blocks
  size_t sn[4] = {0}, sb[4] = {0};   // flat one-byte, flat two-byte, rope; interned (of the flat ones)
  size_t vn[TSN2_CEN_NCAT][3] = {{0}}, vb[TSN2_CEN_NCAT][3] = {{0}};   // owned: VALS / RAW / CONS
  size_t un[5] = {0}, ub[5] = {0};   // unowned: cells (1 word), other value arrays, raw, runtime structs, free
  size_t total = 0, sizes[6] = {0};
  for (char *h = tsn2_gc.lo; h < tsn2_gc.hi;) {
    TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
    size_t sz = ((size_t)hd->words + 1) * 8;
    if (hd->kind != TSN2_GK_FREE) total += sz;
    switch (hd->kind) {
    case TSN2_GK_STR: {
      TsnStr2 *s = (TsnStr2 *)(void *)(h + 8);
      int i = s->kind == TSN2_SROPE ? 2 : s->kind == TSN2_S2 ? 1 : 0;
      sn[i]++; sb[i] += sz;
      if (s->interned) { sn[3]++; sb[3] += sz; }
      break;
    }
    case TSN2_GK_VALS: case TSN2_GK_RAW: case TSN2_GK_CONS: case TSN2_GK_REFS: {
      int j = hd->kind == TSN2_GK_VALS ? 0 : hd->kind == TSN2_GK_RAW ? 1 : 2;
      uint8_t o = own[tsn2_gi(h)];
      if (o) { vn[o - 1][j]++; vb[o - 1][j] += sz; }
      else {
        int u = j == 0 ? (hd->words == 1 ? 0 : 1) : j + 1;
        un[u]++; ub[u] += sz;
      }
      break;
    }
    case TSN2_GK_FREE: un[4]++; ub[4] += sz; break;
    default: break;
    }
    sizes[sz <= 16 ? 0 : sz <= 32 ? 1 : sz <= 64 ? 2 : sz <= 256 ? 3 : sz <= 4096 ? 4 : 5] += sz;
    h += sz;
  }
  free(own);
  fprintf(f, "census gc heap: %.1f MiB live in [lo, hi) of %.1f MiB (free blocks %.1f MiB)\n", total / 1048576.0, (tsn2_gc.hi - tsn2_gc.lo) / 1048576.0, ub[4] / 1048576.0);
  fprintf(f, "  %-52s %9s %11s  %6s\n", "kind", "count", "bytes", "share");
  TsnCensusRow2 rows[TSN2_CEN_MAX]; int nr = 0;
  static char names[TSN2_CEN_NCAT * 4][96];
  for (int c = 0; c < TSN2_CEN_NCAT && nr < TSN2_CEN_MAX - 8; c++) {
    char b[48]; const char *nm = c >= 32 && c < 64 && !tsn2_census_kname((uint32_t)c) ? (snprintf(b, sizeof b, "%s", tsn2_census_kname((uint32_t)(c - 32 + 0x40)) ? tsn2_census_kname((uint32_t)(c - 32 + 0x40)) : "kind 0x4?"), b) : tsn2_census_cname(c, b, sizeof b);
    if (on[c]) { snprintf(names[nr], 96, "obj  %s", nm); rows[nr] = (TsnCensusRow2){ names[nr], on[c], ob[c] }; nr++; }
    static const char *const jn[3] = { "values", "raw", "struct" };
    for (int j = 0; j < 3 && nr < TSN2_CEN_MAX - 8; j++)
      if (vn[c][j]) { snprintf(names[nr], 96, "  +  %s: %s", nm, jn[j]); rows[nr] = (TsnCensusRow2){ names[nr], vn[c][j], vb[c][j] }; nr++; }
  }
  static const char *const sname[3] = { "str  flat one-byte", "str  flat two-byte", "str  rope" };
  for (int i = 0; i < 3; i++) if (sn[i]) rows[nr++] = (TsnCensusRow2){ sname[i], sn[i], sb[i] };
  static const char *const uname[4] = { "cell (captured variable, unowned)", "value array (unowned)", "raw block (unowned)", "runtime struct (frames, reactions, jobs; unowned)" };
  for (int i = 0; i < 4; i++) if (un[i]) rows[nr++] = (TsnCensusRow2){ uname[i], un[i], ub[i] };
  qsort(rows, (size_t)nr, sizeof rows[0], tsn2_census_cmp);
  for (int i = 0; i < nr; i++) tsn2_census_row(f, rows[i].name, rows[i].n, rows[i].bytes, total);
  fprintf(f, "  (strings: %zu interned, %zu bytes)\n", sn[3], sb[3]);
  fprintf(f, "  block sizes (bytes in blocks of): <=16 %zu, <=32 %zu, <=64 %zu, <=256 %zu, <=4K %zu, >4K %zu\n", sizes[0], sizes[1], sizes[2], sizes[3], sizes[4], sizes[5]);
}

// TSN2_MALLOC_CENSUS (compile with -DTSN2_MALLOC_CENSUS=1, measurement builds only): malloc / calloc / realloc / free /
// posix_memalign / aligned_alloc / memalign are interposed; each live block remembers its caller (the return address)
// and size in a side table, and the census prints the live bytes by caller as `exe+0x<offset>` (tools/pi/v2-fncount.sh
// names them from the symbol table).
#if defined(TSN2_MALLOC_CENSUS) && TSN2_MALLOC_CENSUS
extern void *__libc_malloc(size_t), *__libc_calloc(size_t, size_t), *__libc_realloc(void *, size_t), *__libc_memalign(size_t, size_t);
extern void __libc_free(void *);
extern char __executable_start[], etext[];
typedef struct TsnMcEnt2 { void *p; void *site; size_t n; } TsnMcEnt2;
TSN2_VAR TsnMcEnt2 *tsn2_mc_tab; TSN2_VAR size_t tsn2_mc_cap, tsn2_mc_n, tsn2_mc_tomb; TSN2_VAR int tsn2_mc_lock;
static inline size_t tsn2_mc_h(void *p) { uint64_t x = (uint64_t)(uintptr_t)p; x ^= x >> 33; x *= 0xff51afd7ed558ccdull; x ^= x >> 33; return (size_t)x; }
static inline void tsn2_mc_lk(void) { while (__atomic_exchange_n(&tsn2_mc_lock, 1, __ATOMIC_ACQUIRE)) {} }
static inline void tsn2_mc_ul(void) { __atomic_store_n(&tsn2_mc_lock, 0, __ATOMIC_RELEASE); }
#define TSN2_MC_TOMB ((void *)1)
TSN2_FN void tsn2_mc_grow(void) {
  size_t oc = tsn2_mc_cap, nc = oc ? oc * 2 : 1u << 16;
  TsnMcEnt2 *o = tsn2_mc_tab, *t = (TsnMcEnt2 *)__libc_calloc(nc, sizeof *t);
  if (!t) return;
  for (size_t i = 0; i < oc; i++)
    if (o[i].p && o[i].p != TSN2_MC_TOMB) { size_t j = tsn2_mc_h(o[i].p) & (nc - 1); while (t[j].p) j = (j + 1) & (nc - 1); t[j] = o[i]; }
  tsn2_mc_tab = t; tsn2_mc_cap = nc; tsn2_mc_tomb = 0;
  __libc_free(o);
}
TSN2_FN void tsn2_mc_add(void *p, size_t n, void *site) {
  if (!p) return;
  tsn2_mc_lk();
  if ((tsn2_mc_n + tsn2_mc_tomb + 1) * 2 > tsn2_mc_cap) tsn2_mc_grow();
  if (tsn2_mc_cap) {
    size_t j = tsn2_mc_h(p) & (tsn2_mc_cap - 1);
    while (tsn2_mc_tab[j].p && tsn2_mc_tab[j].p != TSN2_MC_TOMB) j = (j + 1) & (tsn2_mc_cap - 1);
    if (tsn2_mc_tab[j].p == TSN2_MC_TOMB) tsn2_mc_tomb--;
    tsn2_mc_tab[j] = (TsnMcEnt2){ p, site, n }; tsn2_mc_n++;
  }
  tsn2_mc_ul();
}
TSN2_FN void tsn2_mc_del(void *p) {
  if (!p) return;
  tsn2_mc_lk();
  if (tsn2_mc_cap) {
    size_t j = tsn2_mc_h(p) & (tsn2_mc_cap - 1);
    while (tsn2_mc_tab[j].p) { if (tsn2_mc_tab[j].p == p) { tsn2_mc_tab[j].p = TSN2_MC_TOMB; tsn2_mc_n--; tsn2_mc_tomb++; break; } j = (j + 1) & (tsn2_mc_cap - 1); }
  }
  tsn2_mc_ul();
}
void *malloc(size_t n) { void *p = __libc_malloc(n); tsn2_mc_add(p, n, __builtin_return_address(0)); return p; }
void *calloc(size_t a, size_t b) { void *p = __libc_calloc(a, b); tsn2_mc_add(p, a * b, __builtin_return_address(0)); return p; }
void *realloc(void *o, size_t n) { tsn2_mc_del(o); void *p = __libc_realloc(o, n); tsn2_mc_add(p, n, __builtin_return_address(0)); if (!p && o && n) tsn2_mc_add(o, 0, NULL); return p; }
void free(void *p) { tsn2_mc_del(p); __libc_free(p); }
void *memalign(size_t a, size_t n) { void *p = __libc_memalign(a, n); tsn2_mc_add(p, n, __builtin_return_address(0)); return p; }
void *aligned_alloc(size_t a, size_t n) { void *p = __libc_memalign(a, n); tsn2_mc_add(p, n, __builtin_return_address(0)); return p; }
int posix_memalign(void **r, size_t a, size_t n) { void *p = __libc_memalign(a, n); if (!p) return 12; *r = p; tsn2_mc_add(p, n, __builtin_return_address(0)); return 0; }
typedef struct TsnMcSite2 { void *site; size_t n, bytes; } TsnMcSite2;
TSN2_FN int tsn2_mc_cmp(const void *a, const void *b) { const TsnMcSite2 *x = (const TsnMcSite2 *)a, *y = (const TsnMcSite2 *)b; return x->bytes < y->bytes ? 1 : x->bytes > y->bytes ? -1 : 0; }
TSN2_FN void tsn2_census_msites(FILE *f) {
  tsn2_mc_lk();
  size_t ns = 0, cs = 4096, tot = 0, cnt = 0;
  TsnMcSite2 *s = (TsnMcSite2 *)__libc_calloc(cs, sizeof *s);
  for (size_t i = 0; s && i < tsn2_mc_cap; i++) {
    TsnMcEnt2 *e = &tsn2_mc_tab[i];
    if (!e->p || e->p == TSN2_MC_TOMB) continue;
    tot += e->n; cnt++;
    size_t k = 0; while (k < ns && s[k].site != e->site) k++;
    if (k == ns) { if (ns == cs) continue; s[ns++] = (TsnMcSite2){ e->site, 0, 0 }; }
    s[k].n++; s[k].bytes += e->n;
  }
  tsn2_mc_ul();
  if (!s) return;
  qsort(s, ns, sizeof *s, tsn2_mc_cmp);
  // offsets from the executable's start (linker symbols; tools/pi/v2-fncount.sh names them); others printed as addresses
  uintptr_t lo = (uintptr_t)__executable_start, hi = (uintptr_t)etext;
  fprintf(f, "census malloc by caller: %zu live blocks, %zu bytes requested, %zu callers\n", cnt, tot, ns);
  for (size_t k = 0; k < ns && k < 60; k++) {
    uintptr_t a = (uintptr_t)s[k].site;
    if (a >= lo && a < hi) fprintf(f, "  mc %10zu %8zu exe+0x%lx\n", s[k].bytes, s[k].n, (unsigned long)(a - lo));
    else fprintf(f, "  mc %10zu %8zu lib@0x%lx\n", s[k].bytes, s[k].n, (unsigned long)a);
  }
  __libc_free(s);
}
#else
TSN2_FN void tsn2_census_msites(FILE *f) { (void)f; }
#endif

// the collector's state before the census collects: its counters, and the free blocks by size (a heap much larger than its
// live bytes is made of these)
TSN2_FN void tsn2_census_free(FILE *f) {
  size_t n[34] = {0}, sz[34] = {0}, used = 0;
  tsn2_hole_retire();
  for (char *h = tsn2_gc.lo; h < tsn2_gc.hi;) {
    TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)h;
    size_t b = ((size_t)hd->words + 1) * 8;
    if (hd->kind == TSN2_GK_FREE) { unsigned k = 63 - (unsigned)__builtin_clzll((unsigned long long)b); if (k > 33) k = 33; n[k]++; sz[k] += b; }
    else used += b;
    h += b;
  }
  fprintf(f, "census gc: %llu minor, %llu major; heap [lo, hi) %.1f MiB, allocated blocks %.1f MiB (counted %.1f, young %.1f of %.1f, next major at %.1f, peak %.1f), allocated since start %.1f MiB, freed by minor %.1f MiB\n",
          (unsigned long long)tsn2_gc.n_minor, (unsigned long long)tsn2_gc.n_major, (double)(tsn2_gc.hi - tsn2_gc.lo) / 1048576, used / 1048576.0, tsn2_gc.used / 1048576.0,
          tsn2_gc.young_bytes / 1048576.0, tsn2_gc.young_budget / 1048576.0, tsn2_gc.next_major / 1048576.0, tsn2_gc.peak / 1048576.0, tsn2_gc.alloc_bytes / 1048576.0, tsn2_gc.freed_minor / 1048576.0);
  fputs("census gc free blocks (size: count, KiB):", f);
  for (int k = 0; k < 34; k++) if (n[k]) fprintf(f, " 2^%d: %zu, %zu;", k, n[k], sz[k] >> 10);
  fputc('\n', f);
}

// the empty classes that most classes come from (classes are never freed: what makes them without end shows here), with the
// keys of the last class made from each
typedef struct { TsnHC2 *base, *last; size_t n; } TsnHcBase2;
TSN2_FN int tsn2_hcbase_cmp(const void *a, const void *b) { size_t x = ((const TsnHcBase2 *)a)->n, y = ((const TsnHcBase2 *)b)->n; return x < y ? 1 : x > y ? -1 : 0; }
TSN2_FN void tsn2_census_hcs(FILE *f) {
  size_t cap = 1; while (cap < 2 * tsn2_nhcs + 2) cap *= 2;
  TsnHcBase2 *t = (TsnHcBase2 *)calloc(cap, sizeof *t);
  if (!t) return;
  for (size_t i = 0; i < tsn2_nhcs; i++) {
    TsnHC2 *b = tsn2_hc_base(tsn2_hc_at(i));
    size_t k = ((uintptr_t)b >> 4) * 0x9E3779B97F4A7C15ull & (cap - 1);
    while (t[k].base && t[k].base != b) k = (k + 1) & (cap - 1);
    t[k].base = b; t[k].last = tsn2_hc_at(i); t[k].n++;
  }
  qsort(t, cap, sizeof *t, tsn2_hcbase_cmp);
  for (size_t i = 0; i < 8 && i < cap && t[i].base; i++) {
    TsnHC2 *h = t[i].last;
    fprintf(f, "census classes: %zu from one root (kind %u, capacity %u); the last, %u keys:", t[i].n, h->kind, h->cap, h->nkeys);
    for (uint32_t j = 0; j < h->nkeys && j < 24; j++) if (tsn2_key_private(h->keys[j])) fputs(" #", f); else fprintf(f, " %.40s", tsn2_key_symbol(h->keys[j]) ? "@" : tsn2_str_cstr(h->keys[j]));
    fputc('\n', f);
  }
  free(t);
}

TSN2_FN void tsn2_census_malloc(FILE *f) {
  size_t hb = 0, keys = 0, tr = 0, attr = 0, ptr = 0, nkeys = 0, karr = 0;
  for (size_t i = 0; i < tsn2_nhcs; i++) {
    TsnHC2 *h = tsn2_hc_at(i);
    hb += sizeof(TsnHC2);
    if (h->keys) {   // each shared key array once: counted by the class whose last key is the array's last used one
      nkeys += h->nkeys;
      TsnKeyArr2 *ka = tsn2_keyarr(h->keys);
      if (ka->used == h->nkeys && !(h->oflags & TSN2_HC_INTEG)) { keys += sizeof(TsnKeyArr2) + (size_t)ka->cap * sizeof(TsnStr2 *); karr++; }
    }
    tr += (size_t)h->trcap * sizeof(*h->tr);
    if (h->attr) attr += h->nkeys;
    ptr += h->rare ? sizeof *h->rare + ((size_t)h->rare->ptrcap + h->rare->ftrcap) * sizeof(void *) : 0;
  }
  fprintf(f, "census hidden classes (malloc): %zu classes, %zu keys (views); structs %zu, %zu key arrays %zu, transitions %zu, attributes %zu, proto/flag transitions %zu, registry %zu bytes\n",
          tsn2_nhcs, nkeys, hb, karr, keys, tr, attr, ptr, tsn2_chcs * sizeof(void *));
  tsn2_census_hcs(f);
#if defined(__GLIBC__) && (__GLIBC__ > 2 || (__GLIBC__ == 2 && __GLIBC_MINOR__ >= 33))
  struct mallinfo2 m = mallinfo2();
  fprintf(f, "census malloc: in use %.1f MiB (arena %.1f MiB, mmapped %.1f MiB in %zu chunks), free in arena %.1f MiB, top pad %.1f MiB\n",
          m.uordblks / 1048576.0 + m.hblkhd / 1048576.0, m.arena / 1048576.0, m.hblkhd / 1048576.0, (size_t)m.hblks, m.fordblks / 1048576.0, m.keepcost / 1048576.0);
#endif
  tsn2_census_msites(f);
}

// /proc/self/smaps grouped: Rss / Private_Dirty per group (kB)
TSN2_FNS void tsn2_census_smaps(FILE *f) {
  FILE *s = fopen("/proc/self/smaps", "r");
  if (!s) return;
  char self[4096] = ""; ssize_t sl = readlink("/proc/self/exe", self, sizeof self - 1); if (sl > 0) self[sl] = 0;
  enum { G_TEXT, G_RODATA, G_DATA, G_BSS, G_GC, G_HEAP, G_ANON, G_STACK, G_LIB, G_OTHER, G_N };
  static const char *const gname[G_N] = { "program text (r-x)", "program rodata (r--)", "program data (rw-, file)", "program bss / anon after data", "GC heap reservation", "[heap] (malloc brk)", "other anonymous (malloc mmap, thread stacks, …)", "[stack]", "shared libraries", "other" };
  size_t rss[G_N] = {0}, pd[G_N] = {0}, sz[G_N] = {0};
  char line[4608]; int g = G_OTHER; bool last_self = false;
  while (fgets(line, sizeof line, s)) {
    unsigned long a, b; char perm[8]; unsigned long off; char dev[16]; unsigned long ino; char path[4096] = "";
    if (sscanf(line, "%lx-%lx %7s %lx %15s %lu %4095[^\n]", &a, &b, perm, &off, dev, &ino, path) >= 6 && strchr(line, '-') < strchr(line, ' ')) {
      char *p = path; while (*p == ' ') p++;
      bool isself = self[0] && !strcmp(p, self);
      if (isself) g = perm[2] == 'x' ? G_TEXT : perm[1] == 'w' ? G_DATA : G_RODATA;
      else if (!*p && (((char *)a <= tsn2_gc.lo && tsn2_gc.lo < (char *)b) || (tsn2_gc.nlo && (char *)a <= tsn2_gc.nlo && tsn2_gc.nlo < (char *)b))) g = G_GC;
      else if (!*p && last_self) g = G_BSS;
      else if (!strcmp(p, "[heap]")) g = G_HEAP;
      else if (!strcmp(p, "[stack]")) g = G_STACK;
      else if (!*p) g = G_ANON;
      else if (strstr(p, ".so")) g = G_LIB;
      else g = G_OTHER;
      last_self = isself;
      sz[g] += (b - a) / 1024;
      continue;
    }
    unsigned long v;
    if (sscanf(line, "Rss: %lu kB", &v) == 1) rss[g] += v;
    else if (sscanf(line, "Private_Dirty: %lu kB", &v) == 1) pd[g] += v;
  }
  fclose(s);
  size_t tr = 0; for (int i = 0; i < G_N; i++) tr += rss[i];
  fprintf(f, "census smaps: Rss %.1f MiB\n  %-48s %10s %10s %12s\n", tr / 1024.0, "group", "Rss kB", "PrivDirty", "mapped kB");
  for (int i = 0; i < G_N; i++) if (sz[i]) fprintf(f, "  %-48s %10zu %10zu %12zu\n", gname[i], rss[i], pd[i], sz[i]);
}

// per ELF section of the executable: pages present in this process (/proc/self/pagemap bit 63) and of those the private
// copies (bit 61 clear: written, e.g. relocated or stored to — a clean file page has bit 61 set). Sizes in kB.
extern const char __executable_start[];
TSN2_FNS void tsn2_census_sections(FILE *f) {
  FILE *e = fopen("/proc/self/exe", "rb"); if (!e) return;
  Elf64_Ehdr eh; if (fread(&eh, sizeof eh, 1, e) != 1) { fclose(e); return; }
  Elf64_Shdr *sh = (Elf64_Shdr *)calloc(eh.e_shnum, sizeof *sh);
  Elf64_Phdr ph; uint64_t lo = UINT64_MAX;
  for (int i = 0; i < eh.e_phnum; i++) { fseek(e, (long)(eh.e_phoff + (uint64_t)i * eh.e_phentsize), SEEK_SET); if (fread(&ph, sizeof ph, 1, e) == 1 && ph.p_type == PT_LOAD && ph.p_vaddr < lo) lo = ph.p_vaddr & ~(uint64_t)4095; }
  uint64_t bias = (uint64_t)(uintptr_t)__executable_start - lo;
  fseek(e, (long)eh.e_shoff, SEEK_SET);
  if (!sh || fread(sh, sizeof *sh, eh.e_shnum, e) != eh.e_shnum) { fclose(e); free(sh); return; }
  char *names = (char *)malloc(sh[eh.e_shstrndx].sh_size);
  fseek(e, (long)sh[eh.e_shstrndx].sh_offset, SEEK_SET);
  if (!names || fread(names, 1, sh[eh.e_shstrndx].sh_size, e) != sh[eh.e_shstrndx].sh_size) { fclose(e); free(sh); free(names); return; }
  fclose(e);
  int pm = open("/proc/self/pagemap", O_RDONLY);
  if (pm < 0) { free(sh); free(names); return; }
  fprintf(f, "census sections: %-24s %10s %10s %10s\n", "section", "size kB", "present", "private");
  for (int i = 0; i < eh.e_shnum; i++) {
    if (!(sh[i].sh_flags & SHF_ALLOC) || sh[i].sh_type == SHT_NOBITS || sh[i].sh_size < 65536) continue;
    uint64_t a = (sh[i].sh_addr + bias) & ~(uint64_t)4095, b = sh[i].sh_addr + bias + sh[i].sh_size;
    size_t pres = 0, priv = 0;
    for (uint64_t p = a; p < b; p += 4096 * 512) {
      uint64_t ent[512]; size_t n = (size_t)((b - p + 4095) / 4096); if (n > 512) n = 512;
      if (pread(pm, ent, n * 8, (off_t)(p / 4096 * 8)) != (ssize_t)(n * 8)) break;
      for (size_t j = 0; j < n; j++) if (ent[j] >> 63) { pres++; if (!((ent[j] >> 61) & 1)) priv++; }
    }
    fprintf(f, "census sections: %-24s %10lu %10zu %10zu\n", names + sh[i].sh_name, (unsigned long)(sh[i].sh_size / 1024), pres * 4, priv * 4);
  }
  // .rodata by symbol-name prefix (up to the first '_' after the first character, e.g. ks_ lt_ L<hash>): bytes and the
  // bytes on present pages
  int ro = -1, st = -1;
  for (int i = 0; i < eh.e_shnum; i++) { if (!strcmp(names + sh[i].sh_name, ".rodata")) ro = i; if (sh[i].sh_type == SHT_SYMTAB) st = i; }
  if (ro >= 0 && st >= 0) {
    uint64_t a = (sh[ro].sh_addr + bias) & ~(uint64_t)4095, b = sh[ro].sh_addr + bias + sh[ro].sh_size;
    size_t np = (size_t)((b - a + 4095) / 4096);
    uint8_t *pr = (uint8_t *)calloc(np, 1);
    for (size_t j = 0; pr && j < np; j++) { uint64_t ent; if (pread(pm, &ent, 8, (off_t)((a / 4096 + j) * 8)) == 8) pr[j] = (uint8_t)(ent >> 63); }
    FILE *e2 = fopen("/proc/self/exe", "rb");
    Elf64_Sym *sy = (Elf64_Sym *)malloc(sh[st].sh_size); char *sn = (char *)malloc(sh[sh[st].sh_link].sh_size);
    if (pr && e2 && sy && sn && !fseek(e2, (long)sh[st].sh_offset, SEEK_SET) && fread(sy, 1, sh[st].sh_size, e2) == sh[st].sh_size
        && !fseek(e2, (long)sh[sh[st].sh_link].sh_offset, SEEK_SET) && fread(sn, 1, sh[sh[st].sh_link].sh_size, e2) == sh[sh[st].sh_link].sh_size) {
      struct { char p[12]; size_t n, bytes, pres; } g[64]; int ng = 0; size_t all = 0, allp = 0;
      for (size_t k = 0; k < sh[st].sh_size / sizeof *sy; k++) {
        if (sy[k].st_shndx != ro || !sy[k].st_size) continue;
        const char *nm = sn + sy[k].st_name; char px[12]; int l = 0;
        px[l++] = nm[0] ? nm[0] : '?';
        for (const char *q = nm + 1; *q && l < 10; q++) { if (*q >= '0' && *q <= '9' && l == 1) break; px[l++] = *q; if (*q == '_' || *q == '.') break; }
        px[l] = 0;
        uint64_t s0 = sy[k].st_value + bias, s1 = s0 + sy[k].st_size; size_t pb = 0;
        for (uint64_t q = s0; q < s1;) { uint64_t pe = (q & ~(uint64_t)4095) + 4096; if (pe > s1) pe = s1; size_t j = (size_t)((q - a) / 4096); if (j < np && pr[j]) pb += pe - q; q = pe; }
        int gi = 0; while (gi < ng && strcmp(g[gi].p, px)) gi++;
        if (gi == ng) { if (ng == 63) gi = 62; else { memcpy(g[ng].p, px, sizeof px); g[ng].n = g[ng].bytes = g[ng].pres = 0; ng++; } }
        g[gi].n++; g[gi].bytes += sy[k].st_size; g[gi].pres += pb; all += sy[k].st_size; allp += pb;
      }
      fprintf(f, "census rodata symbols: %zu kB in symbols (%zu kB on present pages) of %lu kB\n", all / 1024, allp / 1024, (unsigned long)(sh[ro].sh_size / 1024));
      for (int gi = 0; gi < ng; gi++) if (g[gi].bytes >= 262144 || g[gi].pres >= 262144) fprintf(f, "census rodata: %-12s %8zu syms %10zu kB %10zu kB present\n", g[gi].p, g[gi].n, g[gi].bytes / 1024, g[gi].pres / 1024);
    }
    if (e2) fclose(e2);
    free(pr); free(sy); free(sn);
  }
  close(pm); free(sh); free(names);
}

// experiment (2026-12-08): TSN2_TEXT_MADV=1 → madvise(MADV_RANDOM) on the program text before main, which
// turns off the kernel's fault-around (read-around) for that range: only the pages executed are mapped
extern char etext[];
#ifndef TSN2_EMBED
__attribute__((constructor)) TSN2_FN void tsn2_text_madvise(void) {
  const char *e = getenv("TSN2_TEXT_MADV");
  if (!e || *e != '1') return;
  uintptr_t a = (uintptr_t)__executable_start & ~(uintptr_t)4095, b = ((uintptr_t)etext + 4095) & ~(uintptr_t)4095;
  madvise((void *)a, b - a, MADV_RANDOM);
}
#endif

void tsn2_census_report(void) {
  const char *e = getenv("TSN2_HEAP_CENSUS");
  if (!e || !*e || *e == '0' || !tsn2_gc.inited || tsn2_gc.phase) return;
  const char *p = getenv("TSN2_HEAP_CENSUS_OUT");
  FILE *f = p && *p ? fopen(p, "a") : stderr;
  if (!f) return;
  fprintf(f, "census pid %d\n", (int)getpid());
  tsn2_census_smaps(f);   // before the collection (what the process held)
  tsn2_census_sections(f);
  tsn2_census_free(f);
  tsn2_gc_collect(true);
  tsn2_census_gc(f);
  tsn2_census_malloc(f);
  if (f != stderr) fclose(f); else fflush(f);
}
#endif
#endif
#endif
