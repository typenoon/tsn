// tsn2_stk.h — objects on the C stack (docs/design-v2-ir.md §12.2–12.3; src/mir_escape.rs, TSN_V2_OPT=stack).
//
// An object literal that never outlives its frame is a C local of the generated function: `uint64_t skN[3 + cap]` (16-byte
// aligned), word 1 a GC header (TSN2_STK_HDR: kind OBJ, aux TSN2_STK_AUX), the object (hc + cap slots) from word 2 — the
// heap layout, so every access path works unchanged; its TsnV is the usual object encoding. Nothing in the heap ever points
// to it (the analysis); the conservative stack scan sees its slots as roots; marking ignores it (not in the heap range); a
// write barrier on its slots is a no-op (address outside the heap). Its overflow storage (keys added later) is on the heap.
//
// TSN2_VERIFY (TSN_V2_OPT=...,checkproofs): the net for an analysis bug, loud:
//   - every barrier'd heap store (tsn2_wb / tsn2_wb_range) checks the stored value is not an object on the stack;
//   - every collection checks no heap slot or global it visits holds one (tsn2_visit_v; with TSN2_GC_STRESS: at every
//     allocation) — this covers the initializing stores without a barrier (new blocks), module variables, thrown values;
//   - a function with stack objects checks its returned value is not one of them (TSN2_STK_RET);
//   - when the function's frame ends its stack objects' hc is poisoned (cleanup attribute): a later use faults.
#ifndef TSN2_STK_H
#define TSN2_STK_H
#define TSN2_STK_AUX 0x57ACull
#define TSN2_STK_HDR(cap) ((uint64_t)(1u + (uint32_t)(cap)) | ((uint64_t)TSN2_GK_OBJ << 32) | (TSN2_STK_AUX << 48))
// the object of buffer k, its header set
#define TSN2_STK_OBJ(k, h, cap) ({ (k)[1] = TSN2_STK_HDR(cap); TsnObj2 *s_ = (TsnObj2 *)(void *)((k) + 2); s_->hc = (h); s_; })
// `new C(...)` of a base class into buffer k of cap slots (OOp::NewInst with `stk`): when the site's cached class fits;
// otherwise (first construction, a class that grew) the heap, as tsn2p_new_inst (ks: its slot kinds; the cached class is
// then the kinded one, whose number slots are +0: all-zero bits)
static inline __attribute__((always_inline)) TsnV tsn2p_new_inst_stk(TsnV ctor, TsnHC2 **cache, int n, TsnStr2 *const *keys, const uint8_t *ks, uint64_t *k, uint32_t cap) {
  TsnHC2 *h = *cache, *r = ((TsnFn2 *)tsn2_o(ctor))->inst_hc;
  if (__builtin_expect(h && r && h->proto == r->proto && h->cap <= cap, 1)) {
    TsnObj2 *o = TSN2_STK_OBJ(k, h, h->cap);
    memset(o->s, 0, sizeof(TsnV) * h->cap);
    return tsn2_ov(o);
  }
  return tsn2p_new_inst_slow(ctor, cache, n, keys, ks);
}
// A zero-argument arrow that returns a single by-value capture. Only the
// direct entry reads its environment. No JavaScript code sees this wrapper.
static inline TsnV tsn2_getter_stk(uint64_t *k, TsnCode2 code, const char *name, TsnV value) {
  _Static_assert(sizeof(TsnFn2) + sizeof(TsnV) <= 9 * sizeof(uint64_t), "getter frame slot");
  TsnFn2 *f = (TsnFn2 *)TSN2_STK_OBJ(k, tsn2_hc_fnroot(), 8);
  f->s0 = 0; f->code = code; f->name = name; f->construct = NULL;
  f->flags = TSN2_FN_USER; f->inst_cap = 0; f->inst_hc = NULL;
  f->nenv = 1; f->vmask = 1; f->env[0] = value;
  return tsn2_ov((TsnObj2 *)f);
}
// (array literals on the stack: tsn2_new_arr_stk in tsn2_arr.h, the one file that touches the element storage)
#ifdef TSN2_VERIFY
#define TSN2_STK_POISON ((TsnHC2 *)(uintptr_t)0xDEAD57AC0000ull)
// a value that is an object in the C stack (between this frame and the scanned stack's top)
static inline bool tsn2_stk_is(uint64_t v) {
  if ((v >> 48) != TSN2_OBJ) return false;
  uintptr_t a = (uintptr_t)(v & 0xFFFFFFFFFFFFull), b = (uintptr_t)tsn2_gc.stack_base, sp = (uintptr_t)__builtin_frame_address(0);
  return b && a >= sp - 4096 && a < b;
}
TSN2_FN __attribute__((noinline, cold, noreturn)) void tsn2_stk_fail(const char *what, const void *at) {
  fprintf(stderr, "tsn: VERIFY: an object on the stack %s (%p): escape analysis bug (src/mir_escape.rs)\n", what, at);
  abort();
}
TSN2_FN void tsn2_stk_wbchk(const void *slot) { if (tsn2_stk_is(*(const uint64_t *)slot)) tsn2_stk_fail("stored into the heap", slot); }
// a heap slot or a root holds it (the collector's visit of tagged slots)
TSN2_FN void tsn2_stk_visitchk(uint64_t v) { if (tsn2_stk_is(v)) tsn2_stk_fail("reached from the heap or a global", (void *)(uintptr_t)(v & 0xFFFFFFFFFFFFull)); }
TSN2_FN void tsn2_stk_wbchk_range(const void *p, size_t n) { for (size_t i = 0; i < n; i++) tsn2_stk_wbchk((const uint64_t *)p + i); }
static inline void tsn2_stk_poison(void *k) { ((TsnObj2 *)(void *)((uint64_t *)k + 2))->hc = TSN2_STK_POISON; }
#define TSN2_STK_DECL(n, cap) uint64_t sk##n[3 + (cap)] __attribute__((aligned(16), cleanup(tsn2_stk_poison)))
// the returned value v is none of this frame's stack objects [lo, hi)
#define TSN2_STK_RET(v, lo, hi) do { uintptr_t a_ = (uintptr_t)((v) & 0xFFFFFFFFFFFFull); if (((v) >> 48) == TSN2_OBJ && a_ >= (uintptr_t)(lo) && a_ < (uintptr_t)(hi)) tsn2_stk_fail("returned", (void *)a_); } while (0)
#else
#define TSN2_STK_DECL(n, cap) uint64_t sk##n[3 + (cap)] __attribute__((aligned(16)))
#define TSN2_STK_RET(v, lo, hi) ((void)0)
#endif
#endif
