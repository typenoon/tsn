// tsn2_async.h — generators, async functions, promises and the event loop (v2). Included at the end of tsn2.h.
//
// Generators and async functions are compiled to resumable bodies over a frame (src/emit_c_exc.rs): `fr->body(fr,
// kind, value)` runs until the next yield (fr->why = 1), await (2), or completion (0; a pending exception = abrupt).
// The drivers here implement the spec's generator objects (ECMA-262 27.5), async functions (27.7), async generators
// (27.6) and promises (27.2) on top, with Node's queues: process.nextTick ticks, the V8 microtask queue, timers and
// immediates (lib/internal/process/task_queues.js, lib/internal/timers.js).
#ifndef TSN2_ASYNC_H
#define TSN2_ASYNC_H
#include <time.h>

typedef union { double d; bool b; uint64_t u; TsnV v; TsnV *c; } TsnSlot2;   // (written whole: a bool as u)
// a promise reaction: what runs when the promise settles. A await's reaction is the suspended frame itself (TsnGFrame2 starts
// with these fields; a frame awaits one promise at a time), the others are TsnThen2 or TsnAllReact2 blocks.
typedef struct TsnReact2 {
  struct TsnReact2 *next;   // the pending promise's list (circular, TsnProm2.last)
  uint32_t rkind;           // TSN2_R_*
  TsnV actx;                // the async context then() / await ran in (tsn2_actx)
} TsnReact2;
enum { TSN2_R_THEN, TSN2_R_CAP, TSN2_R_ALL, TSN2_R_ASYNC, TSN2_R_AGEN };
typedef struct TsnGFrame2 {
  TsnV (*body)(struct TsnGFrame2 *, int, TsnV);
  TsnV *env; TsnV this_;
  uint32_t state;   // resume point (0 = start)
  int why;          // after body(): 0 completed, 1 yielded, 2 awaiting
  int gstate;       // generators: 0 suspended-start, 1 suspended-yield, 2 executing, 3 completed (+4: async gen awaiting-return)
  uint32_t nw;      // the frame's size in words (the cards tsn2_gframe_run dirties; the trace of a generator's frame)
  TsnSlot2 s[];
} TsnGFrame2;
// Only for the embedded frame of a synchronous generator. Its completion is terminal.
static inline bool tsn2_gen_frame_done(const void *fr) {
  return ((const TsnGFrame2 *)fr)->gstate == 3;
}
// the frame of an async function / async generator: what only they need (their reaction to an await, the result promise or
// the request queue), then the frame. A generator's frame has none of it: 40 bytes less in every generator object (yaml
// makes 2.9 million of them, half of what it allocates; REPORT-v2bun round 7). The block starts at r: the await's reaction,
// the async generator object's hidden word and its return closures point there (TSN2_AF from the frame)
typedef struct TsnAFrame2 {
  TsnReact2 r;
  union { TsnV promise;          // async function: its result promise
  struct TsnAReq2 *queue; }; struct TsnAReq2 *qlast;  // async generators: the request queue
  TsnGFrame2 g;
} TsnAFrame2;
#define TSN2_AF(fr) ((TsnAFrame2 *)(void *)((char *)(fr) - offsetof(TsnAFrame2, g)))

// GC (docs/REPORT-v2gc.md "async"): the frame is (in) a TSN2_GK_CONS block (a TsnAFrame2) (its slots hold values, raw doubles and cell
// pointers: traced conservatively), or for a generator the tail of its generator object's block (tsn2_gen_new: traced the
// same way by tsn2_gen_trace; the collector does not move blocks). The body writes the frame only when it suspends, just
// before it returns: tsn2_gframe_run dirties the frame's cards after every run.
// The parameters are the last nparams slots, s[nslots ..] (the body reads them at every resume)
static inline uint32_t tsn2_gframe_words(uint32_t nparams, uint32_t nslots) { return (uint32_t)((sizeof(TsnGFrame2) + sizeof(TsnSlot2) * (nslots + nparams)) / 8); }
static inline TsnGFrame2 *tsn2_gframe_init(TsnGFrame2 *fr, TsnV (*body)(TsnGFrame2 *, int, TsnV), TsnV *env, TsnV this_, uint32_t nparams, const TsnV *args, uint32_t nslots) {
  fr->body = body; fr->env = env; fr->this_ = this_; fr->nw = tsn2_gframe_words(nparams, nslots);
  for (uint32_t i = 0; i < nparams; i++) fr->s[nslots + i].v = args[i];
  return fr;
}
TSN2_FN TsnGFrame2 *tsn2_gframe_new(TsnV (*body)(TsnGFrame2 *, int, TsnV), TsnV *env, TsnV this_, uint32_t nparams, const TsnV *args, uint32_t nslots) {
  TsnAFrame2 *af = (TsnAFrame2 *)tsn2_alloc(TSN2_GK_CONS, offsetof(TsnAFrame2, g) + 8 * tsn2_gframe_words(nparams, nslots));
  return tsn2_gframe_init(&af->g, body, env, this_, nparams, args, nslots);
}
static inline __attribute__((always_inline)) void tsn2_gframe_wb(const TsnGFrame2 *fr) {
#if defined(TSN2_VERIFY) || defined(TSN2_ESC)
  tsn2_wb_range(fr, fr->nw);
#else
  uintptr_t d = (uintptr_t)fr - (uintptr_t)tsn2_gc.lo;
  if (__builtin_expect(d < TSN2_HEAP_RESERVE, 1)) {
    uintptr_t c0 = d >> TSN2_CARD_SHIFT;
    uintptr_t c1 = (d + (size_t)fr->nw * 8 - 1) >> TSN2_CARD_SHIFT;
    uint8_t *cards = tsn2_gc.cards;
    do { cards[c0] = 1; } while (++c0 <= c1);
  }
#endif
}
static inline TsnV tsn2_gframe_run(TsnGFrame2 *fr, int kind, TsnV v) {
  TsnV r = fr->body(fr, kind, v);
  if (fr->why) {
    tsn2_gframe_wb(fr);   // (suspended; a completed frame is not read again)
    if (tsn2_gc_isnursery(fr)) tsn2_gc_note_cons_interior(fr);
  }
  return r;
}
// a C-frame iteration record (src/lir_iter.rs IterHere) that a suspension keeps: its words into the frame's slots, and back
// at the resume (the record's value)
TSN2_FN __attribute__((noinline)) void tsn2_iter_keep(TsnSlot2 *s, const TsnIter2 *it) { memcpy(s, it, sizeof *it); }
TSN2_FN __attribute__((noinline)) TsnV tsn2_iter_back(TsnIter2 *it, const TsnSlot2 *s) { memcpy(it, s, sizeof *it); return tsn2_ov((TsnObj2 *)(void *)it); }
// a store into a runtime struct on the GC heap that may be old
#define TSN2_ST(lhs, val) do { (lhs) = (val); tsn2_wb(&(lhs)); } while (0)

// objects with one hidden word past their inline slots (frames, promise state)
#define TSN2_K_PROMISE 0x46
#define TSN2_K_GEN 0x47
#define TSN2_K_AGEN 0x48
#define TSN2_K_ARRITER 0x49
// (a GC object; the hidden word is a GC block: promise state, frame, timer)
TSN2_FN TsnObj2 *tsn2_hidden_alloc(TsnHC2 *h, void *p) {
  TsnObj2 *o = (TsnObj2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnObj2) + sizeof(TsnV) * (h->cap + 1));
  o->hc = h; o->s[h->cap] = (TsnV)(uintptr_t)p;
  return o;
}
TSN2_FN void tsn2_hidden_trace(void *p) {
  TsnObj2 *o = (TsnObj2 *)p; tsn2_visit_inline(o, o->hc->cap); tsn2_visit_p((void **)(void *)&o->s[o->hc->cap]);
}
TSN2_GC_KIND(TSN2_K_AGEN, tsn2_hidden_trace)
TSN2_GC_KIND(TSN2_K_ARRITER + 1, tsn2_hidden_trace)   // Timeout
TSN2_GC_KIND(TSN2_K_ARRITER + 2, tsn2_hidden_trace)   // Immediate
static inline void *tsn2_hidden(TsnObj2 *o) { return (void *)(uintptr_t)o->s[o->hc->cap]; }
static inline bool tsn2_iskind(TsnV v, uint32_t k) { return tsn2_isobj(v) && tsn2_o(v)->hc->kind == k; }
TSN2_FN TsnHC2 *tsn2_kind_root(uint32_t kind, TsnObj2 *proto) {
  TsnHC2 *h = tsn2_hc_new(); h->cap = 2; h->kind = kind; h->proto = proto; tsn2_mark_proto(proto); return h;
}

TSN2_VAR TsnHC2 *tsn2_iter_site;
TSN2_FN TsnV tsn2_iter_result(TsnV v, bool done) {
  TsnStr2 *k[2] = { tsn2_k_value, tsn2_k_done }; TsnV vals[2] = { v, tsn2_bool(done) };
  return tsn2_new_obj(&tsn2_iter_site, 2, k, vals);
}

// ======================= generators (27.5) =======================
TSN2_VAR TsnHC2 *tsn2_agen_hc; TSN2_VAR TsnHC2 *tsn2_arriter_hc;
TSN2_FN TsnV tsn2_gen_new(TsnV (*body)(TsnGFrame2 *, int, TsnV), TsnV *env, TsnV this_, uint32_t nparams, const TsnV *args, uint32_t nslots);
// (a frame made by tsn2_gframe_new: copied into a generator object's block)
TSN2_FN TsnV tsn2_gen_start(TsnGFrame2 *fr) {
  TsnV g = tsn2_gen_new(fr->body, fr->env, fr->this_, 0, NULL, fr->nw - (uint32_t)(sizeof(TsnGFrame2) / 8));
  memcpy(tsn2_hidden(tsn2_o(g)), fr, (size_t)fr->nw * 8);
  tsn2_wb_range(tsn2_hidden(tsn2_o(g)), fr->nw);
  return g;
}
// a generator function's call: the generator object with its frame in the same block, after the hidden word that points to it
TSN2_FN TsnV tsn2_gen_new(TsnV (*body)(TsnGFrame2 *, int, TsnV), TsnV *env, TsnV this_, uint32_t nparams, const TsnV *args, uint32_t nslots) {
  TsnHC2 *h = tsn2_gen_hc;
  uint32_t nw = tsn2_gframe_words(nparams, nslots);
  TsnObj2 *o = (TsnObj2 *)tsn2_alloc_noinit(TSN2_GK_OBJ, sizeof(TsnObj2) + sizeof(TsnV) * 3 + (size_t)nw * 8);
  tsn2_gc_pin(o);   // embedded frame has interior self-pointer o->s[2] = &o->s[3]
  if (env && tsn2_gc_isnursery(env)) tsn2_gc_pin_interior(env);
  o->hc = h; o->s[0] = 0; o->s[1] = 0;
  TsnGFrame2 *fr = (TsnGFrame2 *)(void *)&o->s[3];
  o->s[2] = (TsnV)(uintptr_t)fr;
  fr->body = body; fr->env = env; fr->this_ = this_;
  fr->state = 0; fr->why = 0; fr->gstate = 0; fr->nw = nw;
  if (nslots) memset(fr->s, 0, sizeof(TsnSlot2) * nslots);
  for (uint32_t i = 0; i < nparams; i++) fr->s[nslots + i].v = args[i];
  return tsn2_ov(o);
}
// its inline slots, then the frame as a TSN2_GK_CONS block's words (a frame of its own: tsn2_gen_start)
TSN2_FN void tsn2_gen_trace(void *p) {
  TsnObj2 *o = (TsnObj2 *)p; uint32_t cap = o->hc->cap;
  tsn2_visit_inline(o, cap);
  TsnGFrame2 *fr = (TsnGFrame2 *)tsn2_hidden(o);
  if ((void *)fr != (void *)&o->s[cap + 1]) { tsn2_visit_p((void **)(void *)&o->s[cap]); return; }
  if (tsn2_gen_frame_done(fr)) return;
  if (fr->env) tsn2_gc_conservative((uint64_t)(uintptr_t)fr->env);
  tsn2_visit_v(&fr->this_);
  TsnV *w = (TsnV *)(void *)fr;
  for (uint32_t i = (uint32_t)(offsetof(TsnGFrame2, s) / 8); i < fr->nw; i++) {
    if (w[i] >> 48) tsn2_visit_v(&w[i]); else tsn2_gc_conservative(w[i]);
  }
}
TSN2_GC_KIND(TSN2_K_GEN, tsn2_gen_trace)
// GeneratorResume / GeneratorResumeAbrupt of a generator object: kind 0 next, 1 throw, 2 return; mk makes the result object
static inline TsnV tsn2_gen_run(TsnV g, int kind, TsnV v, TsnV (*mk)(TsnV, bool)) {
  TsnGFrame2 *fr = (TsnGFrame2 *)tsn2_hidden(tsn2_o(g));
  if (fr->gstate == 2) { tsn2_raise(TSN2_E_TYPE, "Generator is already running"); return TSN2_UNDEF; }
  if (fr->gstate == 0 && kind != 0) fr->gstate = 3;
  if (fr->gstate == 3) {
    if (kind == 1) { tsn2_rethrow(v); return TSN2_UNDEF; }
    return mk(kind == 2 ? v : TSN2_UNDEF, true);
  }
  fr->gstate = 2;
  TsnV r = tsn2_gframe_run(fr, kind, v);
  if (tsn2_pend) { fr->gstate = 3; return TSN2_UNDEF; }
  if (fr->why == 1) { fr->gstate = 1; return mk(r, false); }
  fr->gstate = 3;
  return mk(r, true);
}
TSN2_FN TsnV tsn2_gen_resume(TsnV g, int kind, TsnV v, const char *method) {
  if (!tsn2_iskind(g, TSN2_K_GEN)) {
    char m[128]; snprintf(m, sizeof m, "%s method called on incompatible receiver", method);
    TsnBuf2 b = {0}; tsn2_bputs(&b, m); tsn2_bput(&b, "", 1);
    tsn2_raise(TSN2_E_TYPE, b.p); free(b.p); return TSN2_UNDEF;
  }
  return tsn2_gen_run(g, kind, v, tsn2_iter_result);
}
// IteratorStep of a generator object whose `next` is the built-in one: the value without its result object (nobody sees
// it). False: done, or an exception is pending
TSN2_FN bool tsn2_gen_step(TsnV g, TsnV *out) {
  TsnGFrame2 *fr = (TsnGFrame2 *)tsn2_hidden(tsn2_o(g));
  if (fr->gstate == 2) { tsn2_raise(TSN2_E_TYPE, "Generator is already running"); return false; }
  if (fr->gstate == 3) return false;
  fr->gstate = 2;
  TsnV r = tsn2_gframe_run(fr, 0, TSN2_UNDEF);
  if (!tsn2_pend && fr->why == 1) { fr->gstate = 1; *out = r; return true; }
  fr->gstate = 3;
  return false;
}
TSN2_FN TsnV tsn2_gen_next(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; return tsn2_gen_resume(t, 0, argc ? argv[0] : TSN2_UNDEF, "Generator.prototype.next"); }
TSN2_FN bool tsn2_gen_plain(TsnV next, TsnV it) { return ((TsnFn2 *)tsn2_o(next))->code == tsn2_gen_next && tsn2_iskind(it, TSN2_K_GEN); }
TSN2_FN TsnV tsn2_gen_throw(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; return tsn2_gen_resume(t, 1, argc ? argv[0] : TSN2_UNDEF, "Generator.prototype.throw"); }
TSN2_FN TsnV tsn2_gen_return(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; return tsn2_gen_resume(t, 2, argc ? argv[0] : TSN2_UNDEF, "Generator.prototype.return"); }

// array iterators (for yield* over an array)
typedef struct { TsnV arr; uint32_t i; bool done; } TsnArrIt2;
TSN2_FN TsnV tsn2_arriter_next(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; (void)argc; (void)argv;
  if (!tsn2_iskind(t, TSN2_K_ARRITER)) { tsn2_raise(TSN2_E_TYPE, "next method called on incompatible receiver"); return TSN2_UNDEF; }
  TsnArrIt2 *it = (TsnArrIt2 *)tsn2_hidden(tsn2_o(t));
  TsnArr2 *a = (TsnArr2 *)tsn2_o(it->arr);
  if (it->done || it->i >= a->len) { it->done = true; return tsn2_iter_result(TSN2_UNDEF, true); }
  return tsn2_iter_result(tsn2_arr_get(a, it->i++), false);
}

// an array iterator lives on the GC heap (it is all most `yield*` / spread over an array-like keeps of its array): the
// object and its state block (a VALS block: the array, then the position word, which is never a tagged pointer)
TSN2_FN TsnV tsn2_arriter_new(TsnV arr) {
  TsnArrIt2 *it = (TsnArrIt2 *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * 2);
  it->arr = arr;
  TsnObj2 *o = (TsnObj2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnObj2) + sizeof(TsnV) * (tsn2_arriter_hc->cap + 1));
  o->hc = tsn2_arriter_hc; o->s[tsn2_arriter_hc->cap] = (TsnV)(uintptr_t)it;
  return tsn2_ov(o);
}
TSN2_GC_KIND(TSN2_K_ARRITER, tsn2_hidden_trace)

// yield*: GetIterator (sync generators: generator objects and arrays; async generators: async generator objects;
// other objects through Symbol.iterator (tsn2_iter_lib.h) / Symbol.asyncIterator (tsn2_iter.h))
TSN2_FN TsnV tsn2_deleg_iter_obj(TsnV v);
TSN2_FN TsnV tsn2_deleg_iter(TsnV v, int is_async) {
  if (is_async) {
    if (tsn2_iskind(v, TSN2_K_AGEN)) return v;
  } else {
    if (tsn2_iskind(v, TSN2_K_GEN)) return v;
    if (tsn2_isarr(v)) return tsn2_arriter_new(v);
  }
  if (is_async && tsn2_isobj(v)) { TsnV it = tsn2_deleg_iter_obj(v); if (it != TSN2_HOLE) return it; }
  if (tsn2_nullish(v) || tsn2_isnum(v) || v == TSN2_TRUE || v == TSN2_FALSE || (tsn2_isobj(v) && !tsn2_isfn(v))) {
    // no Symbol.iterator / Symbol.asyncIterator on these in the v2 runtime yet: only plain objects and primitives
    // without one can be told apart from user iterables without symbols
    if (!tsn2_isobj(v) || tsn2_o(v)->hc->proto == NULL) {
      tsn2_raise(TSN2_E_TYPE, is_async ? "yield* (intermediate value) is not iterable" : "yield* (intermediate value) is not iterable");
      return TSN2_UNDEF;
    }
  }
  if (!is_async && tsn2_isobj(v)) {  // a user iterable: its Symbol.iterator method (tsn2_iter_lib.h)
    TsnV rec = tsn2_iter_generic(v); if (tsn2_pend) return TSN2_UNDEF;
    return TSN2_IT(rec)->src;
  }
  tsn2_flush(); fputs("v2: yield* over this kind of iterable not supported yet\n", stderr); exit(70);
}
TSN2_FNS TsnV tsn2_deleg_step(TsnV it, double k, TsnV v) {
  int kind = (int)k;
  TsnV f = tsn2_getk(it, kind == 0 ? tsn2_k_next : kind == 1 ? tsn2_k_throw : tsn2_k_return); if (tsn2_pend) return TSN2_UNDEF;
  if (tsn2_nullish(f)) {
    if (kind == 2) return tsn2_iter_result(v, true);
    if (kind == 1) {
      // close the inner iterator, then TypeError (27.5.3.x yield* step 7.b.iii)
      TsnV r = tsn2_getc(it, "return"); if (tsn2_pend) return TSN2_UNDEF;
      if (tsn2_isfn(r)) { tsn2_call(r, it, 0, NULL); if (tsn2_pend) return TSN2_UNDEF; }
      tsn2_raise(TSN2_E_TYPE, "The iterator does not provide a 'throw' method"); return TSN2_UNDEF;
    }
  }
  if (!tsn2_isfn(f)) { tsn2_bad_cb(f); return TSN2_UNDEF; }
  TsnV r = tsn2_call(f, it, 1, &v); if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_isobj(r) && !tsn2_iskind(it, TSN2_K_AGEN)) {
    TsnBuf2 b = {0}; tsn2_bputs(&b, "Iterator result "); tsn2_val_text(&b, r); tsn2_bputs(&b, " is not an object"); tsn2_bput(&b, "", 1);
    tsn2_raise(TSN2_E_TYPE, b.p); free(b.p); return TSN2_UNDEF;
  }
  return r;
}

// The same in a sync generator. The result object of a generator's own method is only read there, at once (MIR yield_star): one
// object for all of them
TSN2_VAR TsnV tsn2_deleg_res;   // registered root
TSN2_FN TsnV tsn2_deleg_result(TsnV v, bool done) {
  if (!tsn2_deleg_res) { tsn2_deleg_res = tsn2_iter_result(v, done); tsn2_gc_root(&tsn2_deleg_res); }
  TsnObj2 *o = tsn2_o(tsn2_deleg_res);
  TsnV *s = tsn2_slot(o, 0);
  *s = v; tsn2_wb(s);
  *tsn2_slot(o, 1) = tsn2_bool(done);
  return tsn2_deleg_res;
}
// the inner generator's method through a prototype-chain cache per kind (tsn2_opt.h): the generator objects of one
// generator function share a class, and the method is %GeneratorPrototype%'s while no prototype on the way changed
TSN2_VAR TsnPIC2 *tsn2_deleg_pic[3];
TSN2_FNS TsnV tsn2_deleg_step_s(TsnV it, double k, TsnV v) {
  if (tsn2_iskind(it, TSN2_K_GEN)) {
    int kind = (int)k;
    TsnV f = tsn2p_getm_any(it, kind == 0 ? tsn2_k_next : kind == 1 ? tsn2_k_throw : tsn2_k_return, &tsn2_deleg_pic[kind]); if (tsn2_pend) return TSN2_UNDEF;
    if (tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == (kind == 0 ? tsn2_gen_next : kind == 1 ? tsn2_gen_throw : tsn2_gen_return)) return tsn2_gen_run(it, kind, v, tsn2_deleg_result);
  }
  return tsn2_deleg_step(it, k, v);
}

// Is %GeneratorPrototype%'s iteration protocol (next, throw, return, Symbol.iterator) still the built-in data
// properties? Cached against tsn2_proto_epoch + gp->hc; the slot pointers are checked directly on the fast path so
// an in-place overwrite `gp.next = f` (which leaves gp->hc and tsn2_proto_epoch unchanged) is caught immediately.
typedef struct {
  TsnHC2 *phc;
  uint64_t pep;
  TsnV *pslot[4];
} TsnGenPlain2;
TSN2_VAR TsnGenPlain2 tsn2_gen_pc;
TSN2_VAR TsnV tsn2_gen_pfn[4];
TSN2_FN TSN2_RCOLD bool tsn2_gen_proto_plain_slow(void) {
  TsnObj2 *gp = tsn2_gen_protos[0];
  tsn2_gen_pc.phc = NULL;
  if (!gp || !tsn2_gen_hc || tsn2_gen_hc->proto != gp || (gp->hc->oflags & TSN2_HC_DICT)) return false;
  TsnStr2 *ks[4] = { tsn2_k_next, tsn2_k_throw, tsn2_k_return, tsn2_k_symiter };
  for (int k = 0; k < 4; k++) {
    int j = tsn2_hc_find(gp->hc, ks[k]);
    if (j < 0 || (tsn2_hc_attr(gp->hc, (uint32_t)j) & TSN2_A_ACC)) return false;
    TsnV *s = tsn2_slot(gp, (uint32_t)j);
    if (*s != tsn2_gen_pfn[k]) return false;
    tsn2_gen_pc.pslot[k] = s;
  }
  tsn2_gen_pc.phc = gp->hc;
  tsn2_gen_pc.pep = tsn2_proto_epoch;
  return true;
}
static inline __attribute__((always_inline)) bool tsn2_gen_iter_plain(void) {
  TsnObj2 *gp = tsn2_gen_protos[0];
  if (__builtin_expect(gp && gp->hc == tsn2_gen_pc.phc && tsn2_proto_epoch == tsn2_gen_pc.pep, 1)
      && __builtin_expect(*tsn2_gen_pc.pslot[0] == tsn2_gen_pfn[0] && *tsn2_gen_pc.pslot[3] == tsn2_gen_pfn[3], 1))
    return true;
  return tsn2_gen_proto_plain_slow();
}
static inline __attribute__((always_inline)) bool tsn2_gen_proto_plain(void) {
  TsnObj2 *gp = tsn2_gen_protos[0];
  if (__builtin_expect(gp && gp->hc == tsn2_gen_pc.phc && tsn2_proto_epoch == tsn2_gen_pc.pep, 1)
      && __builtin_expect(*tsn2_gen_pc.pslot[0] == tsn2_gen_pfn[0] && *tsn2_gen_pc.pslot[1] == tsn2_gen_pfn[1]
                          && *tsn2_gen_pc.pslot[2] == tsn2_gen_pfn[2] && *tsn2_gen_pc.pslot[3] == tsn2_gen_pfn[3], 1))
    return true;
  return tsn2_gen_proto_plain_slow();
}
// IteratorClose on a TSN2_IT_GEN record: when the generator and %GeneratorPrototype% are still plain, run return(undefined)
// directly without looking up `return` or allocating {value, done}; false falls back to tsn2_iter_generic_close.
TSN2_FN bool tsn2_gen_close_fast(TsnV g) {
  if (__builtin_expect(tsn2_o(g)->hc != tsn2_gen_hc || !tsn2_gen_proto_plain(), 0)) return false;
  TsnGFrame2 *fr = (TsnGFrame2 *)(uintptr_t)tsn2_o(g)->s[2];
  if (fr->gstate == 2) { tsn2_raise(TSN2_E_TYPE, "Generator is already running"); return true; }
  if (fr->gstate == 0) { fr->gstate = 3; return true; }
  if (fr->gstate == 3) return true;
  fr->gstate = 2;
  (void)tsn2_gframe_run(fr, 2, TSN2_UNDEF);
  if (tsn2_pend) { fr->gstate = 3; return true; }
  fr->gstate = fr->why == 1 ? 1 : 3;
  return true;
}
// Prove a built-in data method without invoking an accessor. In particular,
// a custom @@iterator can select a different object to step and close.
TSN2_NATIVE(tsn2_return_this);  // tsn2_lib2.h
static inline TsnCode2 tsn2_iter_method(TsnV v, TsnStr2 *k) {
  TsnGetE2 *e = tsn2_getc_find(v, k);
  if (!e) return NULL;
  TsnV fn;
  if (e->what == TSN2_GC_OWN) fn = *tsn2_slot(tsn2_o(v), e->j);
  else if (e->what == TSN2_GC_PROTO) fn = *e->p;
  else return NULL;
  return tsn2_isfn(fn) ? ((TsnFn2 *)tsn2_o(fn))->code : NULL;
}
TSN2_FN TsnV tsn2_coll_fast_record(TsnV v) {
  TsnHC2 *h = tsn2_o(v)->hc;
  if (h->kind == TSN2_K_MAP || h->kind == TSN2_K_SET) {
    bool map = h->kind == TSN2_K_MAP;
    if (tsn2_grp_coll && tsn2_iter_method(v, tsn2_k_symiter) != (map ? tsn2_mapp_entries : tsn2_setp_values)) return TSN2_UNDEF;
    TsnObj2 *proto = map ? tsn2_colliter_proto : tsn2_setiter_proto;
    if (tsn2_iter_method(tsn2_ov(proto), tsn2_k_next) != tsn2_colliter_next) return TSN2_UNDEF;
    return tsn2_coll_iter((TsnColl2 *)tsn2_o(v), map ? 2 : 1);
  }
  if (h->kind == TSN2_K_COLLITER) {
    TsnCode2 select = tsn2_iter_method(v, tsn2_k_symiter);
    if ((select == tsn2_iter_self || select == tsn2_return_this) && tsn2_iter_method(v, tsn2_k_next) == tsn2_colliter_next)
      return v;
  }
  return TSN2_UNDEF;
}
// Only the intrinsic @@iterator can use the implicit array cursor.
// tsn2_iter_method does not run getters and rereads the data slot on each
// lookup. On a miss, GetIterator must run the full protocol exactly once.
TSN2_NATIVE(tsn2_arr_values);  // tsn2_lib2.h
static inline bool tsn2_array_iter_plain(TsnV v) {
  return tsn2_iter_method(v, tsn2_k_symiter) == tsn2_arr_values;
}
// A dense stack literal whose only observer is this iterator. Even in
// diagnostic modes that allow an unexpected prototype write, never give
// user code a reference into the frame. The method check runs no JS.
TSN2_FN TsnV tsn2_get_iterator_lit_at(TsnIter2 *it, TsnV v) {
  if (tsn2_array_iter_plain(v)) {
    TsnV r = tsn2_iter_init(it, v, TSN2_IT_ARRAY);
    it->stk = 1;
    return r;
  }
  TsnArr2 *a = (TsnArr2 *)tsn2_o(v);
  return tsn2_iter_generic_in(it, tsn2_arr_slice_new(a, 0, a->len));
}
TSN2_FN TsnV tsn2_get_iterator(TsnV v) {
  if (tsn2_isarr(v)) return tsn2_array_iter_plain(v) ? tsn2_iter_new(v, TSN2_IT_ARRAY) : tsn2_iter_generic(v);
  if (tsn2_isstr(v)) return tsn2_iter_new(v, TSN2_IT_STRING);
  if (tsn2_isobj(v)) {
    if (tsn2_o(v)->hc == tsn2_gen_hc && tsn2_gen_iter_plain()) return tsn2_iter_new(v, TSN2_IT_GEN);
    TsnV ci = tsn2_coll_fast_record(v);
    if (ci != TSN2_UNDEF) return tsn2_iter_new(ci, TSN2_IT_COLL);
    return tsn2_iter_generic(v);
  }
  tsn2_throw_type_r("%s is not iterable (cannot read property Symbol(Symbol.iterator))", tsn2_str_cstr(tsn2_s(tsn2_tostr(v))));
  return TSN2_UNDEF;
}
// Inline creation and stepping of a stack iterator together in one-file programs. For short
// arrays the calls would otherwise cost as much as visiting the elements. Keep generator
// resumption out of the expanded loop body and use the existing general step there.
#ifdef TSN2_MULTI
TSN2_HOT TsnV tsn2_get_iterator_at(TsnIter2 *it, TsnV v)
#else
TSN2_FN __attribute__((noinline)) TsnV tsn2_get_iterator_other(TsnIter2 *it, TsnV v)
#endif
{
  if (tsn2_isobj(v)) {
    TsnHC2 *h = tsn2_o(v)->hc;
    if (h == tsn2_gen_hc && tsn2_gen_iter_plain()) { TsnV r = tsn2_iter_init(it, v, TSN2_IT_GEN); it->stk = 1; return r; }
#ifdef TSN2_MULTI
    if ((h == tsn2_arr_root || h->kind == TSN2_K_ARRAY) && tsn2_array_iter_plain(v)) { TsnV r = tsn2_iter_init(it, v, TSN2_IT_ARRAY); it->stk = 1; return r; }
#endif
    TsnV ci = tsn2_coll_fast_record(v);
    if (ci != TSN2_UNDEF) { TsnV r = tsn2_iter_init(it, ci, TSN2_IT_COLL); it->stk = 1; return r; }
    return tsn2_iter_generic_in(it, v);
  }
  if (tsn2_isstr(v)) { TsnV r = tsn2_iter_init(it, v, TSN2_IT_STRING); it->stk = 1; return r; }
  return tsn2_get_iterator(v);
}
#ifndef TSN2_MULTI
static inline __attribute__((always_inline)) TsnV tsn2_get_iterator_at(TsnIter2 *it, TsnV v) {
  if (tsn2_isobj(v)) {
    TsnHC2 *h = tsn2_o(v)->hc;
    if ((h == tsn2_arr_root || h->kind == TSN2_K_ARRAY) && tsn2_array_iter_plain(v)) { TsnV r = tsn2_iter_init(it, v, TSN2_IT_ARRAY); it->stk = 1; return r; }
  }
  return tsn2_get_iterator_other(it, v);
}
#endif
static inline __attribute__((always_inline)) bool tsn2_iter_step_in(TsnV itv, bool inline_gen) {
  TsnIter2 *it = TSN2_IT(itv);
  if (__builtin_expect(!it->done, 1)) {
    uint8_t k = it->kind;
    if (inline_gen && k == TSN2_IT_GEN) {
      TsnGFrame2 *fr = (TsnGFrame2 *)(uintptr_t)tsn2_o(it->src)->s[2];
      if (__builtin_expect(fr->gstate >= 2, 0)) {
        if (fr->gstate == 2) tsn2_raise(TSN2_E_TYPE, "Generator is already running");
        it->done = 1; it->cur = TSN2_UNDEF; return false;
      }
      fr->gstate = 2;
      TsnV r = tsn2_gframe_run(fr, 0, TSN2_UNDEF);
      it = TSN2_IT(itv);
      if (!tsn2_pend && fr->why == 1) {
        fr->gstate = 1;
        it->cur = r;
        if (!it->stk && tsn2_isheapv(r)) tsn2_wb(&it->cur);
        return true;
      }
      fr->gstate = 3;
      it->done = 1; it->cur = TSN2_UNDEF;
      return false;
    }
    if (k == TSN2_IT_ARRAY) {
      TsnArr2 *a = (TsnArr2 *)tsn2_o(it->src);
      uint32_t i = it->i;
      if (i >= a->len) { it->done = 1; it->cur = TSN2_UNDEF; return false; }
      TsnV v = tsn2_arr_get(a, i);
      if (__builtin_expect(v == TSN2_HOLE, 0)) return tsn2_iter_step_any(itv);
      it->i = i + 1;
      it->cur = v;
      if (!it->stk && tsn2_isheapv(v)) tsn2_wb(&it->cur);
      return true;
    }
  }
  return tsn2_iter_step_any(itv);
}
TSN2_HOT bool tsn2_iter_step_c(TsnV itv) { return tsn2_iter_step_in(itv, true); }
#ifdef TSN2_MULTI
TSN2_HOT TsnV tsn2_iter_step(TsnV it) { return tsn2_bool(tsn2_iter_step_in(it, true)); }
#else
static inline __attribute__((always_inline)) TsnV tsn2_iter_step(TsnV it) { return tsn2_bool(tsn2_iter_step_in(it, false)); }
#endif

// ======================= promises (27.2) =======================
typedef struct TsnThen2 {
  TsnReact2 r;
  TsnV onf, onr;          // handlers (UNDEF: pass the value / reason through)
  TsnV derived;           // the promise of then() (UNDEF: none)
  TsnV cres, crej;        // TSN2_R_CAP only (the block ends before them otherwise): derived came from NewPromiseCapability(C)
                          // of a subclass, settled through these
} TsnThen2;
// the state of a promise, in the promise object after its one inline slot
typedef struct TsnProm2 { uint32_t state; bool handled; union { TsnV value; TsnReact2 *last; }; } TsnProm2;
// State 0 is pending (last reaction or NULL), 1 fulfilled (value), 2 rejected (reason). FORWARD is also pending.
// Its value holds the target of a sole built-in forwarding reaction registered with undefined async context.
enum { TSN2_PROM_FORWARD = 4 };
static inline bool tsn2_prom_pending(TsnProm2 *s) { return s->state == 0 || s->state == TSN2_PROM_FORWARD; }
typedef struct TsnPromObj2 { TsnHC2 *hc; TsnV s0; TsnProm2 st; } TsnPromObj2;

// The microtask queue: a ring of jobs outside the GC heap. (As a list of blocks, a dead job that had been promoted kept the
// next one alive through its link, that one the one after it: every job and all it referred to was promoted.) A job does not
// change while it waits, and what a collection marks is old from then on: a minor collection visits the jobs that came after
// the previous one (tsn2_mq_seen).
typedef struct TsnJob2 { uint32_t kind, st; TsnReact2 *r; TsnV a, b, c, actx; } TsnJob2;
TSN2_VAR TsnJob2 *tsn2_mq; TSN2_VAR uint64_t tsn2_mq_head, tsn2_mq_tail, tsn2_mq_seen; TSN2_VAR uint32_t tsn2_mq_cap;
TSN2_FN void tsn2_mq_resize(uint32_t cap) {
  TsnJob2 *q = (TsnJob2 *)malloc(sizeof(TsnJob2) * cap); if (!q) tsn2_oom();
  for (uint64_t i = tsn2_mq_head; i != tsn2_mq_tail; i++) q[i & (cap - 1)] = tsn2_mq[i & (tsn2_mq_cap - 1)];
  free(tsn2_mq); tsn2_mq = q; tsn2_mq_cap = cap;
}
enum { TSN2_J_REACT, TSN2_J_THENABLE, TSN2_J_CALL, TSN2_J_FORWARD };
TSN2_FN void tsn2_enqueue(uint32_t kind, uint32_t st, TsnReact2 *r, TsnV a, TsnV b, TsnV c, TsnV actx) {
  if (tsn2_mq_tail - tsn2_mq_head == tsn2_mq_cap) tsn2_mq_resize(tsn2_mq_cap ? tsn2_mq_cap * 2 : 64);
  tsn2_mq[tsn2_mq_tail++ & (tsn2_mq_cap - 1)] = (TsnJob2){ kind, st, r, a, b, c, actx };
}
TSN2_FN void tsn2_mq_trace(void) {
  for (uint64_t i = tsn2_gc.phase == 1 && tsn2_mq_seen > tsn2_mq_head ? tsn2_mq_seen : tsn2_mq_head; i != tsn2_mq_tail; i++) {
    TsnJob2 *j = &tsn2_mq[i & (tsn2_mq_cap - 1)];
    tsn2_visit_p((void **)(void *)&j->r); tsn2_visit_v(&j->a); tsn2_visit_v(&j->b); tsn2_visit_v(&j->c); tsn2_visit_v(&j->actx);
  }
  tsn2_mq_seen = tsn2_mq_tail;
}
#define TSN2_NEWC(T) ((T *)tsn2_alloc(TSN2_GK_CONS, sizeof(T)))
#define TSN2_NEWR(T) ((T *)tsn2_alloc(TSN2_GK_REFS, sizeof(T)))

TSN2_VAR TsnHC2 *tsn2_prom_hc; TSN2_VAR TsnObj2 *tsn2_prom_proto; TSN2_VAR TsnV tsn2_promise_ctor;
// promises rejected with no handler, in order (Node's pendingUnhandledRejections)
TSN2_VAR TsnV *tsn2_unhandled; TSN2_VAR uint32_t tsn2_nunh; TSN2_VAR uint32_t tsn2_unhcap;

static inline TsnProm2 *tsn2_prom(TsnV p) { return &((TsnPromObj2 *)tsn2_o(p))->st; }
TSN2_FN TsnV tsn2_prom_alloc(TsnHC2 *h) { TsnPromObj2 *o = (TsnPromObj2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnPromObj2)); o->hc = h; return tsn2_ov((TsnObj2 *)o); }
TSN2_FN TsnV tsn2_prom_new(void) { return tsn2_prom_alloc(tsn2_prom_hc); }
TSN2_FN void tsn2_prom_trace(void *p) {  // Nonzero selects a tagged value, including the target of a pending FORWARD.
  TsnPromObj2 *o = (TsnPromObj2 *)p; tsn2_visit_inline((TsnObj2 *)p, 1);
  if (o->st.state) tsn2_visit_v(&o->st.value); else tsn2_visit_p((void **)(void *)&o->st.last);
}
TSN2_GC_KIND(TSN2_K_PROMISE, tsn2_prom_trace)

static inline void tsn2_trigger(TsnReact2 *r, int st, TsnV v) { tsn2_enqueue(TSN2_J_REACT, (uint32_t)st, r, v, TSN2_UNDEF, TSN2_UNDEF, r->actx); }
static inline void tsn2_prom_store(TsnProm2 *s, int st, TsnV v) {
  s->state = (uint32_t)st; s->value = v;
  if (!tsn2_isnum(v) && v != TSN2_UNDEF) tsn2_wb(&s->value);
}
TSN2_FN __attribute__((noinline)) void tsn2_settle_forward(TsnProm2 *s, int st, TsnV v) {
  // Registration marked the source handled. Queue its sole target before overwriting the slot.
  tsn2_enqueue(TSN2_J_FORWARD, st, NULL, s->value, v, TSN2_UNDEF, TSN2_UNDEF);
  tsn2_prom_store(s, st, v);
}
TSN2_FN void tsn2_settle(TsnV p, int st, TsnV v) {
  TsnProm2 *s = tsn2_prom(p);
  if (s->state) {
    if (s->state == TSN2_PROM_FORWARD) tsn2_settle_forward(s, st, v);
    return;
  }
  TsnReact2 *last = s->last, *r;
  tsn2_prom_store(s, st, v);
  if (st == 2 && !s->handled) {
    if (tsn2_nunh == tsn2_unhcap) { tsn2_unhcap = tsn2_unhcap ? tsn2_unhcap * 2 : 8; tsn2_unhandled = realloc(tsn2_unhandled, sizeof(TsnV) * tsn2_unhcap); }
    tsn2_unhandled[tsn2_nunh++] = p;
  }
  if (!last) return;
  r = last->next; last->next = NULL;
  while (r) { TsnReact2 *n = r->next; r->next = NULL; tsn2_trigger(r, st, v); r = n; }
}
static inline void tsn2_reject(TsnV p, TsnV e) { tsn2_settle(p, 2, e); }
TSN2_FN void tsn2_fulfill(TsnV p, TsnV v) { tsn2_settle(p, 1, v); }
// v is a promise without own properties (so not of a subclass) and Promise.prototype.constructor is %Promise%, a data
// property: its SpeciesConstructor is %Promise%, and finding that cannot be observed. (The slot is found again when the
// prototype's class changes: an unshared class changes in place and bumps tsn2_proto_epoch, the others never change.)
TSN2_VAR TsnHC2 *tsn2_prom_phc; TSN2_VAR uint64_t tsn2_prom_pep; TSN2_VAR int tsn2_prom_pc, tsn2_prom_pt;   // `constructor`, `then`: slots (-1: none, an accessor)
TSN2_FN int tsn2_prom_pslot(TsnStr2 *k) { int i = tsn2_hc_find(tsn2_prom_proto->hc, k); return i >= 0 && (tsn2_hc_attr(tsn2_prom_proto->hc, (uint32_t)i) & TSN2_A_ACC) ? -1 : i; }
TSN2_FN bool tsn2_prom_plain(TsnV v) {
  if (!tsn2_isobj(v) || tsn2_o(v)->hc != tsn2_prom_hc || tsn2_prom_hc->proto != tsn2_prom_proto) return false;
  if (tsn2_prom_proto->hc != tsn2_prom_phc || tsn2_prom_pep != tsn2_proto_epoch) {
    tsn2_prom_phc = tsn2_prom_proto->hc; tsn2_prom_pep = tsn2_proto_epoch;
    tsn2_prom_pc = tsn2_prom_pslot(tsn2_k_constructor); tsn2_prom_pt = tsn2_prom_pslot(tsn2_iname("then"));
  }
  return tsn2_prom_pc >= 0 && *tsn2_slot(tsn2_prom_proto, (uint32_t)tsn2_prom_pc) == tsn2_promise_ctor;
}
// the promise resolve functions' body (27.2.1.3.2 steps 7-16), without the already-resolved flag
TSN2_FN void tsn2_resolve(TsnV p, TsnV x) {
  if (!tsn2_prom_pending(tsn2_prom(p))) return;
  if (x == p) { tsn2_raise(TSN2_E_TYPE, "Chaining cycle detected for promise #<Promise>"); tsn2_reject(p, tsn2_catch()); return; }
  if (!tsn2_isobj(x)) { tsn2_fulfill(p, x); return; }
  TsnV then = tsn2_prom_plain(x) && tsn2_prom_pt >= 0 ? *tsn2_slot(tsn2_prom_proto, (uint32_t)tsn2_prom_pt) : tsn2_getc(x, "then");
  if (tsn2_pend) { tsn2_reject(p, tsn2_catch()); return; }
  if (!tsn2_isfn(then)) { tsn2_fulfill(p, x); return; }
  tsn2_enqueue(TSN2_J_THENABLE, 0, NULL, p, x, then, tsn2_actx);
}
TSN2_FN TsnReact2 *tsn2_then_new(uint32_t rkind, TsnV onf, TsnV onr, TsnV derived);
TSN2_FN void tsn2_perform_then(TsnV p, TsnReact2 *r) {
  TsnProm2 *s = tsn2_prom(p);
  r->actx = tsn2_actx;   // (an await's reaction is its frame, maybe old)
  if (tsn2_actx != TSN2_UNDEF) tsn2_wb(&r->actx);
  if (s->state == 0) {
    if (s->last) { TSN2_ST(r->next, s->last->next); TSN2_ST(s->last->next, r); } else r->next = r;
    TSN2_ST(s->last, r);
  }
  else if (s->state == TSN2_PROM_FORWARD) {
    // Restore the original reaction ahead of r. Only first is fresh after allocation. r may be an old await frame.
    TsnReact2 *first = tsn2_then_new(TSN2_R_THEN, TSN2_UNDEF, TSN2_UNDEF, s->value);
    first->actx = TSN2_UNDEF; first->next = r;
    TSN2_ST(r->next, first);
    s = tsn2_prom(p); s->state = 0; TSN2_ST(s->last, r);
  }
  else {
    if (s->state == 2 && !s->handled) {  // handled after rejection: no longer reported
      for (uint32_t i = 0; i < tsn2_nunh; i++) if (tsn2_unhandled[i] == p) { memmove(tsn2_unhandled + i, tsn2_unhandled + i + 1, sizeof(TsnV) * (tsn2_nunh - i - 1)); tsn2_nunh--; break; }
    }
    tsn2_trigger(r, s->state, s->value);
  }
  s->handled = true;
}
TSN2_FN TsnReact2 *tsn2_then_new(uint32_t rkind, TsnV onf, TsnV onr, TsnV derived) {
  TsnThen2 *t = (TsnThen2 *)tsn2_alloc(TSN2_GK_REFS, rkind == TSN2_R_CAP ? sizeof(TsnThen2) : offsetof(TsnThen2, cres));
  t->r.rkind = rkind; t->onf = tsn2_isfn(onf) ? onf : TSN2_UNDEF; t->onr = tsn2_isfn(onr) ? onr : TSN2_UNDEF; t->derived = derived;
  return &t->r;
}
TSN2_FN TsnV tsn2_then(TsnV p, TsnV onf, TsnV onr) {
  TsnV d = tsn2_prom_new();
  tsn2_perform_then(p, tsn2_then_new(TSN2_R_THEN, onf, onr, d));
  return d;
}
// PromiseResolve(%Promise%, v)
TSN2_FN TsnV tsn2_promise_resolve(TsnV v) {
  if (tsn2_prom_plain(v)) return v;
  if (tsn2_iskind(v, TSN2_K_PROMISE)) {
    TsnV c = tsn2_getc(v, "constructor"); if (tsn2_pend) return TSN2_UNDEF;
    if (c == tsn2_promise_ctor) return v;
  }
  TsnV p = tsn2_prom_new(); tsn2_resolve(p, v); return p;
}

// resolving functions: resolve's env[0] = the promise, env[1] = already resolved (of both); reject's env[0] = resolve
static inline bool tsn2_resfn_done(TsnFn2 *res) { bool d = res->env[1] == TSN2_TRUE; res->env[1] = TSN2_TRUE; return d; }
TSN2_FN TsnV tsn2_resfn_resolve(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)t; if (!tsn2_resfn_done(f)) tsn2_resolve(f->env[0], argc ? argv[0] : TSN2_UNDEF);
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_resfn_reject(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)t; TsnFn2 *res = (TsnFn2 *)tsn2_o(f->env[0]);
  if (!tsn2_resfn_done(res)) tsn2_reject(res->env[0], argc ? argv[0] : TSN2_UNDEF);
  return TSN2_UNDEF;
}
TSN2_FN void tsn2_resolving_fns(TsnV p, TsnV *res, TsnV *rej) {
  TsnV env[2] = { p, TSN2_FALSE };
  *res = tsn2_closure(tsn2_resfn_resolve, "", 2, (TsnV *const *)env);
  *rej = tsn2_closure(tsn2_resfn_reject, "", 1, (TsnV *const *)res);
}

// ======================= async functions (27.7) and async generators (27.6) =======================
// Shared completion of non-suspending async calls (emit_c_exc.rs, Machine::entry).
TSN2_FN __attribute__((noinline)) TsnV tsn2_async_finish(TsnV p, TsnV r) {
  if (tsn2_pend) tsn2_reject(p, tsn2_catch()); else tsn2_resolve(p, r);
  return p;
}
TSN2_FN void tsn2_await(TsnGFrame2 *fr, int frkind, TsnV v);
TSN2_FN void tsn2_agen_step(TsnGFrame2 *fr, int kind, TsnV v);
TSN2_FN void tsn2_async_step(TsnGFrame2 *fr, int kind, TsnV v) {
  TsnV r = tsn2_gframe_run(fr, kind, v);
  if (tsn2_pend) {
    TsnAFrame2 *af = TSN2_AF(fr);
    TsnV p = af->promise;
    TSN2_HDR(af)->kind = TSN2_GK_RAW;   // completed frame: never resumed again, stop pinning its raw env/slot pointers
    tsn2_reject(p, tsn2_catch());
    return;
  }
  if (fr->why == 2) { tsn2_await(fr, 0, r); return; }
  TsnAFrame2 *af = TSN2_AF(fr);
  TsnV p = af->promise;
  TSN2_HDR(af)->kind = TSN2_GK_RAW;     // completed frame: never resumed again, stop pinning its raw env/slot pointers
  tsn2_resolve(p, r);
}
TSN2_FN void tsn2_await(TsnGFrame2 *fr, int frkind, TsnV v) {
  // PromiseResolve(%Promise%, primitive) creates an immediately fulfilled promise
  // with no observable constructor or then lookup. Keep its one asynchronous turn.
  if (!tsn2_isobj(v)) {
    TsnReact2 *r = &TSN2_AF(fr)->r;
    r->rkind = frkind ? TSN2_R_AGEN : TSN2_R_ASYNC;
    r->actx = TSN2_UNDEF;   // the job itself carries this turn's async context
    tsn2_enqueue(TSN2_J_REACT, 1, r, v, TSN2_UNDEF, TSN2_UNDEF, tsn2_actx);
    return;
  }
  TsnV p = tsn2_promise_resolve(v);
  if (tsn2_pend) {  // getting `constructor` threw: the await throws
    TsnV e = tsn2_catch();
    if (frkind) tsn2_agen_step(fr, 1, e); else tsn2_async_step(fr, 1, e);
    return;
  }
  TSN2_AF(fr)->r.rkind = frkind ? TSN2_R_AGEN : TSN2_R_ASYNC;
  tsn2_perform_then(p, &TSN2_AF(fr)->r);
}
TSN2_FN TsnV tsn2_async_start(TsnGFrame2 *fr) {
  TsnAFrame2 *af = TSN2_AF(fr);
  TsnV p = tsn2_prom_new();
  TSN2_ST(af->promise, p);
  tsn2_async_step(fr, 0, TSN2_UNDEF);
  return p;
}

typedef struct TsnAReq2 { int kind; TsnV value; TsnV promise; struct TsnAReq2 *next; } TsnAReq2;
TSN2_FN TsnV tsn2_agen_start(TsnGFrame2 *fr) { return tsn2_ov(tsn2_hidden_alloc(tsn2_agen_hc, TSN2_AF(fr))); }
TSN2_FN void tsn2_agen_resume_next(TsnGFrame2 *fr);
// AsyncGeneratorCompleteStep: settle the first request's promise
TSN2_FN void tsn2_agen_complete(TsnGFrame2 *fr, bool is_throw, TsnV v, bool done) {
  TsnAFrame2 *af = TSN2_AF(fr);
  TsnAReq2 *q = af->queue; TSN2_ST(af->queue, q->next); if (!af->queue) af->qlast = NULL;
  q->next = NULL;   // (an old dead request does not keep the ones after it)
  if (is_throw) tsn2_reject(q->promise, v); else tsn2_fulfill(q->promise, tsn2_iter_result(v, done));
}
// return() on a completed / not-started async generator: await the value, then settle (AsyncGeneratorAwaitReturn)
TSN2_FN TsnV tsn2_agen_ret_f(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)t; TsnGFrame2 *fr = &((TsnAFrame2 *)(uintptr_t)f->env[0])->g;
  fr->gstate = 3; tsn2_agen_complete(fr, false, argc ? argv[0] : TSN2_UNDEF, true); tsn2_agen_resume_next(fr); return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_agen_ret_r(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)t; TsnGFrame2 *fr = &((TsnAFrame2 *)(uintptr_t)f->env[0])->g;
  fr->gstate = 3; tsn2_agen_complete(fr, true, argc ? argv[0] : TSN2_UNDEF, true); tsn2_agen_resume_next(fr); return TSN2_UNDEF;
}
// AsyncGeneratorResumeNext / DrainQueue: serve requests while the generator is not running
TSN2_FN void tsn2_agen_resume_next(TsnGFrame2 *fr) {
  for (;;) {
    if (fr->gstate == 2 || fr->gstate == 4 || !TSN2_AF(fr)->queue) return;
    TsnAReq2 *q = TSN2_AF(fr)->queue;
    if (q->kind != 0 && fr->gstate == 0) fr->gstate = 3;
    if (fr->gstate == 3) {
      if (q->kind == 2) {
        fr->gstate = 4;
        TsnV p = tsn2_promise_resolve(q->value);
        if (tsn2_pend) { fr->gstate = 3; tsn2_agen_complete(fr, true, tsn2_catch(), true); continue; }
        TsnV env[1] = { (TsnV)(uintptr_t)TSN2_AF(fr) };
        tsn2_then(p, tsn2_closure(tsn2_agen_ret_f, "", 1, (TsnV *const *)env), tsn2_closure(tsn2_agen_ret_r, "", 1, (TsnV *const *)env));
        return;
      }
      if (q->kind == 1) tsn2_agen_complete(fr, true, q->value, true);
      else tsn2_agen_complete(fr, false, TSN2_UNDEF, true);
      continue;
    }
    tsn2_agen_step(fr, q->kind, q->value);
    return;
  }
}
TSN2_FN void tsn2_agen_step(TsnGFrame2 *fr, int kind, TsnV v) {
  fr->gstate = 2;
  TsnV r = tsn2_gframe_run(fr, kind, v);
  if (tsn2_pend) { fr->gstate = 3; tsn2_agen_complete(fr, true, tsn2_catch(), true); tsn2_agen_resume_next(fr); return; }
  if (fr->why == 2) { tsn2_await(fr, 1, r); return; }  // stays executing while awaiting
  if (fr->why == 1) {
    fr->gstate = 1; tsn2_agen_complete(fr, false, r, false);
    // a queued request resumes it without suspending (27.6.3.8 step 9)
    tsn2_agen_resume_next(fr);
    return;
  }
  fr->gstate = 3; tsn2_agen_complete(fr, false, r, true); tsn2_agen_resume_next(fr);
}
TSN2_FN TsnV tsn2_agen_enqueue(TsnV g, int kind, TsnV v, const char *method) {
  TsnV p = tsn2_prom_new();
  if (!tsn2_iskind(g, TSN2_K_AGEN)) {
    char m[128]; snprintf(m, sizeof m, "%s method called on incompatible receiver", method);
    tsn2_raise(TSN2_E_TYPE, m); tsn2_reject(p, tsn2_catch()); return p;
  }
  TsnAFrame2 *af = (TsnAFrame2 *)tsn2_hidden(tsn2_o(g));
  TsnAReq2 *q = TSN2_NEWC(TsnAReq2); q->kind = kind; q->value = v; q->promise = p;
  if (af->qlast) TSN2_ST(af->qlast->next, q); else TSN2_ST(af->queue, q); TSN2_ST(af->qlast, q);
  tsn2_agen_resume_next(&af->g);
  return p;
}
TSN2_FN TsnV tsn2_agen_next(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; return tsn2_agen_enqueue(t, 0, argc ? argv[0] : TSN2_UNDEF, "AsyncGenerator.prototype.next"); }
TSN2_FN TsnV tsn2_agen_throw(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; return tsn2_agen_enqueue(t, 1, argc ? argv[0] : TSN2_UNDEF, "AsyncGenerator.prototype.throw"); }
TSN2_FN TsnV tsn2_agen_return(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; return tsn2_agen_enqueue(t, 2, argc ? argv[0] : TSN2_UNDEF, "AsyncGenerator.prototype.return"); }

// Promise.all on plain promises can install its element reaction directly. This still
// runs in a distinct microtask, in the same async context as an ordinary then().
typedef struct { TsnV result, values; uint32_t remaining; } TsnAll2;
typedef struct { TsnReact2 r; TsnAll2 *all; TsnV reject; uint32_t index; } TsnAllReact2;

// ======================= jobs =======================
TSN2_FN TsnV tsn2_p_then(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv);
TSN2_FN void tsn2_run_job(TsnJob2 *j) {
  if (j->kind != TSN2_J_REACT) {
    if (j->kind == TSN2_J_CALL) { tsn2_call(j->a, TSN2_UNDEF, 0, NULL); return; }
    if (j->kind == TSN2_J_FORWARD) {  // Resolve target a in its own job so a then getter on result b runs again.
      if (j->st == 1) tsn2_resolve(j->a, j->b); else tsn2_reject(j->a, j->b);
      return;
    }
    // NewPromiseResolveThenableJob
    // the thenable is a promise and its then the built-in one: its reaction settles the promise itself (as in V8; the
    // resolving functions and then()'s own promise cannot be observed)
    if (((TsnFn2 *)tsn2_o(j->c))->code == tsn2_p_then && tsn2_prom_plain(j->b)) {
      TsnProm2 *s = tsn2_prom(j->b);  // The pending slot stores only the target. A queued job can carry a context too.
      if (s->state == 0 && !s->last && tsn2_actx == TSN2_UNDEF) {
        s->handled = true; s->state = TSN2_PROM_FORWARD; TSN2_ST(s->value, j->a);
        return;
      }
      if (s->state == 1) {
        s->handled = true;
        tsn2_enqueue(TSN2_J_FORWARD, 1, NULL, j->a, s->value, TSN2_UNDEF, tsn2_actx);
        return;
      }  // Rejected sources need perform_then to clear pending reports.
      tsn2_perform_then(j->b, tsn2_then_new(TSN2_R_THEN, TSN2_UNDEF, TSN2_UNDEF, j->a)); return;
    }
    TsnV res, rej; tsn2_resolving_fns(j->a, &res, &rej);
    TsnV args[2] = { res, rej };
    tsn2_call(j->c, j->b, 2, args);
    if (tsn2_pend) { TsnV e = tsn2_catch(); tsn2_call(rej, TSN2_UNDEF, 1, &e); }
    return;
  }
  if (j->r->rkind >= TSN2_R_ASYNC) {  // an await resumes
    TsnGFrame2 *fr = &((TsnAFrame2 *)(void *)j->r)->g;
    if (j->r->rkind == TSN2_R_AGEN) tsn2_agen_step(fr, j->st == 1 ? 0 : 1, j->a); else tsn2_async_step(fr, j->st == 1 ? 0 : 1, j->a);
    return;
  }
  if (j->r->rkind == TSN2_R_ALL) {
    TsnAllReact2 *r = (TsnAllReact2 *)j->r;
    if (j->st != 1) {
      tsn2_call(r->reject, TSN2_UNDEF, 1, &j->a);
    } else {
      TsnAll2 *st = r->all;
      tsn2_arr_put((TsnArr2 *)tsn2_o(st->values), r->index, j->a);
      if (--st->remaining == 0) tsn2_resolve(st->result, st->values);
    }
    return;
  }
  TsnThen2 *r = (TsnThen2 *)j->r;
  TsnV h = j->st == 1 ? r->onf : r->onr;
  if (r->r.rkind == TSN2_R_CAP) {   // PromiseReactionJob with a capability of a Promise subclass (27.2.2.1 steps 1.e-1.h)
    TsnV v = h == TSN2_UNDEF ? j->a : tsn2_call(h, TSN2_UNDEF, 1, &j->a);
    bool ok = h == TSN2_UNDEF ? j->st == 1 : !tsn2_pend;
    if (!ok && tsn2_pend) v = tsn2_catch();
    tsn2_call(ok ? r->cres : r->crej, TSN2_UNDEF, 1, &v);
    return;
  }
  if (h == TSN2_UNDEF) {
    if (r->derived != TSN2_UNDEF) { if (j->st == 1) tsn2_resolve(r->derived, j->a); else tsn2_reject(r->derived, j->a); }
    return;
  }
  TsnV v = tsn2_call(h, TSN2_UNDEF, 1, &j->a);
  if (r->derived == TSN2_UNDEF) { if (tsn2_pend) tsn2_catch(); return; }
  if (tsn2_pend) tsn2_reject(r->derived, tsn2_catch()); else tsn2_resolve(r->derived, v);
}
TSN2_FN void tsn2_uncaught(void);
// a job that let an exception escape (queueMicrotask / nextTick / timer callbacks): Node's uncaught exception
static inline void tsn2_job_done(void) { if (tsn2_pend) tsn2_uncaught(); }
#ifdef TSN2_EMBED
// An embedded turn yields before removing the next job. A self-enqueuing
// microtask or nextTick can therefore return control to the host.
TSN2_VAR unsigned tsn2_embed_budget;
TSN2_VAR bool tsn2_embed_resume_mq;
static inline bool tsn2_embed_yield(void) { return tsn2_pend || !tsn2_embed_budget; }
#endif
TSN2_FN void tsn2_run_microtasks(void) {
  while (tsn2_mq_head != tsn2_mq_tail) {
#ifdef TSN2_EMBED
    if (tsn2_embed_yield()) { tsn2_embed_resume_mq = true; return; }
    tsn2_embed_budget--;
#endif
    TsnJob2 j = tsn2_mq[tsn2_mq_head++ & (tsn2_mq_cap - 1)];
    tsn2_actx = j.actx;
    tsn2_run_job(&j);
    tsn2_actx = TSN2_UNDEF;
    tsn2_job_done();
  }
  if (tsn2_mq_cap > 4096) { free(tsn2_mq); tsn2_mq = NULL; tsn2_mq_cap = 0; }
}

// ---- process.nextTick ----
typedef struct TsnTickEnt2 { TsnV fn, a[3], actx; TsnV *argv; int argc; } TsnTickEnt2;
TSN2_VAR TsnTickEnt2 *tsn2_tq;
TSN2_VAR uint64_t tsn2_tq_head;
TSN2_VAR uint64_t tsn2_tq_tail;
TSN2_VAR uint64_t tsn2_tq_seen;
TSN2_VAR uint32_t tsn2_tq_cap;
TSN2_VAR bool tsn2_tq_traced;
TSN2_FN void tsn2_tq_trace(void *d) {
  (void)d;
  for (uint64_t i = tsn2_gc.phase == 1 && tsn2_tq_seen > tsn2_tq_head ? tsn2_tq_seen : tsn2_tq_head; i != tsn2_tq_tail; i++) {
    TsnTickEnt2 *e = &tsn2_tq[i & (tsn2_tq_cap - 1)];
    tsn2_visit_v(&e->fn); tsn2_visit_v(&e->actx);
    if (e->argc <= 3) {
      for (int k = 0; k < e->argc; k++) tsn2_visit_v(&e->a[k]);
    } else {
      for (int k = 0; k < e->argc; k++) tsn2_visit_v(&e->argv[k]);
    }
  }
  tsn2_tq_seen = tsn2_tq_tail;
}
TSN2_FN void tsn2_tq_resize(uint32_t cap) {
  if (!tsn2_tq_traced) { tsn2_tq_traced = true; tsn2_gc_tracer(tsn2_tq_trace, NULL); }
  TsnTickEnt2 *q = (TsnTickEnt2 *)malloc(sizeof(TsnTickEnt2) * cap); if (!q) tsn2_oom();
  for (uint64_t i = tsn2_tq_head; i != tsn2_tq_tail; i++) q[i & (cap - 1)] = tsn2_tq[i & (tsn2_tq_cap - 1)];
  free(tsn2_tq); tsn2_tq = q; tsn2_tq_cap = cap;
}
TSN2_FN void tsn2_unhandled_report(TsnV reason);
// Node's processPromiseRejections: the first still-unhandled rejection is an uncaught exception
TSN2_FN bool tsn2_process_rejections(void) {
  while (tsn2_nunh) {
    TsnV p = tsn2_unhandled[0];
    memmove(tsn2_unhandled, tsn2_unhandled + 1, sizeof(TsnV) * (tsn2_nunh - 1)); tsn2_nunh--;
    if (tsn2_prom(p)->handled) continue;
#ifdef TSN2_EMBED
    tsn2_rethrow(tsn2_prom(p)->value);
    return false;
#endif
    // process 'unhandledRejection' / 'uncaughtException' listeners (tsn2_uncaught_hook, origin 1)
    if (tsn2_uncaught_hook && tsn2_uncaught_hook(tsn2_prom(p)->value, p, 1)) { if (tsn2_pend) tsn2_uncaught_exit(7); continue; }
    tsn2_unhandled_report(tsn2_prom(p)->value);
  }
  return false;
}
#if defined(__GNUC__) && !defined(__clang__)
#define TSN2_AS_O2 __attribute__((optimize("O2")))
#else
#define TSN2_AS_O2
#endif
// processTicksAndRejections (lib/internal/process/task_queues.js)
TSN2_FN TSN2_AS_O2 void tsn2_ticks_and_rejections(void) {
  do {
    while (tsn2_tq_head != tsn2_tq_tail) {
#ifdef TSN2_EMBED
      if (tsn2_embed_yield()) return;
      tsn2_embed_budget--;
#endif
      TsnTickEnt2 cur = tsn2_tq[tsn2_tq_head++ & (tsn2_tq_cap - 1)];
      tsn2_actx = cur.actx;
      if (cur.argc <= 3) {
        tsn2_call(cur.fn, TSN2_UNDEF, cur.argc, cur.a);
      } else {
        TSN2_TMP_ROOTS(cur.argv, (size_t)cur.argc);
        tsn2_call(cur.fn, TSN2_UNDEF, cur.argc, cur.argv);
        free(cur.argv);
      }
      tsn2_actx = TSN2_UNDEF;
      tsn2_job_done();
    }
#ifdef TSN2_EMBED
    if (tsn2_embed_yield()) return;
#endif
    tsn2_run_microtasks();
#ifdef TSN2_EMBED
    if (tsn2_embed_yield()) return;
#endif
  } while (tsn2_tq_head != tsn2_tq_tail || tsn2_process_rejections());
  tsn2_gc_turn();   // (a macrotask and its microtasks are done: a nursery that filled up meanwhile is collected now)
}
TSN2_FN void tsn2_check_fn(TsnV f) {
  if (tsn2_isfn(f)) return;
  TsnBuf2 b = {0}; tsn2_bputs(&b, "The \"callback\" argument must be of type function. Received ");
  if (tsn2_isnum(f)) { tsn2_bputs(&b, "type number ("); tsn2_bstr(&b, tsn2_s(tsn2_tostr(f))); tsn2_bputs(&b, ")"); }
  else if (tsn2_isstr(f)) { tsn2_bputs(&b, "type string ("); tsn2_inspect_buf(&b, f, false); tsn2_bputs(&b, ")"); }
  else if (f == TSN2_UNDEF) tsn2_bputs(&b, "undefined");
  else if (f == TSN2_NULL) tsn2_bputs(&b, "null");
  else if (f == TSN2_TRUE || f == TSN2_FALSE) tsn2_bputs(&b, f == TSN2_TRUE ? "type boolean (true)" : "type boolean (false)");
  else tsn2_bputs(&b, "an instance of Object");
  tsn2_bput(&b, "", 1);
  tsn2_raise(TSN2_E_TYPE, b.p); free(b.p);
  // Node's ERR_INVALID_ARG_TYPE carries a code
  tsn2_put(tsn2_o(tsn2_exc_val), "code", tsn2_cstr("ERR_INVALID_ARG_TYPE"));
}
static inline TsnTickEnt2 *tsn2_tq_push_slot(void) {
  if (__builtin_expect(tsn2_tq_tail - tsn2_tq_head == tsn2_tq_cap, 0)) tsn2_tq_resize(tsn2_tq_cap ? tsn2_tq_cap * 2 : 64);
  return &tsn2_tq[tsn2_tq_tail++ & (tsn2_tq_cap - 1)];
}
TSN2_FN TSN2_AS_O2 TsnV __tsn2_next_tick0(TsnV fn) {
  tsn2_check_fn(fn); if (tsn2_pend) return TSN2_UNDEF;
  TsnTickEnt2 *e = tsn2_tq_push_slot();
  e->fn = fn; e->argc = 0; e->argv = NULL; e->actx = tsn2_actx;
  return TSN2_UNDEF;
}
TSN2_FN TSN2_AS_O2 TsnV __tsn2_next_tick1(TsnV fn, TsnV a0) {
  tsn2_check_fn(fn); if (tsn2_pend) return TSN2_UNDEF;
  TsnTickEnt2 *e = tsn2_tq_push_slot();
  e->fn = fn; e->a[0] = a0; e->argc = 1; e->argv = NULL; e->actx = tsn2_actx;
  return TSN2_UNDEF;
}
TSN2_FN TSN2_AS_O2 TsnV __tsn2_next_tick2(TsnV fn, TsnV a0, TsnV a1) {
  tsn2_check_fn(fn); if (tsn2_pend) return TSN2_UNDEF;
  TsnTickEnt2 *e = tsn2_tq_push_slot();
  e->fn = fn; e->a[0] = a0; e->a[1] = a1; e->argc = 2; e->argv = NULL; e->actx = tsn2_actx;
  return TSN2_UNDEF;
}
TSN2_FN TSN2_AS_O2 TsnV __tsn2_next_tick3(TsnV fn, TsnV a0, TsnV a1, TsnV a2) {
  tsn2_check_fn(fn); if (tsn2_pend) return TSN2_UNDEF;
  TsnTickEnt2 *e = tsn2_tq_push_slot();
  e->fn = fn; e->a[0] = a0; e->a[1] = a1; e->a[2] = a2; e->argc = 3; e->argv = NULL; e->actx = tsn2_actx;
  return TSN2_UNDEF;
}
TSN2_FN TSN2_AS_O2 TsnV tsn2_next_tick(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; (void)t;
  TsnV fn = argc ? argv[0] : TSN2_UNDEF;
  tsn2_check_fn(fn); if (tsn2_pend) return TSN2_UNDEF;
  int n = argc > 1 ? argc - 1 : 0;
  TsnTickEnt2 *e = tsn2_tq_push_slot();
  e->fn = fn; e->argc = n; e->actx = tsn2_actx;
  if (n <= 3) {
    for (int i = 0; i < n; i++) e->a[i] = argv[i + 1];
    e->argv = NULL;
  } else {
    TsnV *av = (TsnV *)malloc(sizeof(TsnV) * (size_t)n); if (!av) tsn2_oom();
    memcpy(av, argv + 1, sizeof(TsnV) * (size_t)n);
    e->argv = av;
  }
  return TSN2_UNDEF;
}
// process.nextTick (lib/node/process.ts): the callback and the array of its arguments
TSN2_FN TSN2_AS_O2 TsnV __tsn2_next_tick(TsnV f, TsnV args) {
  TsnArr2 *a = tsn2_isarr(args) ? (TsnArr2 *)tsn2_o(args) : NULL;
  uint32_t n = a ? a->len : 0;
  if (n == 0) return __tsn2_next_tick0(f);
  if (n <= 3) {
    TsnV b[3];
    for (uint32_t i = 0; i < n; i++) { TsnV v = tsn2_arr_get(a, i); b[i] = v == TSN2_HOLE ? TSN2_UNDEF : v; }
    return n == 1 ? __tsn2_next_tick1(f, b[0]) : n == 2 ? __tsn2_next_tick2(f, b[0], b[1]) : __tsn2_next_tick3(f, b[0], b[1], b[2]);
  }
  TsnV *argv = (TsnV *)malloc(sizeof(TsnV) * (n + 1)); if (!argv) tsn2_oom();
  TSN2_TMP_ROOTS(argv, n + 1);
  argv[0] = f;
  for (uint32_t i = 0; i < n; i++) { TsnV v = tsn2_arr_get(a, i); argv[i + 1] = v == TSN2_HOLE ? TSN2_UNDEF : v; }
  tsn2_next_tick(NULL, TSN2_UNDEF, (int)n + 1, argv);
  free(argv);
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_queue_microtask(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; (void)t;
  TsnV fn = argc ? argv[0] : TSN2_UNDEF;
  tsn2_check_fn(fn); if (tsn2_pend) return TSN2_UNDEF;
  tsn2_enqueue(TSN2_J_CALL, 0, NULL, fn, TSN2_UNDEF, TSN2_UNDEF, tsn2_actx);
  return TSN2_UNDEF;
}

// ---- timers and immediates (lib/internal/timers.js on libuv's loop) ----
// (prev / next / list: its place in its timer list while active; listed: in tsn2_timers; cleared: for good)
typedef struct TsnTimer2 { TsnV fn; int argc; TsnV *argv; double due, ms, id; uint64_t seq; bool repeat, active, immediate, refed, listed, cleared; TsnV obj, actx; struct TsnTimer2 *prev, *next; struct TsnTList2 *list; } TsnTimer2;
TSN2_VAR double tsn2_timer_ids;  // Timeout handles' numeric ids ([Symbol.toPrimitive]; Node uses its async ids, not reproduced)
TSN2_VAR TsnTimer2 **tsn2_timers; TSN2_VAR uint32_t tsn2_ntimers; TSN2_VAR uint32_t tsn2_tcap; TSN2_VAR uint64_t tsn2_tseq;
TSN2_VAR TsnTimer2 **tsn2_imms; TSN2_VAR uint32_t tsn2_nimms; TSN2_VAR uint32_t tsn2_icap2;
TSN2_VAR double tsn2_loop_now;  // libuv's cached loop time (ms)
TSN2_FN double tsn2_clock_ms(void) { struct timespec ts; tsn2_clock_mono(&ts); return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6; }
TSN2_VAR TsnHC2 *tsn2_timeout_hc; TSN2_VAR TsnHC2 *tsn2_immediate_hc;
// Node's timer lists (lib/internal/timers.js): one list per duration, its timers in insertion order; the lists in a priority
// queue by (expiry, id). Times are whole milliseconds, as libuv's. A timer's start is the loop time when it is inserted;
// the loop time is read fresh there (Node's getLibuvNow updates it). processTimers(now) runs the list with the smallest
// expiry while it is due: each of its timers whose duration has passed since its start, in order, then sets the list's
// expiry from the first one that has not (a new id: it goes behind lists of the same expiry); an emptied list is deleted,
// also by clearTimeout of a ref'd timer. So timers of one duration run together, ahead of one of another duration that was due
// between them.
// The links between timers need no barrier: an active timer is in tsn2_timers (a root), an inactive one has no links.
typedef struct TsnTList2 { double ms, expiry; uint64_t id; TsnTimer2 *head, *tail; struct TsnTList2 *dead; } TsnTList2;
TSN2_VAR TsnTList2 **tsn2_tlists; TSN2_VAR uint32_t tsn2_ntlists, tsn2_tlcap; TSN2_VAR uint64_t tsn2_tlist_id;
TSN2_VAR TsnTList2 *tsn2_tlist_dead; TSN2_VAR uint32_t tsn2_tlist_depth;   // deleted while the timers phase may hold them: freed after it
TSN2_FN double tsn2_now_fresh(void) { tsn2_loop_now = floor(tsn2_clock_ms()); return tsn2_loop_now; }
TSN2_FN void tsn2_tlist_del(TsnTList2 *l) {
  for (uint32_t i = 0; i < tsn2_ntlists; i++)
    if (tsn2_tlists[i] == l) { tsn2_tlists[i] = tsn2_tlists[--tsn2_ntlists]; l->dead = tsn2_tlist_dead; tsn2_tlist_dead = l; break; }
  if (!tsn2_tlist_depth) while (tsn2_tlist_dead) { TsnTList2 *d = tsn2_tlist_dead; tsn2_tlist_dead = d->dead; free(d); }
}
TSN2_FN void tsn2_timer_unlink(TsnTimer2 *t) {
  TsnTList2 *l = t->list;
  if (!l) return;
  if (t->prev) t->prev->next = t->next; else l->head = t->next;
  if (t->next) t->next->prev = t->prev; else l->tail = t->prev;
  t->prev = t->next = NULL; t->list = NULL;
}
// Node's insert(timer, msecs, start): at the end of its duration's list
TSN2_FN void tsn2_timer_insert(TsnTimer2 *t, double start) {
  tsn2_timer_unlink(t);
  if (!t->listed) {
    if (tsn2_ntimers == tsn2_tcap) { tsn2_tcap = tsn2_tcap ? tsn2_tcap * 2 : 8; tsn2_timers = realloc(tsn2_timers, sizeof(void *) * tsn2_tcap); if (!tsn2_timers) tsn2_oom(); }
    tsn2_timers[tsn2_ntimers++] = t; t->listed = true;
  }
  t->due = start + t->ms; t->seq = tsn2_tseq++; t->active = true;
  TsnTList2 *l = NULL;
  for (uint32_t i = 0; i < tsn2_ntlists && !l; i++) if (tsn2_tlists[i]->ms == t->ms) l = tsn2_tlists[i];
  if (!l) {
    if (tsn2_ntlists == tsn2_tlcap) { tsn2_tlcap = tsn2_tlcap ? tsn2_tlcap * 2 : 8; tsn2_tlists = (TsnTList2 **)realloc(tsn2_tlists, sizeof(void *) * tsn2_tlcap); if (!tsn2_tlists) tsn2_oom(); }
    l = (TsnTList2 *)calloc(1, sizeof *l); if (!l) tsn2_oom();
    l->ms = t->ms; l->expiry = t->due; l->id = tsn2_tlist_id++;
    tsn2_tlists[tsn2_ntlists++] = l;
  }
  t->list = l; t->prev = l->tail; t->next = NULL;
  if (l->tail) l->tail->next = t; else l->head = t;
  l->tail = t;
}
// clearTimeout (Node's unenroll)
TSN2_FN void tsn2_timer_stop(TsnTimer2 *t) {
  t->cleared = true;   // (an interval cleared in its own callback is not re-inserted; refresh() does nothing any more)
  if (!t->active) return;
  t->active = false;
  TsnTList2 *l = t->list;
  tsn2_timer_unlink(t);
  if (l && !l->head && t->refed) tsn2_tlist_del(l);
}
TSN2_FN TsnV tsn2_add_timer(int argc, const TsnV *argv, bool repeat, bool immediate) {
  TsnV fn = argc ? argv[0] : TSN2_UNDEF;
  tsn2_check_fn(fn); if (tsn2_pend) return TSN2_UNDEF;
  int skip = immediate ? 1 : 2;
  TsnV *av = NULL;
  if (argc > skip) { av = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * (size_t)(argc - skip)); memcpy(av, argv + skip, sizeof(TsnV) * (size_t)(argc - skip)); }
  TsnTimer2 *t = TSN2_NEWC(TsnTimer2); t->fn = fn; t->repeat = repeat; t->active = true; t->immediate = immediate; t->seq = tsn2_tseq++; t->refed = true; t->id = ++tsn2_timer_ids; t->actx = tsn2_actx;
  if (av) { t->argc = argc - skip; t->argv = av; }
  if (!immediate) {
    double ms = argc > 1 ? tsn2_tonum(argv[1]) : 1;
    if (!(ms >= 1 && ms <= 2147483647)) ms = 1;  // Node: outside 1..TIMEOUT_MAX → 1
    t->ms = trunc(ms);
  }
  TSN2_ST(t->obj, tsn2_ov(tsn2_hidden_alloc(immediate ? tsn2_immediate_hc : tsn2_timeout_hc, t)));
  if (immediate) {
    if (tsn2_nimms == tsn2_icap2) { tsn2_icap2 = tsn2_icap2 ? tsn2_icap2 * 2 : 8; tsn2_imms = realloc(tsn2_imms, sizeof(void *) * tsn2_icap2); }
    tsn2_imms[tsn2_nimms++] = t;
  } else {
    tsn2_timer_insert(t, tsn2_now_fresh());
  }
  return t->obj;
}
TSN2_FN TsnV tsn2_set_timeout(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)t; return tsn2_add_timer(argc, argv, false, false); }
TSN2_FN TsnV tsn2_set_interval(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)t; return tsn2_add_timer(argc, argv, true, false); }
TSN2_FN TsnV tsn2_set_immediate(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)t; return tsn2_add_timer(argc, argv, false, true); }
TSN2_FN TsnV tsn2_clear_timer(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; (void)t;
  if (argc && (tsn2_iskind(argv[0], TSN2_K_ARRITER + 1) || tsn2_iskind(argv[0], TSN2_K_ARRITER + 2))) tsn2_timer_stop((TsnTimer2 *)tsn2_hidden(tsn2_o(argv[0])));
  else if (argc && tsn2_isnum(argv[0])) {   // clearTimeout(+handle): a Timeout by its numeric id
    for (uint32_t i = 0; i < tsn2_ntimers; i++) if (tsn2_timers[i]->id == tsn2_d(argv[0])) tsn2_timer_stop(tsn2_timers[i]);
  }
  return TSN2_UNDEF;
}
// Timeout / Immediate handle methods (Node lib/internal/timers.js): ref / unref / hasRef, Timeout's refresh / close and
// [Symbol.toPrimitive]; an unref'd handle does not keep the loop alive
TSN2_FN TsnTimer2 *tsn2_this_timer(TsnV t, bool imm) {
  if (!tsn2_iskind(t, TSN2_K_ARRITER + (imm ? 2 : 1))) { tsn2_raise(TSN2_E_TYPE, "Illegal invocation"); return NULL; }
  return (TsnTimer2 *)tsn2_hidden(tsn2_o(t));
}
TSN2_FN TsnV tsn2_tm_ref(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv, bool imm, bool on) {
  (void)f; (void)argc; (void)argv; TsnTimer2 *x = tsn2_this_timer(t, imm); if (!x) return TSN2_UNDEF;
  x->refed = on; return t;
}
TSN2_FN TsnV tsn2_to_ref(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { return tsn2_tm_ref(f, t, argc, argv, false, true); }
TSN2_FN TsnV tsn2_to_unref(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { return tsn2_tm_ref(f, t, argc, argv, false, false); }
TSN2_FN TsnV tsn2_im_ref(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { return tsn2_tm_ref(f, t, argc, argv, true, true); }
TSN2_FN TsnV tsn2_im_unref(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { return tsn2_tm_ref(f, t, argc, argv, true, false); }
TSN2_FN TsnV tsn2_to_hasref(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)argc; (void)argv; TsnTimer2 *x = tsn2_this_timer(t, false); return x ? tsn2_bool(x->refed) : TSN2_UNDEF; }
TSN2_FN TsnV tsn2_im_hasref(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)argc; (void)argv; TsnTimer2 *x = tsn2_this_timer(t, true); return x ? tsn2_bool(x->refed) : TSN2_UNDEF; }
TSN2_FN TSN2_AS_O2 TsnV tsn2_to_refresh(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; (void)argc; (void)argv; TsnTimer2 *x = tsn2_this_timer(t, false); if (!x) return TSN2_UNDEF;
  // re-inserted at the end of its list from now (also a timer that already fired, never a cleared one)
  if (!x->cleared) tsn2_timer_insert(x, tsn2_in_poll ? tsn2_loop_now : tsn2_now_fresh());
  return t;
}
// Reusable internal unref timers (UnrefTimer on sockets): disarm without permanently clearing, and rearm with a new duration
TSN2_FN TSN2_AS_O2 TsnV __tsn2_timer_rearm(TsnV t, TsnV msv) {
  TsnTimer2 *x = tsn2_this_timer(t, false); if (!x || x->cleared) return TSN2_UNDEF;
  double ms = tsn2_tonum(msv);
  if (!(ms >= 1 && ms <= 2147483647)) ms = 1;
  x->ms = trunc(ms);
  tsn2_timer_insert(x, tsn2_in_poll ? tsn2_loop_now : tsn2_now_fresh());
  return t;
}
TSN2_FN TSN2_AS_O2 TsnV __tsn2_timer_disarm(TsnV t) {
  TsnTimer2 *x = tsn2_this_timer(t, false); if (!x || !x->active) return TSN2_UNDEF;
  x->active = false;
  TsnTList2 *l = x->list;
  tsn2_timer_unlink(x);
  if (l && !l->head && x->refed) tsn2_tlist_del(l);
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_to_close(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)argc; (void)argv; TsnTimer2 *x = tsn2_this_timer(t, false); if (!x) return TSN2_UNDEF; tsn2_timer_stop(x); return t; }
TSN2_FN TsnV tsn2_to_toprim(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)argc; (void)argv; TsnTimer2 *x = tsn2_this_timer(t, false); return x ? tsn2_num(x->id) : TSN2_UNDEF; }
TSN2_FN TsnV tsn2_timer_ctor_fn(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)t; (void)argc; (void)argv; tsn2_raise(TSN2_E_TYPE, "Illegal constructor"); return TSN2_UNDEF; }
TSN2_FN bool tsn2_timers_alive(void) {
  for (uint32_t i = 0; i < tsn2_ntimers; i++) if (tsn2_timers[i]->active && tsn2_timers[i]->refed) return true;
  for (uint32_t i = 0; i < tsn2_nimms; i++) if (tsn2_imms[i]->active && tsn2_imms[i]->refed) return true;
  return false;
}
// the timers phase: Node's processTimers(now) / listOnTimeout (see tsn2_timer_insert); ticks and microtasks after each
// callback
TSN2_FN TSN2_AS_O2 bool tsn2_run_timers(void) {
  if (!tsn2_ntlists) return false;
  bool ran = false;
  double now = tsn2_now_fresh();
  tsn2_tlist_depth++;
  for (;;) {
    TsnTList2 *l = NULL;
    for (uint32_t i = 0; i < tsn2_ntlists; i++) {
      TsnTList2 *x = tsn2_tlists[i];
      if (!l || x->expiry < l->expiry || (x->expiry == l->expiry && x->id < l->id)) l = x;
    }
    if (!l || l->expiry > now) break;
    for (;;) {
      TsnTimer2 *t = l->head;
      if (!t) { tsn2_tlist_del(l); break; }   // (no-op when clearTimeout deleted it meanwhile)
      if (now < t->due) {
        l->expiry = t->due < now + 1 ? now + 1 : t->due; l->id = tsn2_tlist_id++;
        break;
      }
#ifdef TSN2_EMBED
      if (tsn2_embed_yield()) goto timers_done;
      tsn2_embed_budget--;
#endif
      tsn2_timer_unlink(t);
      t->active = false;
      double start = t->repeat ? tsn2_now_fresh() : 0;
      ran = true;
      tsn2_actx = t->actx;
      tsn2_call(t->fn, t->obj, t->argc, t->argv);
      tsn2_actx = TSN2_UNDEF;
      tsn2_job_done();
      // a repeating timer goes back into its list from when its callback started
      if (t->repeat && !t->cleared) tsn2_timer_insert(t, start);
      tsn2_ticks_and_rejections();
    }
  }
#ifdef TSN2_EMBED
timers_done:
#endif
  tsn2_tlist_depth--;
  return ran;
}
TSN2_FN void tsn2_gc_timers(void) {
  uint32_t n = 0;
  for (uint32_t i = 0; i < tsn2_ntimers; i++) if (tsn2_timers[i]->active) tsn2_timers[n++] = tsn2_timers[i]; else tsn2_timers[i]->listed = false;
  tsn2_ntimers = n;
}
TSN2_VAR bool tsn2_esm;  // the entry is an ES module (set by main)
// the result of the last module body (main): with top-level await, the entry's promise (or chained module-init promise).
// Still pending when the loop is out of work: Node's "unsettled top-level await", exit code 13 (traced in tsn2_async_trace).
TSN2_VAR TsnV tsn2_tla_main;
TSN2_FN void tsn2_tla_exit(void) {
  if (tsn2_iskind(tsn2_tla_main, TSN2_K_PROMISE) && tsn2_prom_pending(tsn2_prom(tsn2_tla_main))) tsn2_exit_code = 13;
}
// Async module-init chain for imported ES modules with top-level await (src/emit_c.rs run_inits):
// flags: 1=async (returns Promise), 2=lib, 4=seal_start, 8=cw_gmark, 16=cw_active
typedef struct { TsnV (*fn)(TsnV *, TsnV, TsnV); uint8_t flags; } TsnModInit2;
TSN2_VAR const TsnModInit2 *tsn2_tla_tab;
TSN2_VAR uint32_t tsn2_tla_n;
TSN2_FN TsnV tsn2_run_inits_step(uint32_t idx, bool in_cb);
TSN2_FN TsnV tsn2_run_inits_cb(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)t; (void)argc; (void)argv;
  return tsn2_run_inits_step((uint32_t)tsn2_d(f->env[0]), true);
}
TSN2_FN TsnV tsn2_run_inits_step(uint32_t idx, bool in_cb) {
  while (idx < tsn2_tla_n) {
    const TsnModInit2 *m = &tsn2_tla_tab[idx++];
    if (m->flags & 16) {
      if (m->flags & 2) tsn2_cw_on = false;
      else {
        if (m->flags & 4) tsn2_seal_start();
        if (m->flags & 8) tsn2_cw_gmark_all();
        tsn2_cw_on = true;
      }
    }
    TsnV r = m->fn(NULL, TSN2_UNDEF, TSN2_UNDEF);
    if (tsn2_pend) {
      if (!in_cb) tsn2_uncaught();
      return TSN2_UNDEF;
    }
    if (m->flags & 1) {
      if (idx < tsn2_tla_n) {
        TsnV env[1] = { tsn2_num((double)idx) };
        TsnV cb = tsn2_closure_v(tsn2_run_inits_cb, "", 1, env);
        return tsn2_then(r, cb, TSN2_UNDEF);
      }
      return r;
    }
  }
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_run_inits(const TsnModInit2 *tab, uint32_t n) {
  tsn2_tla_tab = tab; tsn2_tla_n = n;
  return tsn2_run_inits_step(0, false);
}
// the event loop after the module bodies: until no timer or immediate is pending
TSN2_FN TSN2_AS_O2 void tsn2_run_loop(void) {
  tsn2_gc_turns_on();
  // an ES module's top level runs in a promise job: its microtasks run before the nextTick queue
  if (tsn2_esm) tsn2_run_microtasks();
  tsn2_ticks_and_rejections();
  // Entry jobs run before Node marks loopStart. A beforeExit listener can
  // schedule more work and re-enter here without resetting the counters.
  if (!tsn2_loop_start_ns) tsn2_loop_start_ns = tsn2_loop_ns();
  tsn2_now_fresh();
  // libuv's uv_run: timers -> poll (external event sources, rt/tsn2_loop.h) -> check -> close
  for (;;) {
    tsn2_gc_timers();
    if (!tsn2_timers_alive() && !tsn2_loop_ext_alive()) return;
    bool ran = tsn2_run_timers();
    tsn2_gc_timers();
    // poll phase: wait for io until the first timer is due (not at all with immediates or close callbacks pending)
    double wait = -1;
    if (tsn2_nimms || tsn2_loop_ext_pending()) wait = 0;
    else if (!tsn2_timers_alive() && !tsn2_loop_ext_alive()) wait = 0;   // the timers that just ran were the last work: unref'd ones are not waited for
    else if (tsn2_ntimers) {
      double next = -1;
      for (uint32_t i = 0; i < tsn2_ntlists; i++) if (next < 0 || tsn2_tlists[i]->expiry < next) next = tsn2_tlists[i]->expiry;
      if (next >= 0) { wait = next - (ran ? tsn2_clock_ms() : tsn2_loop_now); if (wait < 0) wait = 0; }
    }
    if (wait != 0 || tsn2_loop_ext_alive()) tsn2_io_poll(wait);
    // check phase: the immediates queued before it starts
    {
    uint32_t n = tsn2_nimms; TsnTimer2 **list = tsn2_imms;
    tsn2_imms = NULL; tsn2_nimms = tsn2_icap2 = 0;
    TSN2_TMP_ROOTS(list, n);
    for (uint32_t i = 0; i < n; i++) {
      TsnTimer2 *t = list[i];
      if (!t->active) continue;
      t->active = false;
      tsn2_actx = t->actx;
      tsn2_call(t->fn, t->obj, t->argc, t->argv);
      tsn2_actx = TSN2_UNDEF;
      tsn2_job_done();
      tsn2_ticks_and_rejections();
    }
    free(list);
    }
    // close phase
    tsn2_run_closes();
  }
}

// ======================= Promise natives =======================
// ---- Promise subclasses: instances made with newTarget's prototype (27.2.3.1 step 3), SpeciesConstructor (7.3.22) and
// NewPromiseCapability(C) (27.2.1.5). %Promise% itself keeps the direct paths (no capability functions, no extra lookups).
TSN2_VAR TsnV tsn2_symspecies_v;
TSN2_FN TsnV tsn2_prom_new_proto(TsnObj2 *proto) {
  if (proto == tsn2_prom_proto) return tsn2_prom_new();
  return tsn2_prom_alloc(tsn2_hc_proot(1, TSN2_K_PROMISE, proto));
}
TSN2_FN bool tsn2_prom_isctor(TsnV c) {
  return tsn2_isobj(c) && (tsn2_o(c)->hc->kind == TSN2_K_PROXY || (tsn2_isfn(c) && ((TsnFn2 *)tsn2_o(c))->construct));
}
// SpeciesConstructor(p, %Promise%); TSN2_UNDEF stands for %Promise% (also when it is found)
TSN2_FN TsnV tsn2_prom_species(TsnV p) {
  if (tsn2_prom_plain(p)) return TSN2_UNDEF;
  TsnV c = tsn2_getk(p, tsn2_k_constructor); if (tsn2_pend) return TSN2_UNDEF;
  if (c == TSN2_UNDEF || c == tsn2_promise_ctor) return TSN2_UNDEF;
  if (!tsn2_isobj(c)) { tsn2_raise(TSN2_E_TYPE, "The .constructor property is not an object"); return TSN2_UNDEF; }
  if (!tsn2_issym(tsn2_symspecies_v)) return c;
  TsnV sp = tsn2_getk(c, tsn2_sym(tsn2_symspecies_v)); if (tsn2_pend) return TSN2_UNDEF;
  if (tsn2_nullish(sp) || sp == tsn2_promise_ctor) return TSN2_UNDEF;
  if (!tsn2_prom_isctor(sp)) { tsn2_raise(TSN2_E_TYPE, "object.constructor[Symbol.species] is not a constructor"); return TSN2_UNDEF; }
  return sp;
}
// GetCapabilitiesExecutor: env[0] = a two-element array [resolve, reject]
TSN2_FN TsnV tsn2_cap_exec(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)t; TsnArr2 *a = (TsnArr2 *)tsn2_o(f->env[0]);
  if (tsn2_arr_get(a, 0) != TSN2_UNDEF || tsn2_arr_get(a, 1) != TSN2_UNDEF) {
    tsn2_raise(TSN2_E_TYPE, "Promise executor has already been invoked with non-undefined arguments"); return TSN2_UNDEF;
  }
  tsn2_arr_put(a, 0, argc > 0 ? argv[0] : TSN2_UNDEF); tsn2_arr_put(a, 1, argc > 1 ? argv[1] : TSN2_UNDEF);
  return TSN2_UNDEF;
}
// NewPromiseCapability(C) for a constructor other than %Promise%: the promise; *res / *rej its functions
TSN2_FN TsnV tsn2_new_cap(TsnV c, TsnV *res, TsnV *rej) {
  if (!tsn2_prom_isctor(c)) { tsn2_throw_type_r("%s", "Promise resolve or reject function is not callable"); return TSN2_UNDEF; }
  TsnV init[2] = { TSN2_UNDEF, TSN2_UNDEF };
  TsnV cell = tsn2_new_arr(2, init);
  TsnV ex = tsn2_closure(tsn2_cap_exec, "", 1, (TsnV *const *)&cell);
  TsnV p = tsn2_construct(c, 1, &ex, c, tsn2_k("Promise")); if (tsn2_pend) return TSN2_UNDEF;
  TsnArr2 *a = (TsnArr2 *)tsn2_o(cell);
  *res = tsn2_arr_get(a, 0); *rej = tsn2_arr_get(a, 1);
  if (!tsn2_iscallable(*res) || !tsn2_iscallable(*rej)) { tsn2_raise(TSN2_E_TYPE, "Promise resolve or reject function is not callable"); return TSN2_UNDEF; }
  return p;
}
TSN2_FN TsnV tsn2_prom_species_get(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)argc; (void)argv; return t; }
// `this` of a Promise static: TSN2_UNDEF for %Promise% (and for a call without a receiver, as before), else the constructor
TSN2_FN TsnV tsn2_prom_static_c(TsnV t) { return tsn2_isobj(t) && t != tsn2_promise_ctor ? t : TSN2_UNDEF; }
TSN2_FN void tsn2_prom_sub_combinator(const char *name) {
  tsn2_flush(); fprintf(stderr, "v2: Promise.%s on a Promise subclass not supported yet\n", name); exit(70);
}
TSN2_FN TsnV tsn2_this_prom(TsnV t, const char *method) {
  if (tsn2_iskind(t, TSN2_K_PROMISE)) return t;
  TsnBuf2 b = {0}; tsn2_bputs(&b, "Method Promise.prototype."); tsn2_bputs(&b, method); tsn2_bputs(&b, " called on incompatible receiver "); tsn2_val_text(&b, t); tsn2_bput(&b, "", 1);
  tsn2_raise(TSN2_E_TYPE, b.p); free(b.p); return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_p_then(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; if (tsn2_this_prom(t, "then") == TSN2_UNDEF) return TSN2_UNDEF;
  TsnV onf = argc > 0 ? argv[0] : TSN2_UNDEF, onr = argc > 1 ? argv[1] : TSN2_UNDEF;
  TsnV c = tsn2_prom_species(t); if (tsn2_pend) return TSN2_UNDEF;
  if (c == TSN2_UNDEF) return tsn2_then(t, onf, onr);
  TsnV res, rej; TsnV d = tsn2_new_cap(c, &res, &rej); if (tsn2_pend) return TSN2_UNDEF;
  TsnReact2 *r = tsn2_then_new(TSN2_R_CAP, onf, onr, d);
  ((TsnThen2 *)r)->cres = res; ((TsnThen2 *)r)->crej = rej;
  tsn2_perform_then(t, r);
  return d;
}
TSN2_FN TsnV tsn2_invoke_then(TsnV p, TsnV onf, TsnV onr) {
  TsnV th = tsn2_getc(p, "then"); if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_isfn(th)) { tsn2_raise_callee("(intermediate value).then", " is not a function"); return TSN2_UNDEF; }
  TsnV args[2] = { onf, onr }; return tsn2_call(th, p, 2, args);
}
TSN2_FN TsnV tsn2_p_catch(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; return tsn2_invoke_then(t, TSN2_UNDEF, argc ? argv[0] : TSN2_UNDEF); }
// finally: env[0] = onFinally, env[1] = the value / reason
TSN2_FN TsnV tsn2_fin_value(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)t; (void)argc; (void)argv; return f->env[0]; }
TSN2_FN TsnV tsn2_fin_thrower(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)t; (void)argc; (void)argv; tsn2_rethrow(f->env[0]); return TSN2_UNDEF; }
TSN2_FN TsnV tsn2_fin_step(struct TsnFn2 *f, int argc, const TsnV *argv, bool rejected) {
  TsnV v = argc ? argv[0] : TSN2_UNDEF;
  TsnV r = tsn2_call(f->env[0], TSN2_UNDEF, 0, NULL); if (tsn2_pend) return TSN2_UNDEF;
  TsnV p = tsn2_promise_resolve(r); if (tsn2_pend) return TSN2_UNDEF;
  TsnV k = tsn2_closure(rejected ? tsn2_fin_thrower : tsn2_fin_value, "", 1, (TsnV *const *)&v);
  return tsn2_invoke_then(p, k, TSN2_UNDEF);
}
TSN2_FN TsnV tsn2_fin_then(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)t; return tsn2_fin_step(f, argc, argv, false); }
TSN2_FN TsnV tsn2_fin_catch(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)t; return tsn2_fin_step(f, argc, argv, true); }
TSN2_FN TsnV tsn2_p_finally(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; TsnV onf = argc ? argv[0] : TSN2_UNDEF;
  if (!tsn2_isobj(t)) { tsn2_raise(TSN2_E_TYPE, "Promise.prototype.finally called on a non-object"); return TSN2_UNDEF; }
  if (!tsn2_isfn(onf)) return tsn2_invoke_then(t, onf, onf);
  return tsn2_invoke_then(t, tsn2_closure(tsn2_fin_then, "", 1, (TsnV *const *)&onf), tsn2_closure(tsn2_fin_catch, "", 1, (TsnV *const *)&onf));
}
TSN2_FN TsnV tsn2_p_resolve(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; TsnV x = argc ? argv[0] : TSN2_UNDEF;
  TsnV c = tsn2_prom_static_c(t);
  if (c == TSN2_UNDEF) return tsn2_promise_resolve(x);
  if (tsn2_iskind(x, TSN2_K_PROMISE)) {   // PromiseResolve(C, x) step 1
    TsnV xc = tsn2_getk(x, tsn2_k_constructor); if (tsn2_pend) return TSN2_UNDEF;
    if (xc == c) return x;
  }
  TsnV res, rej; TsnV p = tsn2_new_cap(c, &res, &rej); if (tsn2_pend) return TSN2_UNDEF;
  tsn2_call(res, TSN2_UNDEF, 1, &x); if (tsn2_pend) return TSN2_UNDEF;
  return p;
}
TSN2_FN TsnV tsn2_p_reject(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; TsnV e = argc ? argv[0] : TSN2_UNDEF;
  TsnV c = tsn2_prom_static_c(t);
  if (c == TSN2_UNDEF) { TsnV p = tsn2_prom_new(); tsn2_reject(p, e); return p; }
  TsnV res, rej; TsnV p = tsn2_new_cap(c, &res, &rej); if (tsn2_pend) return TSN2_UNDEF;
  tsn2_call(rej, TSN2_UNDEF, 1, &e); if (tsn2_pend) return TSN2_UNDEF;
  return p;
}
TSN2_FN TsnV tsn2_promise_call(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; (void)t; (void)argc; (void)argv;
  tsn2_raise(TSN2_E_TYPE, "Promise constructor cannot be invoked without 'new'"); return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_promise_construct(TsnFn2 *self, int argc, const TsnV *argv, TsnV nt) {
  (void)self; TsnV ex = argc ? argv[0] : TSN2_UNDEF;
  if (!tsn2_isfn(ex)) {
    TsnBuf2 b = {0}; tsn2_bputs(&b, "Promise resolver "); tsn2_val_text(&b, ex); tsn2_bputs(&b, " is not a function"); tsn2_bput(&b, "", 1);
    // V8 prints the plain value here (`Promise resolver 1 is not a function`)
    char *m = b.p; char *sp = strchr(m + 17, ' ');
    if ((tsn2_isnum(ex) || ex == TSN2_TRUE || ex == TSN2_FALSE) && sp) memmove(m + 17, sp + 1, strlen(sp + 1) + 1);
    tsn2_raise(TSN2_E_TYPE, m); free(b.p); return TSN2_UNDEF;
  }
  TsnObj2 *proto = tsn2_proto_from_ctor(nt, tsn2_prom_proto); if (tsn2_pend) return TSN2_UNDEF;   // OrdinaryCreateFromConstructor
  TsnV p = tsn2_prom_new_proto(proto), res, rej; tsn2_resolving_fns(p, &res, &rej);
  TsnV args[2] = { res, rej };
  tsn2_call(ex, TSN2_UNDEF, 2, args);
  if (tsn2_pend) { TsnV e = tsn2_catch(); tsn2_call(rej, TSN2_UNDEF, 1, &e); }
  return p;
}

// combinators (27.2.4.1-3, 27.2.4.5): arrays only (no iterator protocol without symbols in the v2 runtime yet)
// env[0] = state, env[1] = index, env[2] = already-called cell, env[3] = mode (0 all, 1 allSettled fulfilled, 2 allSettled rejected, 3 any)
TSN2_VAR TsnHC2 *tsn2_settled_f_site; TSN2_VAR TsnHC2 *tsn2_settled_r_site;
TSN2_FN TsnV tsn2_all_elem(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)t; TsnAll2 *st = (TsnAll2 *)(uintptr_t)f->env[0]; uint32_t i = (uint32_t)tsn2_d(f->env[1]); TsnV *called = (TsnV *)(uintptr_t)f->env[2];
  int mode = (int)tsn2_d(f->env[3]);
  if (*called == TSN2_TRUE) return TSN2_UNDEF;
  *called = TSN2_TRUE;
  TsnV x = argc ? argv[0] : TSN2_UNDEF;
  TsnArr2 *a = (TsnArr2 *)tsn2_o(st->values);
  if (mode == 1 || mode == 2) {
    TsnStr2 *k[2] = { tsn2_k("status"), tsn2_k(mode == 1 ? "value" : "reason") };
    TsnV vals[2] = { tsn2_cstr(mode == 1 ? "fulfilled" : "rejected"), x };
    x = tsn2_new_obj(mode == 1 ? &tsn2_settled_f_site : &tsn2_settled_r_site, 2, k, vals);
  }
  tsn2_arr_put(a, i, x);
  if (--st->remaining == 0) {
    if (mode == 3) {
      TsnV e = tsn2_new_agg("All promises were rejected", st->values);
      tsn2_reject(st->result, e);
    } else tsn2_resolve(st->result, st->values);
  }
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_combinator(int argc, const TsnV *argv, int mode, const char *name) {
  TsnV p = tsn2_prom_new();
  TsnV it = argc ? argv[0] : TSN2_UNDEF;
  bool iterable = tsn2_isarr(it) || tsn2_isstr(it);
  if (!iterable && tsn2_isobj(it)) {
    iterable = tsn2_coll_iterable(it) != TSN2_UNDEF || tsn2_iter_usable(it);
    if (tsn2_pend) { tsn2_reject(p, tsn2_catch()); return p; }
  }
  if (!iterable) {
    TsnBuf2 b = {0};
    if (tsn2_isobj(it)) tsn2_bputs(&b, "object is not iterable (cannot read property Symbol(Symbol.iterator))");
    else { if (tsn2_isnum(it)) tsn2_bputs(&b, "number "); tsn2_bstr(&b, tsn2_s(tsn2_tostr(it))); tsn2_bputs(&b, " is not iterable (cannot read property Symbol(Symbol.iterator))"); }
    tsn2_bput(&b, "", 1);
    tsn2_raise(TSN2_E_TYPE, b.p); free(b.p); tsn2_reject(p, tsn2_catch()); return p;
  }
  (void)name;
  TsnV rec = tsn2_get_iterator(it);
  if (tsn2_pend) { tsn2_reject(p, tsn2_catch()); return p; }
  TsnV vals0 = tsn2_new_arr(0, NULL);
  TsnAll2 *st = TSN2_NEWC(TsnAll2); st->result = p; st->values = vals0; st->remaining = 1;
  TsnV res, rej; tsn2_resolving_fns(p, &res, &rej);   // (the capability's)
  for (uint32_t i = 0;; i++) {
    bool more = tsn2_iter_step_c(rec);
    if (tsn2_pend) { tsn2_reject(p, tsn2_catch()); return p; }   // the iterator's own step threw: not closed
    if (!more) break;
    TsnV x = tsn2_promise_resolve(TSN2_IT(rec)->cur);
    if (tsn2_pend) { TsnV e = tsn2_catch(); tsn2_iter_close_quiet(rec); tsn2_reject(p, e); return p; }
    TsnV onf = TSN2_UNDEF, onr = TSN2_UNDEF;
    if (mode != 2) {  // race: the capability's own functions
      tsn2_arr_setlen(st->values, i + 1);
      st->remaining++;
      // A built-in reaction fires once. Neither its closures, the already-called
      // cell nor the unused derived promise can be observed. An overridden then
      // (including an accessor) or subclass still gets the full protocol.
      if (mode == 0 && tsn2_prom_plain(x) && tsn2_prom_pt >= 0) {
        TsnV th = *tsn2_slot(tsn2_prom_proto, (uint32_t)tsn2_prom_pt);
        if (tsn2_isfn(th) && ((TsnFn2 *)tsn2_o(th))->code == tsn2_p_then) {
          TsnAllReact2 *r = TSN2_NEWR(TsnAllReact2);
          r->r.rkind = TSN2_R_ALL; r->all = st; r->reject = rej; r->index = i;
          tsn2_perform_then(x, &r->r);
          continue;
        }
      }
      TsnV cell = (TsnV)(uintptr_t)tsn2_cell(TSN2_FALSE);
      TsnV env[4] = { (TsnV)(uintptr_t)st, tsn2_num(i), cell, tsn2_num(mode == 0 ? 0 : mode == 1 ? 1 : 3) };
      TsnV elem = tsn2_closure(tsn2_all_elem, "", 4, (TsnV *const *)env);
      if (mode == 1) { TsnV env2[4] = { env[0], env[1], cell, tsn2_num(2) }; onf = elem; onr = tsn2_closure(tsn2_all_elem, "", 4, (TsnV *const *)env2); }
      else if (mode == 3) { onr = elem; }
      else onf = elem;
    }
    if (mode == 0) onr = rej;
    if (mode == 2) { onf = res; onr = rej; }
    if (mode == 3) onf = res;
    tsn2_invoke_then(x, onf, onr);
    if (tsn2_pend) { TsnV e = tsn2_catch(); tsn2_iter_close_quiet(rec); tsn2_reject(p, e); return p; }
  }
  if (mode != 2 && --st->remaining == 0) {
    if (mode == 3) {
      TsnV e = tsn2_new_agg("All promises were rejected", st->values);
      tsn2_reject(p, e);
    } else tsn2_resolve(p, st->values);
  }
  return p;
}
// Promise.withResolvers(): { promise, resolve, reject }
TSN2_VAR TsnHC2 *tsn2_withres_site;
TSN2_FN TsnV tsn2_p_with_resolvers(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; (void)t; (void)argc; (void)argv;
  TsnV p = tsn2_prom_new(), res, rej; tsn2_resolving_fns(p, &res, &rej);
  TsnStr2 *k[3] = { tsn2_k("promise"), tsn2_k("resolve"), tsn2_k("reject") }; TsnV vals[3] = { p, res, rej };
  return tsn2_new_obj(&tsn2_withres_site, 3, k, vals);
}
TSN2_FN TsnV tsn2_p_all(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; if (tsn2_prom_static_c(t) != TSN2_UNDEF) tsn2_prom_sub_combinator("all"); return tsn2_combinator(argc, argv, 0, "all"); }
TSN2_FN TsnV tsn2_p_all_settled(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; if (tsn2_prom_static_c(t) != TSN2_UNDEF) tsn2_prom_sub_combinator("allSettled"); return tsn2_combinator(argc, argv, 1, "allSettled"); }
TSN2_FN TsnV tsn2_p_race(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; if (tsn2_prom_static_c(t) != TSN2_UNDEF) tsn2_prom_sub_combinator("race"); return tsn2_combinator(argc, argv, 2, "race"); }
TSN2_FN TsnV tsn2_p_any(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; if (tsn2_prom_static_c(t) != TSN2_UNDEF) tsn2_prom_sub_combinator("any"); return tsn2_combinator(argc, argv, 3, "any"); }

#include "tsn2_iter.h"

// an unhandled rejection reaching processPromiseRejections (Node's default mode "throw")
TSN2_FN void tsn2_unhandled_report(TsnV reason) {
  if (tsn2_iserr(reason)) { tsn2_exc_val = reason; tsn2_pend = true; tsn2_uncaught(); }
  if (tsn2_uncaught_hook) { tsn2_uncaught_hook(tsn2_num(1), TSN2_UNDEF, 2); tsn2_pend = false; }   // process 'exit'
  tsn2_flush();
  TsnBuf2 b = {0};
  tsn2_bputs(&b, "node:internal/process/promises:392\n      new UnhandledPromiseRejection(reason);\n      ^\n\n");
  tsn2_bputs(&b, "UnhandledPromiseRejection: This error originated either by throwing inside of an async function without a catch block, or by rejecting a promise which was not handled with .catch(). The promise rejected with the reason \"");
  tsn2_inspect_buf(&b, reason, true);  // noSideEffectsToString: strings as they are
  tsn2_bputs(&b, "\".\n    at tsn2_run_loop {\n  code: 'ERR_UNHANDLED_REJECTION'\n}\n\n");
  fwrite(b.p, 1, b.n, stderr); fflush(stderr); free(b.p);
  exit(1);
}

// the runtime's malloc'd tables of GC pointers: unhandled rejections, timers and immediates
TSN2_FN void tsn2_async_trace(void *d) {
  (void)d;
  tsn2_mq_trace();
  tsn2_visit_v(&tsn2_tla_main);
  for (uint32_t i = 0; i < tsn2_nunh; i++) tsn2_visit_v(&tsn2_unhandled[i]);
  for (uint32_t i = 0; i < tsn2_ntimers; i++) tsn2_visit_p((void **)(void *)&tsn2_timers[i]);
  for (uint32_t i = 0; i < tsn2_nimms; i++) tsn2_visit_p((void **)(void *)&tsn2_imms[i]);
}
TSN2_FN void tsn2_init_async(void) {
  tsn2_tla_main = TSN2_UNDEF;
  tsn2_gc_tracer(tsn2_async_trace, NULL);
  tsn2_now_fresh();  // libuv's loop time starts before the main module runs
  TsnObj2 *gp = tsn2_obj_alloc(tsn2_hc_root(4));
  tsn2_put(gp, "next", tsn2_native("next", tsn2_gen_next));
  tsn2_put(gp, "return", tsn2_native("return", tsn2_gen_return));
  tsn2_put(gp, "throw", tsn2_native("throw", tsn2_gen_throw));
  tsn2_gen_hc = tsn2_kind_root(TSN2_K_GEN, gp);
  TsnObj2 *ap = tsn2_obj_alloc(tsn2_hc_root(4));
  tsn2_put(ap, "next", tsn2_native("next", tsn2_agen_next));
  tsn2_put(ap, "return", tsn2_native("return", tsn2_agen_return));
  tsn2_put(ap, "throw", tsn2_native("throw", tsn2_agen_throw));
  tsn2_agen_hc = tsn2_kind_root(TSN2_K_AGEN, ap);
  TsnObj2 *ip = tsn2_obj_alloc(tsn2_hc_root(2));
  tsn2_put(ip, "next", tsn2_native("next", tsn2_arriter_next));
  tsn2_arriter_hc = tsn2_kind_root(TSN2_K_ARRITER, ip);
  TsnObj2 *tp = tsn2_obj_alloc(tsn2_hc_root(8)), *mp = tsn2_obj_alloc(tsn2_hc_root(4));
  tsn2_put_hidden(tp, "constructor", tsn2_native("Timeout", tsn2_timer_ctor_fn));
  tsn2_put(tp, "ref", tsn2_native("ref", tsn2_to_ref)); tsn2_put(tp, "unref", tsn2_native("unref", tsn2_to_unref));
  tsn2_put(tp, "hasRef", tsn2_native("hasRef", tsn2_to_hasref)); tsn2_put(tp, "refresh", tsn2_native("refresh", tsn2_to_refresh));
  tsn2_put(tp, "close", tsn2_native("close", tsn2_to_close));
  tsn2_put_hidden(mp, "constructor", tsn2_native("Immediate", tsn2_timer_ctor_fn));
  tsn2_put(mp, "ref", tsn2_native("ref", tsn2_im_ref)); tsn2_put(mp, "unref", tsn2_native("unref", tsn2_im_unref));
  tsn2_put(mp, "hasRef", tsn2_native("hasRef", tsn2_im_hasref));
  { TsnV sc = tsn2_getc(tsn2_ov(tsn2_global), "Symbol"); TsnV tp_k = tsn2_isobj(sc) ? tsn2_getc(sc, "toPrimitive") : TSN2_UNDEF;
    if (tsn2_issym(tp_k)) tsn2_obj_addkey_ap(tp, tsn2_sym(tp_k), tsn2_native("[Symbol.toPrimitive]", tsn2_to_toprim), TSN2_A_NOENUM); }
  tsn2_timeout_hc = tsn2_kind_root(TSN2_K_ARRITER + 1, tp);
  tsn2_init_iter();
  tsn2_immediate_hc = tsn2_kind_root(TSN2_K_ARRITER + 2, mp);
  // Promise
  TsnHC2 *pph = tsn2_hc_newroot(8, TSN2_K_PLAIN, tsn2_object_proto);
  tsn2_prom_proto = tsn2_obj_alloc(pph);
  tsn2_prom_hc = tsn2_kind_root(TSN2_K_PROMISE, tsn2_prom_proto); tsn2_prom_hc->cap = 1;   // TsnPromObj2
  TsnV pc = tsn2_closure_c(tsn2_promise_call, tsn2_promise_construct, 0, "Promise", 0, NULL);
  tsn2_promise_ctor = pc;
  tsn2_put_hidden(tsn2_o(pc), "prototype", tsn2_ov(tsn2_prom_proto));
  tsn2_put_hidden(tsn2_prom_proto, "constructor", pc);
  tsn2_put(tsn2_prom_proto, "then", tsn2_native("then", tsn2_p_then));
  tsn2_put(tsn2_prom_proto, "catch", tsn2_native("catch", tsn2_p_catch));
  tsn2_put(tsn2_prom_proto, "finally", tsn2_native("finally", tsn2_p_finally));
  tsn2_put(tsn2_o(pc), "resolve", tsn2_native("resolve", tsn2_p_resolve));
  tsn2_put(tsn2_o(pc), "reject", tsn2_native("reject", tsn2_p_reject));
  tsn2_put(tsn2_o(pc), "all", tsn2_native("all", tsn2_p_all));
  tsn2_put(tsn2_o(pc), "allSettled", tsn2_native("allSettled", tsn2_p_all_settled));
  tsn2_put(tsn2_o(pc), "race", tsn2_native("race", tsn2_p_race));
  tsn2_put(tsn2_o(pc), "any", tsn2_native("any", tsn2_p_any));
  tsn2_put(tsn2_o(pc), "withResolvers", tsn2_native("withResolvers", tsn2_p_with_resolvers));
  { TsnV sc = tsn2_getc(tsn2_ov(tsn2_global), "Symbol");
    tsn2_symspecies_v = tsn2_isobj(sc) ? tsn2_getc(sc, "species") : TSN2_UNDEF; tsn2_gc_root(&tsn2_symspecies_v);
    if (tsn2_issym(tsn2_symspecies_v)) tsn2_def_getter(pc, tsn2_symspecies_v, tsn2_native("get [Symbol.species]", tsn2_prom_species_get)); }
  tsn2_put(tsn2_global, "Promise", pc);
  tsn2_def_tag(tsn2_prom_proto, "Promise");   // (tsn2_lib2.h; Symbol is made: tsn2_init_protos ran first)
  // timers, microtasks, process.nextTick
  tsn2_put(tsn2_global, "setTimeout", tsn2_native("setTimeout", tsn2_set_timeout));
  tsn2_put(tsn2_global, "setInterval", tsn2_native("setInterval", tsn2_set_interval));
  tsn2_put(tsn2_global, "setImmediate", tsn2_native("setImmediate", tsn2_set_immediate));
  tsn2_put(tsn2_global, "clearTimeout", tsn2_native("clearTimeout", tsn2_clear_timer));
  tsn2_put(tsn2_global, "clearInterval", tsn2_native("clearInterval", tsn2_clear_timer));
  tsn2_put(tsn2_global, "clearImmediate", tsn2_native("clearImmediate", tsn2_clear_timer));
  tsn2_put(tsn2_global, "queueMicrotask", tsn2_native("queueMicrotask", tsn2_queue_microtask));
  // process (with nextTick) is w-v2node's lib/node/process.ts
  tsn2_iter_protos_init(gp, ap, ip);  // tsn2_iter_lib.h
  { TsnStr2 *ks[4] = { tsn2_k_next, tsn2_k_throw, tsn2_k_return, tsn2_k_symiter };
    for (int k = 0; k < 4; k++) {
      int j = tsn2_hc_find(gp->hc, ks[k]);
      tsn2_gen_pfn[k] = j >= 0 ? *tsn2_slot(gp, (uint32_t)j) : TSN2_UNDEF;
      tsn2_gc_root(&tsn2_gen_pfn[k]);
    }
  }
}
#endif
