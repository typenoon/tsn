// tsn2_iter_lib.h — the Symbol.iterator protocol for iterator records (ECMA-262 7.4): GetIterator over a user
// iterable, IteratorStep through its `next`, IteratorClose through its `return`. Included by tsn2_lib.h after
// tsn2_sym.h. Arrays, strings, Map and Set keep the fast built-in kinds of tsn2_syn.h.
#ifndef TSN2_ITER_LIB_H
#define TSN2_ITER_LIB_H

// the well-known symbols as GC roots (a symbol's key string may move); the keys are derived at each use
TSN2_VAR TsnV tsn2_symiter_v; TSN2_VAR TsnV tsn2_symasynciter_v;
#define tsn2_k_symiter tsn2_sym(tsn2_symiter_v)
#define tsn2_k_symasynciter tsn2_sym(tsn2_symasynciter_v)
TSN2_VAR TsnStr2 *tsn2_k_next; TSN2_VAR TsnStr2 *tsn2_k_done; TSN2_VAR TsnStr2 *tsn2_k_value; TSN2_VAR TsnStr2 *tsn2_k_return; TSN2_VAR TsnStr2 *tsn2_k_throw;

static TsnV tsn2_catch(void);  // tsn2_exc.h
TSN2_FN TsnV tsn2_iter_close_quiet(TsnV it);
TSN2_FN void tsn2_iter_result_fail(TsnV r) {
  TsnBuf2 b = {0}; tsn2_bputs(&b, "Iterator result "); tsn2_str_utf8out(&b, tsn2_issym(r) ? tsn2_sym_text(tsn2_sym(r)) : tsn2_s(tsn2_tostr(r))); tsn2_bputs(&b, " is not an object"); tsn2_bput(&b, "", 1);
  tsn2_raise(1 /* TSN2_E_TYPE */, b.p); free(b.p);
}

// GetIterator(v, sync) for an object without a built-in kind; raises and returns undefined on failure. The record is
// `at` (in the C frame of the function that uses it: OOp::IterHere) or, NULL, a new heap one
static inline TsnV tsn2_iter_with_method(TsnIter2 *at, TsnV v, TsnV m) {
  if (!tsn2_iscallable(m)) {
    tsn2_raise(1 /* TSN2_E_TYPE */, tsn2_isfn(v) ? "function is not iterable (cannot read property Symbol(Symbol.iterator))"
                                         : "object is not iterable (cannot read property Symbol(Symbol.iterator))");
    return TSN2_UNDEF;
  }
  TsnV it = tsn2_call(m, v, 0, NULL); if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_isobj(it)) { tsn2_raise(1 /* TSN2_E_TYPE */, "Result of the Symbol.iterator method is not an object"); return TSN2_UNDEF; }
  TsnV next = tsn2_getk(it, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
  TsnV rec = at ? tsn2_iter_init(at, it, TSN2_IT_GENERIC) : tsn2_iter_new(it, TSN2_IT_GENERIC);
  if (at) at->stk = 1;
  TsnV *sl = &TSN2_IT(rec)->keys; *sl = next; if (!at && tsn2_isheapv(next)) tsn2_wb(sl);
  return rec;
}
TSN2_FN TsnV tsn2_iter_generic_in(TsnIter2 *at, TsnV v) {
  TsnV m = tsn2_getk(v, tsn2_k_symiter); if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_iter_with_method(at, v, m);
}
TSN2_FN TsnV tsn2_iter_generic(TsnV v) { return tsn2_iter_generic_in(NULL, v); }

// Get(v, @@iterator) is not undefined / null (Array.from: an iterable rather than an array-like)
TSN2_FN bool tsn2_iter_usable(TsnV v) { TsnV m = tsn2_getk(v, tsn2_k_symiter); return !tsn2_pend && !tsn2_nullish(m); }

// Array.from(iterable, mapFn, thisArg) over a user iterable: each value is mapped as it is produced; a throwing mapFn
// closes the iterator (its errors dropped) and propagates
TSN2_FN TsnV tsn2_array_from_iter(TsnV items, TsnV fn, TsnV ta) {
  // GetMethod can run a getter. Keep its result for GetIteratorFromMethod and
  // report a missing method to the caller for the array-like path.
  TsnV m = tsn2_getk(items, tsn2_k_symiter); if (tsn2_pend) return TSN2_UNDEF;
  if (tsn2_nullish(m)) return TSN2_HOLE;
  TsnV it = tsn2_iter_with_method(NULL, items, m); if (tsn2_pend) return TSN2_UNDEF;
  TsnV a = tsn2_new_arr(0, NULL);
  for (uint32_t i = 0; tsn2_iter_step_c(it); i++) {
    TsnV v = TSN2_IT(it)->cur;
    if (fn != TSN2_UNDEF) {
      TsnV args[2] = { v, tsn2_num(i) };
      v = tsn2_call(fn, ta, 2, args);
      if (tsn2_pend) { TsnV e = tsn2_catch(); tsn2_iter_close_quiet(it); tsn2_exc_val = e; tsn2_pend = true; return TSN2_UNDEF; }
    }
    tsn2_arr_push1(a, v);
  }
  if (tsn2_pend) return TSN2_UNDEF;
  return a;
}

// new Map(iterable) / new Set(iterable) over a user iterable: an entry that throws closes the iterator
TSN2_FN void tsn2_coll_fill_iter(TsnColl2 *c, bool map, TsnV items) {
  TsnV it = tsn2_iter_generic(items); if (tsn2_pend) return;
  while (tsn2_iter_step_c(it)) {
    TsnV x = TSN2_IT(it)->cur, k = x, v = TSN2_UNDEF;
    if (map && !tsn2_isobj(x)) tsn2_raise_type_v("Iterator value ", x, " is not an entry object", false);
    else if (map) { k = tsn2_get_elem(x, tsn2_num(0)); if (!tsn2_pend) v = tsn2_get_elem(x, tsn2_num(1)); }
    if (tsn2_pend) { TsnV e = tsn2_catch(); tsn2_iter_close_quiet(it); tsn2_exc_val = e; tsn2_pend = true; return; }
    tsn2_coll_add(c, k, v);
  }
}

#ifdef TSN2_ICUSEG
// A private stepping entry paired with the original next. GetIterator has
// already invoked @@iterator and cached the actual next (including getters).
// Never substitute a wrapper, bound function, proxy, or replacement method.
TSN2_VAR TsnV tsn2_segment_next;
TSN2_VAR TsnV tsn2_segment_step;
TSN2_FN TsnV __tsn2_icuseg_iter(TsnV next, TsnV step) {
  if (!tsn2_segment_next && tsn2_isfn(next) && tsn2_isfn(step) && !getenv("TSN2_NO_SEGMENT_STEP")) {
    tsn2_segment_next = next;
    tsn2_segment_step = step;
    tsn2_gc_root(&tsn2_segment_next);
    tsn2_gc_root(&tsn2_segment_step);
  }
  return TSN2_UNDEF;
}
static inline bool tsn2_segment_plain(TsnV it) {
  return tsn2_segment_next && TSN2_IT(it)->kind == TSN2_IT_GENERIC && TSN2_IT(it)->keys == tsn2_segment_next;
}
static inline bool tsn2_segment_advance(TsnV it, bool project) {
  TsnV args[2] = { TSN2_IT(it)->src, tsn2_bool(project) };
  TsnV v = tsn2_call(tsn2_segment_step, TSN2_UNDEF, 2, args);
  if (tsn2_pend || v == TSN2_UNDEF) return false;
  tsn2_iter_setcur(it, v);
  return true;
}
#endif
// lir_iter only projects when every use of the step value is a .segment
// read. Retain the original getter and exception point for all other cases.
TSN2_FN TsnV tsn2_iter_step_seg(TsnV it) {
#ifdef TSN2_ICUSEG
  if (tsn2_segment_plain(it)) {
    if (TSN2_IT(it)->done) return TSN2_FALSE;
    if (tsn2_segment_advance(it, true)) return TSN2_TRUE;
    TSN2_IT(it)->done = 1; TSN2_IT(it)->cur = TSN2_UNDEF;
    return TSN2_FALSE;
  }
#endif
  return tsn2_bool(tsn2_iter_step_c(it));
}
TSN2_FN TsnV tsn2_iter_seg_field(TsnV it, TsnV v) {
#ifdef TSN2_ICUSEG
  if (tsn2_segment_plain(it) && tsn2_isstr(v)) return v;
#else
  (void)it;
#endif
  return tsn2_getc(v, "segment");
}

TSN2_FN bool tsn2_gen_plain(TsnV next, TsnV it);   // a generator object with the built-in `next` (tsn2_async.h)
TSN2_FN bool tsn2_gen_step(TsnV g, TsnV *out);
// IteratorStep: false when done or on a raised exception (the record is then done: no close follows)
static inline bool tsn2_iter_generic_advance(TsnV itv, bool read_value) {
#ifdef TSN2_ICUSEG
  if (tsn2_segment_plain(itv)) return tsn2_segment_advance(itv, false);
#endif
  TsnV next = TSN2_IT(itv)->keys;
  if (!tsn2_iscallable(next)) { tsn2_bad_cb(next); return false; }
  if (tsn2_isfn(next) && tsn2_gen_plain(next, TSN2_IT(itv)->src)) {
    TsnV v; if (!tsn2_gen_step(TSN2_IT(itv)->src, &v)) return false;
    tsn2_iter_setcur(itv, v);
    return true;
  }
  TsnV r = tsn2_call(next, TSN2_IT(itv)->src, 0, NULL); if (tsn2_pend) return false;
  if (!tsn2_isobj(r)) { tsn2_iter_result_fail(r); return false; }
  TsnV d = tsn2_getk(r, tsn2_k_done); if (tsn2_pend) return false;
  if (tsn2_truthy(d)) return false;
  if (!read_value) return true;
  TsnV v = tsn2_getk(r, tsn2_k_value); if (tsn2_pend) return false;
  tsn2_iter_setcur(itv, v);
  return true;
}

TSN2_FN bool tsn2_iter_generic_step(TsnV itv) { return tsn2_iter_generic_advance(itv, true); }

// Elision uses IteratorStep, not IteratorStepValue. Built-in cursors produce
// the element as part of next itself. A user result can have a value getter.
TSN2_FN TsnV tsn2_iter_skip(TsnV it) {
  if (TSN2_IT(it)->kind != TSN2_IT_GENERIC) {
    (void)tsn2_iter_next_or_undef(it);
  } else if (!TSN2_IT(it)->done && !tsn2_iter_generic_advance(it, false)) {
    TSN2_IT(it)->done = 1;
    TSN2_IT(it)->cur = TSN2_UNDEF;
  }
  return TSN2_UNDEF;
}

// IteratorClose(iterator, NormalCompletion(unused))
TSN2_FN void tsn2_ih_close_normal(TsnV it) {
  TsnV m = tsn2_getk(it, tsn2_k_return); if (tsn2_pend) return;
  if (tsn2_nullish(m)) return;
  if (!tsn2_iscallable(m)) { tsn2_bad_cb(m); return; }
  TsnV r = tsn2_call(m, it, 0, NULL); if (tsn2_pend) return;
  if (!tsn2_isobj(r)) tsn2_iter_result_fail(r);
}

// IteratorClose on a normal (break / return) completion: `return` is called, its result must be an object
TSN2_FN void tsn2_iter_generic_close(TsnV itv) {
  TsnV it = TSN2_IT(itv)->src;
  if (TSN2_IT(itv)->kind == TSN2_IT_COLL) {
    TsnGetE2 *e = tsn2_getc_find(it, tsn2_k_return);
    if (e && e->what == TSN2_GC_ABSENT) {
      tsn2_iter_no_return_h = e->h;
      tsn2_iter_no_return_epoch = e->ep;
      return;
    }
  }
  if (TSN2_IT(itv)->stk == TSN2_IT_STK_KV) {
    // Even a getter can retain its receiver, so materialize before property access.
    TsnCollIter2 *copy = (TsnCollIter2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnCollIter2));
    *copy = *(TsnCollIter2 *)tsn2_o(it);
    it = tsn2_ov((TsnObj2 *)copy);
  }
  tsn2_ih_close_normal(it);
}

// IteratorClose on a throw completion: errors of `return` are dropped (the caller rethrows its own)
TSN2_FN TsnV tsn2_iter_close_quiet(TsnV it) { tsn2_iter_close(it); if (tsn2_pend) tsn2_catch(); return TSN2_UNDEF; }
// ---- `for (const [k, v] of m)` over a Map / Set's entries without the pair (src/lir_iter.rs kv_pairs) ----
// The compiler uses these where the value of a step is only destructured. A step over a built-in Map / Set Iterator of
// entries leaves the key in cur and the value in keys (pad_ != 0) instead of making the [key, value] array; the pair's
// "iterator" is then the record itself and pad_ counts the elements read (1: the next is the key). Any other record steps,
// and its value is destructured, as before (a pair array is iterated by its elements, tsn2_get_iterator's own rule).
static inline bool tsn2_iter_is_pr(TsnV v) { return tsn2_isobj(v) && tsn2_o(v)->hc == &tsn2_iter_hc && TSN2_IT(v)->pad_; }
TSN2_FN bool tsn2_iter_step_pr_c(TsnV itv) {
  TsnIter2 *it = TSN2_IT(itv);
  it->pad_ = 0;
  if (it->kind == TSN2_IT_COLL && !it->done) {
    TsnCollIter2 *ci = (TsnCollIter2 *)tsn2_o(it->src);
    if (ci->kind == 2) {
      int64_t e = tsn2_colliter_at(ci);
      if (e < 0) { it->done = 1; it->cur = TSN2_UNDEF; return false; }
      TsnColl2 *c = ci->c;
      TsnV k = TSN2_CK(c, (uint32_t)e), v = c->st == 1 ? k : TSN2_CV(c, (uint32_t)e);
      it->cur = k; if (!it->stk && tsn2_isheapv(k)) tsn2_wb(&it->cur);
      it->keys = v; if (!it->stk && tsn2_isheapv(v)) tsn2_wb(&it->keys);
      it->pad_ = 1;
      return true;
    }
  }
  return tsn2_iter_step_c(itv);
}
TSN2_FN TsnV tsn2_iter_step_pr(TsnV it) { return tsn2_bool(tsn2_iter_step_pr_c(it)); }
TSN2_FN TsnV tsn2_iter_value_pr(TsnV it) { return TSN2_IT(it)->pad_ ? it : TSN2_IT(it)->cur; }
TSN2_FN TsnV tsn2_get_iterator_pr(TsnV v) { if (tsn2_iter_is_pr(v)) { TSN2_IT(v)->pad_ = 1; return v; } return tsn2_get_iterator(v); }
TSN2_FN TsnV tsn2_get_iterator_pr_at(TsnIter2 *at, TsnV v) { if (tsn2_iter_is_pr(v)) { TSN2_IT(v)->pad_ = 1; return v; } return tsn2_get_iterator_at(at, v); }
TSN2_FN TsnV tsn2_iter_next_pr(TsnV it) {
  if (tsn2_iter_is_pr(it)) { uint8_t n = TSN2_IT(it)->pad_; if (n < 3) TSN2_IT(it)->pad_ = n + 1; return n == 1 ? TSN2_IT(it)->cur : n == 2 ? TSN2_IT(it)->keys : TSN2_UNDEF; }
  return tsn2_iter_next_or_undef(it);
}
TSN2_FN TsnV tsn2_iter_skip_pr(TsnV it) {
  if (!tsn2_iter_is_pr(it)) return tsn2_iter_skip(it);
  (void)tsn2_iter_next_pr(it);
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_iter_close_pr(TsnV it) { return tsn2_iter_is_pr(it) ? TSN2_UNDEF : tsn2_iter_close(it); }
TSN2_FN TsnV tsn2_iter_close_quiet_pr(TsnV it) { return tsn2_iter_is_pr(it) ? TSN2_UNDEF : tsn2_iter_close_quiet(it); }


// ---- for await (ECMA-262 14.7.5.6 ForIn/OfBodyEvaluation with iteratorKind async): the HIR awaits between the steps
#define TSN2_IT_ASYNC 5        // src = the async iterator object, keys = its next method
#define TSN2_IT_ASYNC_SYNC 6   // CreateAsyncFromSyncIterator: src = the sync iterator record (any kind); values are awaited
TSN2_FN TsnV tsn2_afs_async_record(TsnV syncrec);   // tsn2_iter.h
TSN2_FN TsnV tsn2_get_async_iterator(TsnV v) {
  if (tsn2_isobj(v)) {
    TsnV m = tsn2_getk(v, tsn2_k_symasynciter); if (tsn2_pend) return TSN2_UNDEF;
    if (!tsn2_nullish(m)) {
      if (!tsn2_isfn(m)) { tsn2_bad_cb(m); return TSN2_UNDEF; }
      TsnV it = tsn2_call(m, v, 0, NULL); if (tsn2_pend) return TSN2_UNDEF;
      if (!tsn2_isobj(it)) { tsn2_raise(1 /* TSN2_E_TYPE */, "Result of the Symbol.asyncIterator method is not an object"); return TSN2_UNDEF; }
      TsnV next = tsn2_getk(it, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
      TsnV rec = tsn2_iter_new(it, TSN2_IT_ASYNC);
      TsnV *sl = &TSN2_IT(rec)->keys; *sl = next; tsn2_wb(sl);
      return rec;
    }
  }
  TsnV s = tsn2_get_iterator(v); if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_afs_async_record(s);   // CreateAsyncFromSyncIterator (tsn2_iter.h, w-v2exc): its promise ticks
}
// the value a step awaits
TSN2_FN TsnV tsn2_async_iter_next(TsnV rec) {
  if (TSN2_IT(rec)->done) return TSN2_UNDEF;
  if (TSN2_IT(rec)->kind == TSN2_IT_ASYNC_SYNC) {
    TsnV inner = TSN2_IT(rec)->src;
    if (!tsn2_iter_step_c(inner)) { TSN2_IT(rec)->done = 1; return TSN2_UNDEF; }
    return TSN2_IT(inner)->cur;
  }
  TsnV next = TSN2_IT(rec)->keys;
  if (!tsn2_isfn(next)) { tsn2_bad_cb(next); return TSN2_UNDEF; }
  return tsn2_call(next, TSN2_IT(rec)->src, 0, NULL);
}
// after the await: done (true), or the value kept for IterValue (false)
TSN2_FN TsnV tsn2_async_iter_done(TsnV rec, TsnV r) {
  if (TSN2_IT(rec)->done) return TSN2_TRUE;
  if (TSN2_IT(rec)->kind == TSN2_IT_ASYNC_SYNC) { tsn2_iter_setcur(rec, r); return TSN2_FALSE; }
  if (!tsn2_isobj(r)) { TSN2_IT(rec)->done = 1; tsn2_iter_result_fail(r); return TSN2_TRUE; }
  TsnV d = tsn2_getk(r, tsn2_k_done); if (tsn2_pend) { TSN2_IT(rec)->done = 1; return TSN2_TRUE; }
  if (tsn2_truthy(d)) { TSN2_IT(rec)->done = 1; return TSN2_TRUE; }
  TsnV v = tsn2_getk(r, tsn2_k_value); if (tsn2_pend) { TSN2_IT(rec)->done = 1; return TSN2_TRUE; }
  tsn2_iter_setcur(rec, v);
  return TSN2_FALSE;
}
// AsyncIteratorClose, first half: true when `return` was called; its result (kept as IterValue) is then awaited
TSN2_FN TsnV tsn2_async_close_start(TsnV rec) {
  if (TSN2_IT(rec)->done) return TSN2_FALSE;
  TSN2_IT(rec)->done = 1;
  if (TSN2_IT(rec)->kind == TSN2_IT_ASYNC_SYNC) { tsn2_iter_close(TSN2_IT(rec)->src); return TSN2_FALSE; }
  TsnV it = TSN2_IT(rec)->src;
  TsnV f = tsn2_getk(it, tsn2_k_return); if (tsn2_pend) return TSN2_FALSE;
  if (tsn2_nullish(f)) return TSN2_FALSE;
  if (!tsn2_isfn(f)) { tsn2_bad_cb(f); return TSN2_FALSE; }
  TsnV r = tsn2_call(f, it, 0, NULL); if (tsn2_pend) return TSN2_FALSE;
  tsn2_iter_setcur(rec, r);
  return TSN2_TRUE;
}
TSN2_FN TsnV tsn2_async_close_start_quiet(TsnV rec) {
  TsnV r = tsn2_async_close_start(rec);
  if (tsn2_pend) { tsn2_catch(); return TSN2_FALSE; }
  return r;
}
TSN2_FN TsnV tsn2_async_close_check(TsnV r) {
  if (!tsn2_isobj(r)) tsn2_iter_result_fail(r);
  return TSN2_UNDEF;
}

// %IteratorPrototype%[Symbol.iterator]: returns this
TSN2_FN TsnV tsn2_iter_self(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) { (void)f; (void)argc; (void)argv; return t; }

// ---- ES2025 Iterator & Iterator.prototype Helpers (ECMA-262 27.1.2 / 27.1.3) ----
#define TSN2_K_ITERHELPER 0x51
enum { TSN2_IH_WRAP = 0, TSN2_IH_MAP, TSN2_IH_FILTER, TSN2_IH_TAKE, TSN2_IH_DROP, TSN2_IH_FLATMAP };
enum { TSN2_IHS_START = 0, TSN2_IHS_YIELD = 1, TSN2_IHS_EXEC = 2, TSN2_IHS_DONE = 3 };
typedef struct {
  TsnHC2 *hc;
  TsnV s0;
  TsnV iter;
  TsnV next_fn;
  TsnV cb;
  TsnV inner_iter;
  TsnV inner_next;
  double counter;
  uint8_t op;
  uint8_t state;
} TsnIterHelper2;
#define TSN2_IH(v) ((TsnIterHelper2 *)tsn2_o(v))
TSN2_FN void tsn2_iterhelper_trace(void *p) {
  TsnIterHelper2 *h = (TsnIterHelper2 *)p;
  tsn2_visit_inline((TsnObj2 *)h, 1);
  tsn2_visit_v(&h->iter);
  tsn2_visit_v(&h->next_fn);
  tsn2_visit_v(&h->cb);
  tsn2_visit_v(&h->inner_iter);
  tsn2_visit_v(&h->inner_next);
}
TSN2_GC_KIND(TSN2_K_ITERHELPER, tsn2_iterhelper_trace)

TSN2_VAR TsnObj2 *tsn2_iterator_proto;
TSN2_VAR TsnObj2 *tsn2_iterhelper_proto;
TSN2_VAR TsnObj2 *tsn2_iterwrap_proto;
TSN2_VAR TsnHC2 *tsn2_iterhelper_root;
TSN2_VAR TsnHC2 *tsn2_iterwrap_root;
TSN2_VAR TsnV tsn2_iterator_ctor;
TSN2_VAR TsnV tsn2_symtag_v;
TSN2_FN TsnV tsn2_iter_result(TsnV v, bool done);   // tsn2_async.h
TSN2_FN void tsn2_def_tag(TsnObj2 *o, const char *tag);   // tsn2_lib2.h
TSN2_FN bool tsn2_setproto(TsnV ov, TsnV pv);   // tsn2_integ.h

// IteratorClose(iterator, ThrowCompletion(saved)): preserves original pending exception
TSN2_FN void tsn2_ih_close_abrupt(TsnV it) {
  TsnV saved = tsn2_catch();
  TsnV m = tsn2_getk(it, tsn2_k_return);
  if (!tsn2_pend && !tsn2_nullish(m) && tsn2_iscallable(m)) tsn2_call(m, it, 0, NULL);
  if (tsn2_pend) tsn2_catch();
  tsn2_exc_val = saved; tsn2_pend = true;
}
// IteratorStepValue(iter, next_fn): true with value in *out; false if done or pending exception
TSN2_FN bool tsn2_ih_step_val(TsnV it, TsnV next_fn, TsnV *out) {
  if (!tsn2_iscallable(next_fn)) { tsn2_bad_cb(next_fn); return false; }
  TsnV r = tsn2_call(next_fn, it, 0, NULL); if (tsn2_pend) return false;
  if (!tsn2_isobj(r)) { tsn2_iter_result_fail(r); return false; }
  TsnV d = tsn2_getk(r, tsn2_k_done); if (tsn2_pend) return false;
  if (tsn2_truthy(d)) return false;
  TsnV v = tsn2_getk(r, tsn2_k_value); if (tsn2_pend) return false;
  *out = v;
  return true;
}
// GetIteratorFlattenable(obj, reject_strings)
TSN2_FN bool tsn2_ih_get_flattenable(TsnV obj, bool reject_strings, TsnV *out_it, TsnV *out_next) {
  if (!tsn2_isobj(obj) && (reject_strings || !tsn2_isstr(obj))) {
    tsn2_raise_type_v("", obj, " is not an object", false);
    return false;
  }
  TsnV m = tsn2_getk(obj, tsn2_k_symiter); if (tsn2_pend) return false;
  TsnV it;
  if (tsn2_nullish(m)) {
    it = obj;
  } else {
    if (!tsn2_iscallable(m)) { tsn2_bad_cb(m); return false; }
    it = tsn2_call(m, obj, 0, NULL); if (tsn2_pend) return false;
  }
  if (!tsn2_isobj(it)) {
    tsn2_raise(1 /* TSN2_E_TYPE */, "Result of the Symbol.iterator method is not an object");
    return false;
  }
  TsnV nf = tsn2_getk(it, tsn2_k_next); if (tsn2_pend) return false;
  *out_it = it; *out_next = nf;
  return true;
}
TSN2_FN TsnV tsn2_ih_new(TsnHC2 *hc, uint8_t op, TsnV iter, TsnV next_fn, TsnV cb, double counter) {
  TsnIterHelper2 *h = (TsnIterHelper2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof *h);
  h->hc = hc; h->s0 = TSN2_UNDEF;
  h->iter = iter; h->next_fn = next_fn; h->cb = cb;
  h->inner_iter = TSN2_UNDEF; h->inner_next = TSN2_UNDEF;
  h->counter = counter; h->op = op; h->state = TSN2_IHS_START;
  return tsn2_ov((TsnObj2 *)h);
}
TSN2_FN bool tsn2_ih_check(TsnV t, bool want_wrap, const char *where) {
  if (tsn2_isobj(t) && tsn2_o(t)->hc->kind == TSN2_K_ITERHELPER && (TSN2_IH(t)->op == TSN2_IH_WRAP) == want_wrap) return true;
  char msg[96]; snprintf(msg, sizeof msg, "Method %s called on incompatible receiver ", where);
  tsn2_raise_type_v(msg, t, "", false);
  return false;
}

// %WrapForValidIteratorPrototype%.next / .return
TSN2_NATIVE(tsn2_iw_next) {
  TSN2_UNUSED;
  if (!tsn2_ih_check(t, true, "%WrapForValidIteratorPrototype%.next")) return TSN2_UNDEF;
  TsnV nf = TSN2_IH(t)->next_fn, it = TSN2_IH(t)->iter;
  if (!tsn2_iscallable(nf)) { tsn2_bad_cb(nf); return TSN2_UNDEF; }
  return tsn2_call(nf, it, 0, NULL);
}
TSN2_NATIVE(tsn2_iw_return) {
  TSN2_UNUSED;
  if (!tsn2_ih_check(t, true, "%WrapForValidIteratorPrototype%.return")) return TSN2_UNDEF;
  TsnV it = TSN2_IH(t)->iter;
  TsnV m = tsn2_getk(it, tsn2_k_return); if (tsn2_pend) return TSN2_UNDEF;
  if (tsn2_nullish(m)) return tsn2_iter_result(TSN2_UNDEF, true);
  if (!tsn2_iscallable(m)) { tsn2_bad_cb(m); return TSN2_UNDEF; }
  return tsn2_call(m, it, 0, NULL);
}

// %IteratorHelperPrototype%.next / .return
TSN2_NATIVE(tsn2_ih_next) {
  TSN2_UNUSED;
  if (!tsn2_ih_check(t, false, "%IteratorHelperPrototype%.next")) return TSN2_UNDEF;
  uint8_t st = TSN2_IH(t)->state;
  if (st == TSN2_IHS_EXEC) { tsn2_raise(1 /* TSN2_E_TYPE */, "Generator is already running"); return TSN2_UNDEF; }
  if (st == TSN2_IHS_DONE) return tsn2_iter_result(TSN2_UNDEF, true);
  TSN2_IH(t)->state = TSN2_IHS_EXEC;
  uint8_t op = TSN2_IH(t)->op;
  TsnV val = TSN2_UNDEF;
  if (op == TSN2_IH_MAP) {
    if (!tsn2_ih_step_val(TSN2_IH(t)->iter, TSN2_IH(t)->next_fn, &val)) {
      TSN2_IH(t)->state = TSN2_IHS_DONE;
      return tsn2_pend ? TSN2_UNDEF : tsn2_iter_result(TSN2_UNDEF, true);
    }
    double c = TSN2_IH(t)->counter; TSN2_IH(t)->counter = c + 1.0;
    TsnV args[2] = { val, tsn2_num(c) };
    TsnV mapped = tsn2_call(TSN2_IH(t)->cb, TSN2_UNDEF, 2, args);
    if (tsn2_pend) { TSN2_IH(t)->state = TSN2_IHS_DONE; tsn2_ih_close_abrupt(TSN2_IH(t)->iter); return TSN2_UNDEF; }
    TSN2_IH(t)->state = TSN2_IHS_YIELD;
    return tsn2_iter_result(mapped, false);
  }
  if (op == TSN2_IH_FILTER) {
    for (;;) {
      if (!tsn2_ih_step_val(TSN2_IH(t)->iter, TSN2_IH(t)->next_fn, &val)) {
        TSN2_IH(t)->state = TSN2_IHS_DONE;
        return tsn2_pend ? TSN2_UNDEF : tsn2_iter_result(TSN2_UNDEF, true);
      }
      double c = TSN2_IH(t)->counter; TSN2_IH(t)->counter = c + 1.0;
      TsnV args[2] = { val, tsn2_num(c) };
      TsnV sel = tsn2_call(TSN2_IH(t)->cb, TSN2_UNDEF, 2, args);
      if (tsn2_pend) { TSN2_IH(t)->state = TSN2_IHS_DONE; tsn2_ih_close_abrupt(TSN2_IH(t)->iter); return TSN2_UNDEF; }
      if (tsn2_truthy(sel)) { TSN2_IH(t)->state = TSN2_IHS_YIELD; return tsn2_iter_result(val, false); }
    }
  }
  if (op == TSN2_IH_TAKE) {
    if (TSN2_IH(t)->counter == 0.0) {
      TSN2_IH(t)->state = TSN2_IHS_DONE;
      tsn2_ih_close_normal(TSN2_IH(t)->iter);
      return tsn2_pend ? TSN2_UNDEF : tsn2_iter_result(TSN2_UNDEF, true);
    }
    if (!isinf(TSN2_IH(t)->counter)) TSN2_IH(t)->counter -= 1.0;
    if (!tsn2_ih_step_val(TSN2_IH(t)->iter, TSN2_IH(t)->next_fn, &val)) {
      TSN2_IH(t)->state = TSN2_IHS_DONE;
      return tsn2_pend ? TSN2_UNDEF : tsn2_iter_result(TSN2_UNDEF, true);
    }
    TSN2_IH(t)->state = TSN2_IHS_YIELD;
    return tsn2_iter_result(val, false);
  }
  if (op == TSN2_IH_DROP) {
    while (TSN2_IH(t)->counter > 0.0) {
      if (!isinf(TSN2_IH(t)->counter)) TSN2_IH(t)->counter -= 1.0;
      TsnV dummy = TSN2_UNDEF;
      if (!tsn2_ih_step_val(TSN2_IH(t)->iter, TSN2_IH(t)->next_fn, &dummy)) {
        TSN2_IH(t)->state = TSN2_IHS_DONE;
        return tsn2_pend ? TSN2_UNDEF : tsn2_iter_result(TSN2_UNDEF, true);
      }
    }
    if (!tsn2_ih_step_val(TSN2_IH(t)->iter, TSN2_IH(t)->next_fn, &val)) {
      TSN2_IH(t)->state = TSN2_IHS_DONE;
      return tsn2_pend ? TSN2_UNDEF : tsn2_iter_result(TSN2_UNDEF, true);
    }
    TSN2_IH(t)->state = TSN2_IHS_YIELD;
    return tsn2_iter_result(val, false);
  }
  // TSN2_IH_FLATMAP
  for (;;) {
    if (TSN2_IH(t)->inner_iter != TSN2_UNDEF) {
      TsnV iv = TSN2_UNDEF;
      if (tsn2_ih_step_val(TSN2_IH(t)->inner_iter, TSN2_IH(t)->inner_next, &iv)) {
        TSN2_IH(t)->state = TSN2_IHS_YIELD;
        return tsn2_iter_result(iv, false);
      }
      TSN2_IH(t)->inner_iter = TSN2_UNDEF; TSN2_IH(t)->inner_next = TSN2_UNDEF;
      if (tsn2_pend) { TSN2_IH(t)->state = TSN2_IHS_DONE; tsn2_ih_close_abrupt(TSN2_IH(t)->iter); return TSN2_UNDEF; }
    }
    if (!tsn2_ih_step_val(TSN2_IH(t)->iter, TSN2_IH(t)->next_fn, &val)) {
      TSN2_IH(t)->state = TSN2_IHS_DONE;
      return tsn2_pend ? TSN2_UNDEF : tsn2_iter_result(TSN2_UNDEF, true);
    }
    double c = TSN2_IH(t)->counter; TSN2_IH(t)->counter = c + 1.0;
    TsnV args[2] = { val, tsn2_num(c) };
    TsnV mapped = tsn2_call(TSN2_IH(t)->cb, TSN2_UNDEF, 2, args);
    if (tsn2_pend) { TSN2_IH(t)->state = TSN2_IHS_DONE; tsn2_ih_close_abrupt(TSN2_IH(t)->iter); return TSN2_UNDEF; }
    TsnV i_it = TSN2_UNDEF, i_nf = TSN2_UNDEF;
    if (!tsn2_ih_get_flattenable(mapped, true, &i_it, &i_nf)) {
      TSN2_IH(t)->state = TSN2_IHS_DONE; tsn2_ih_close_abrupt(TSN2_IH(t)->iter); return TSN2_UNDEF;
    }
    TSN2_IH(t)->inner_iter = i_it; if (tsn2_isheapv(i_it)) tsn2_wb(&TSN2_IH(t)->inner_iter);
    TSN2_IH(t)->inner_next = i_nf; if (tsn2_isheapv(i_nf)) tsn2_wb(&TSN2_IH(t)->inner_next);
  }
}
TSN2_NATIVE(tsn2_ih_return) {
  TSN2_UNUSED;
  if (!tsn2_ih_check(t, false, "%IteratorHelperPrototype%.return")) return TSN2_UNDEF;
  uint8_t st = TSN2_IH(t)->state;
  if (st == TSN2_IHS_EXEC) { tsn2_raise(1 /* TSN2_E_TYPE */, "Generator is already running"); return TSN2_UNDEF; }
  if (st == TSN2_IHS_DONE) return tsn2_iter_result(TSN2_UNDEF, true);
  TSN2_IH(t)->state = TSN2_IHS_EXEC;
  TsnV inner = TSN2_IH(t)->inner_iter;
  TSN2_IH(t)->inner_iter = TSN2_UNDEF; TSN2_IH(t)->inner_next = TSN2_UNDEF;
  if (inner != TSN2_UNDEF) {
    tsn2_ih_close_normal(inner);
    if (tsn2_pend) { TSN2_IH(t)->state = TSN2_IHS_DONE; tsn2_ih_close_abrupt(TSN2_IH(t)->iter); return TSN2_UNDEF; }
  }
  tsn2_ih_close_normal(TSN2_IH(t)->iter);
  TSN2_IH(t)->state = TSN2_IHS_DONE;
  return tsn2_pend ? TSN2_UNDEF : tsn2_iter_result(TSN2_UNDEF, true);
}

// Validate `this` is an Object for Iterator.prototype methods
TSN2_FN bool tsn2_iterp_this(TsnV t, const char *m) {
  if (tsn2_isobj(t)) return true;
  char msg[96]; snprintf(msg, sizeof msg, "Iterator.prototype.%s called on non-object", m);
  tsn2_raise(1 /* TSN2_E_TYPE */, msg);
  return false;
}
// Common lazy callback helper creator (map / filter / flatMap)
TSN2_FN TsnV tsn2_iterp_cb_helper(TsnV t, TsnV fn, uint8_t op, const char *m) {
  if (!tsn2_iterp_this(t, m)) return TSN2_UNDEF;
  if (!tsn2_iscallable(fn)) { tsn2_bad_cb(fn); tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
  TsnV nf = tsn2_getk(t, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_ih_new(tsn2_iterhelper_root, op, t, nf, fn, 0.0);
}
// Common lazy limit helper creator (take / drop)
TSN2_FN TsnV tsn2_iterp_lim_helper(TsnV t, TsnV lim, uint8_t op, const char *m) {
  if (!tsn2_iterp_this(t, m)) return TSN2_UNDEF;
  double num_limit = tsn2_tonum(lim);
  if (tsn2_pend) { tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
  if (num_limit != num_limit) {
    tsn2_raise(2 /* TSN2_E_RANGE */, "limit must be a non-negative integer");
    tsn2_ih_close_abrupt(t);
    return TSN2_UNDEF;
  }
  double int_limit = tsn2_toint_d(num_limit);
  if (int_limit < 0) {
    tsn2_raise(2 /* TSN2_E_RANGE */, "limit must be a non-negative integer");
    tsn2_ih_close_abrupt(t);
    return TSN2_UNDEF;
  }
  TsnV nf = tsn2_getk(t, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_ih_new(tsn2_iterhelper_root, op, t, nf, TSN2_UNDEF, int_limit);
}

TSN2_NATIVE(tsn2_iterp_map) { TSN2_UNUSED; return tsn2_iterp_cb_helper(t, TSN2_ARG(0), TSN2_IH_MAP, "map"); }
TSN2_NATIVE(tsn2_iterp_filter) { TSN2_UNUSED; return tsn2_iterp_cb_helper(t, TSN2_ARG(0), TSN2_IH_FILTER, "filter"); }
TSN2_NATIVE(tsn2_iterp_flatmap) { TSN2_UNUSED; return tsn2_iterp_cb_helper(t, TSN2_ARG(0), TSN2_IH_FLATMAP, "flatMap"); }
TSN2_NATIVE(tsn2_iterp_take) { TSN2_UNUSED; return tsn2_iterp_lim_helper(t, TSN2_ARG(0), TSN2_IH_TAKE, "take"); }
TSN2_NATIVE(tsn2_iterp_drop) { TSN2_UNUSED; return tsn2_iterp_lim_helper(t, TSN2_ARG(0), TSN2_IH_DROP, "drop"); }

TSN2_NATIVE(tsn2_iterp_toarray) {
  TSN2_UNUSED;
  if (!tsn2_iterp_this(t, "toArray")) return TSN2_UNDEF;
  TsnV nf = tsn2_getk(t, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
  TsnV arr = tsn2_new_arr(0, NULL);
  TsnV val = TSN2_UNDEF;
  while (tsn2_ih_step_val(t, nf, &val)) tsn2_arr_push1(arr, val);
  return tsn2_pend ? TSN2_UNDEF : arr;
}
TSN2_NATIVE(tsn2_iterp_foreach) {
  TSN2_UNUSED;
  if (!tsn2_iterp_this(t, "forEach")) return TSN2_UNDEF;
  TsnV fn = TSN2_ARG(0);
  if (!tsn2_iscallable(fn)) { tsn2_bad_cb(fn); tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
  TsnV nf = tsn2_getk(t, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
  double c = 0.0; TsnV val = TSN2_UNDEF;
  while (tsn2_ih_step_val(t, nf, &val)) {
    TsnV args[2] = { val, tsn2_num(c) }; c += 1.0;
    tsn2_call(fn, TSN2_UNDEF, 2, args);
    if (tsn2_pend) { tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
  }
  return TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_iterp_some) {
  TSN2_UNUSED;
  if (!tsn2_iterp_this(t, "some")) return TSN2_UNDEF;
  TsnV fn = TSN2_ARG(0);
  if (!tsn2_iscallable(fn)) { tsn2_bad_cb(fn); tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
  TsnV nf = tsn2_getk(t, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
  double c = 0.0; TsnV val = TSN2_UNDEF;
  while (tsn2_ih_step_val(t, nf, &val)) {
    TsnV args[2] = { val, tsn2_num(c) }; c += 1.0;
    TsnV r = tsn2_call(fn, TSN2_UNDEF, 2, args);
    if (tsn2_pend) { tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
    if (tsn2_truthy(r)) { tsn2_ih_close_normal(t); return tsn2_pend ? TSN2_UNDEF : TSN2_TRUE; }
  }
  return tsn2_pend ? TSN2_UNDEF : TSN2_FALSE;
}
TSN2_NATIVE(tsn2_iterp_every) {
  TSN2_UNUSED;
  if (!tsn2_iterp_this(t, "every")) return TSN2_UNDEF;
  TsnV fn = TSN2_ARG(0);
  if (!tsn2_iscallable(fn)) { tsn2_bad_cb(fn); tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
  TsnV nf = tsn2_getk(t, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
  double c = 0.0; TsnV val = TSN2_UNDEF;
  while (tsn2_ih_step_val(t, nf, &val)) {
    TsnV args[2] = { val, tsn2_num(c) }; c += 1.0;
    TsnV r = tsn2_call(fn, TSN2_UNDEF, 2, args);
    if (tsn2_pend) { tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
    if (!tsn2_truthy(r)) { tsn2_ih_close_normal(t); return tsn2_pend ? TSN2_UNDEF : TSN2_FALSE; }
  }
  return tsn2_pend ? TSN2_UNDEF : TSN2_TRUE;
}
TSN2_NATIVE(tsn2_iterp_find) {
  TSN2_UNUSED;
  if (!tsn2_iterp_this(t, "find")) return TSN2_UNDEF;
  TsnV fn = TSN2_ARG(0);
  if (!tsn2_iscallable(fn)) { tsn2_bad_cb(fn); tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
  TsnV nf = tsn2_getk(t, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
  double c = 0.0; TsnV val = TSN2_UNDEF;
  while (tsn2_ih_step_val(t, nf, &val)) {
    TsnV args[2] = { val, tsn2_num(c) }; c += 1.0;
    TsnV r = tsn2_call(fn, TSN2_UNDEF, 2, args);
    if (tsn2_pend) { tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
    if (tsn2_truthy(r)) { tsn2_ih_close_normal(t); return tsn2_pend ? TSN2_UNDEF : val; }
  }
  return TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_iterp_reduce) {
  TSN2_UNUSED;
  if (!tsn2_iterp_this(t, "reduce")) return TSN2_UNDEF;
  TsnV fn = TSN2_ARG(0);
  if (!tsn2_iscallable(fn)) { tsn2_bad_cb(fn); tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
  TsnV nf = tsn2_getk(t, tsn2_k_next); if (tsn2_pend) return TSN2_UNDEF;
  TsnV acc = TSN2_UNDEF; double c = 0.0;
  if (argc < 2) {
    if (!tsn2_ih_step_val(t, nf, &acc)) {
      if (!tsn2_pend) tsn2_raise(1 /* TSN2_E_TYPE */, "Reduce of empty iterator with no initial value");
      return TSN2_UNDEF;
    }
    c = 1.0;
  } else {
    acc = argv[1];
  }
  TsnV val = TSN2_UNDEF;
  while (tsn2_ih_step_val(t, nf, &val)) {
    TsnV args[3] = { acc, val, tsn2_num(c) }; c += 1.0;
    acc = tsn2_call(fn, TSN2_UNDEF, 3, args);
    if (tsn2_pend) { tsn2_ih_close_abrupt(t); return TSN2_UNDEF; }
  }
  return tsn2_pend ? TSN2_UNDEF : acc;
}

TSN2_NATIVE(tsn2_iterator_from) {
  TSN2_UNUSED;
  TsnV it = TSN2_UNDEF, nf = TSN2_UNDEF;
  if (!tsn2_ih_get_flattenable(TSN2_ARG(0), false, &it, &nf)) return TSN2_UNDEF;
  if (tsn2_ordinary_hasinst(it, tsn2_iterator_ctor)) return it;
  return tsn2_ih_new(tsn2_iterwrap_root, TSN2_IH_WRAP, it, nf, TSN2_UNDEF, 0.0);
}
TSN2_NATIVE(tsn2_iterator_call) {
  TSN2_UNUSED;
  tsn2_raise(1 /* TSN2_E_TYPE */, "Constructor Iterator requires 'new'");
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_iterator_ctor_fn(struct TsnFn2 *self, int argc, const TsnV *argv, TsnV nt) {
  (void)self; (void)argc; (void)argv;
  if (nt == TSN2_UNDEF || nt == tsn2_iterator_ctor) {
    tsn2_raise(1 /* TSN2_E_TYPE */, "Abstract class Iterator not directly constructable");
    return TSN2_UNDEF;
  }
  TsnObj2 *proto = tsn2_proto_from_ctor(nt, tsn2_iterator_proto);
  if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_ov(tsn2_obj_alloc(tsn2_hc_proot(4, TSN2_K_PLAIN, proto)));
}
TSN2_FN TsnV tsn2_iterp_ignore_set(TsnV t, TsnStr2 *k, TsnV v) {
  if (!tsn2_isobj(t)) { tsn2_raise(1 /* TSN2_E_TYPE */, "Cannot assign property on non-object"); return TSN2_UNDEF; }
  if (tsn2_o(t) == tsn2_iterator_proto) { tsn2_raise(1 /* TSN2_E_TYPE */, "Cannot assign to read only property of Iterator.prototype"); return TSN2_UNDEF; }
  if (tsn2_o(t)->hc->kind != TSN2_K_PROXY && tsn2_hc_find(tsn2_o(t)->hc, k) < 0) {
    if (tsn2_o(t)->hc->oflags & TSN2_HC_NOEXT) { tsn2_raise(1 /* TSN2_E_TYPE */, "Cannot add property, object is not extensible"); return TSN2_UNDEF; }
    tsn2_def_own(t, k, v, 0);
  } else {
    TsnIC2 ic = {0};
    tsn2_set_wb(t, k, v, &ic);
  }
  return TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_iterp_ctor_get) { TSN2_UNUSED; return tsn2_iterator_ctor; }
TSN2_NATIVE(tsn2_iterp_ctor_set) { TSN2_UNUSED; return tsn2_iterp_ignore_set(t, tsn2_iname("constructor"), TSN2_ARG(0)); }
TSN2_NATIVE(tsn2_iterp_tag_get) { TSN2_UNUSED; return tsn2_cs("Iterator"); }
TSN2_NATIVE(tsn2_iterp_tag_set) { TSN2_UNUSED; return tsn2_iterp_ignore_set(t, tsn2_sym(tsn2_symtag_v), TSN2_ARG(0)); }

// %IteratorPrototype%: the prototype of the built-in iterators' prototypes (undici takes it from an array's iterator)
TSN2_FN void tsn2_iterator_proto_init(TsnObj2 *arriter) {   // called by tsn2_lib2_init
  tsn2_iterator_proto = tsn2_new_plain(16); tsn2_gc_root_obj(&tsn2_iterator_proto); tsn2_mark_builtin(tsn2_iterator_proto);
  tsn2_iterator_ctor = tsn2_native_ctor("Iterator", tsn2_iterator_call, tsn2_iterator_ctor_fn); tsn2_gc_root(&tsn2_iterator_ctor);
  tsn2_defv(tsn2_o(tsn2_iterator_ctor), "prototype", tsn2_ov(tsn2_iterator_proto), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defn_over(tsn2_o(tsn2_iterator_ctor), "from", tsn2_iterator_from);
  tsn2_defv(tsn2_global, "Iterator", tsn2_iterator_ctor, TSN2_A_NOENUM);
  // Iterator.prototype properties in V8 order (tsn2_v8keys.h)
  tsn2_obj_addkey_ap(tsn2_iterator_proto, tsn2_iname("constructor"),
                     tsn2_acc_new(tsn2_closure(tsn2_iterp_ctor_get, "get constructor", 0, NULL),
                                  tsn2_closure(tsn2_iterp_ctor_set, "set constructor", 0, NULL)),
                     TSN2_A_ACC | TSN2_A_NOENUM);
  tsn2_defn_over(tsn2_iterator_proto, "reduce", tsn2_iterp_reduce);
  tsn2_defn_over(tsn2_iterator_proto, "toArray", tsn2_iterp_toarray);
  tsn2_defn_over(tsn2_iterator_proto, "forEach", tsn2_iterp_foreach);
  tsn2_defn_over(tsn2_iterator_proto, "some", tsn2_iterp_some);
  tsn2_defn_over(tsn2_iterator_proto, "every", tsn2_iterp_every);
  tsn2_defn_over(tsn2_iterator_proto, "find", tsn2_iterp_find);
  tsn2_defn_over(tsn2_iterator_proto, "map", tsn2_iterp_map);
  tsn2_defn_over(tsn2_iterator_proto, "filter", tsn2_iterp_filter);
  tsn2_defn_over(tsn2_iterator_proto, "take", tsn2_iterp_take);
  tsn2_defn_over(tsn2_iterator_proto, "drop", tsn2_iterp_drop);
  tsn2_defn_over(tsn2_iterator_proto, "flatMap", tsn2_iterp_flatmap);
  tsn2_obj_addkey_ap(tsn2_iterator_proto, tsn2_k_symiter, tsn2_closure(tsn2_iter_self, "[Symbol.iterator]", 0, NULL), TSN2_A_NOENUM);
  tsn2_obj_addkey_ap(tsn2_iterator_proto, tsn2_sym(tsn2_symtag_v),
                     tsn2_acc_new(tsn2_closure(tsn2_iterp_tag_get, "get [Symbol.toStringTag]", 0, NULL),
                                  tsn2_closure(tsn2_iterp_tag_set, "set [Symbol.toStringTag]", 0, NULL)),
                     TSN2_A_ACC | TSN2_A_NOENUM);
  // %IteratorHelperPrototype%
  tsn2_iterhelper_proto = tsn2_new_plain(4); tsn2_gc_root_obj(&tsn2_iterhelper_proto); tsn2_mark_builtin(tsn2_iterhelper_proto);
  tsn2_setproto(tsn2_ov(tsn2_iterhelper_proto), tsn2_ov(tsn2_iterator_proto));
  tsn2_defn_over(tsn2_iterhelper_proto, "next", tsn2_ih_next);
  tsn2_defn_over(tsn2_iterhelper_proto, "return", tsn2_ih_return);
  tsn2_def_tag(tsn2_iterhelper_proto, "Iterator Helper");
  tsn2_iterhelper_root = tsn2_hc_newroot(1, TSN2_K_ITERHELPER, tsn2_iterhelper_proto);
  // %WrapForValidIteratorPrototype%
  tsn2_iterwrap_proto = tsn2_new_plain(4); tsn2_gc_root_obj(&tsn2_iterwrap_proto); tsn2_mark_builtin(tsn2_iterwrap_proto);
  tsn2_setproto(tsn2_ov(tsn2_iterwrap_proto), tsn2_ov(tsn2_iterator_proto));
  tsn2_defn_over(tsn2_iterwrap_proto, "next", tsn2_iw_next);
  tsn2_defn_over(tsn2_iterwrap_proto, "return", tsn2_iw_return);
  tsn2_iterwrap_root = tsn2_hc_newroot(1, TSN2_K_ITERHELPER, tsn2_iterwrap_proto);
  // Link built-in iterator prototypes -> %IteratorPrototype%
  tsn2_setproto(tsn2_ov(arriter), tsn2_ov(tsn2_iterator_proto));
  tsn2_setproto(tsn2_ov(tsn2_colliter_proto), tsn2_ov(tsn2_iterator_proto));
  tsn2_setproto(tsn2_ov(tsn2_setiter_proto), tsn2_ov(tsn2_iterator_proto));
  tsn2_setproto(tsn2_ov(tsn2_reiter_proto), tsn2_ov(tsn2_iterator_proto));
  // The iterator inherits @@iterator from %IteratorPrototype% and next from its own prototype.
  // Remember both initial layouts and functions for the stack iterator guard.
  TsnObj2 *q = tsn2_iterator_proto;
  int i = tsn2_hc_find(q->hc, tsn2_k_symiter);
  if (i < 0 || (q->hc->oflags & TSN2_HC_DICT) || q->hc->nkeys > q->hc->cap ||
      (tsn2_hc_attr(q->hc, (uint32_t)i) & TSN2_A_ACC)) return;
  for (int map = 0; map < 2; map++) {
    TsnObj2 *p = map ? tsn2_colliter_proto : tsn2_setiter_proto;
    TsnHC2 *h = p->hc;
    if (h->proto != q || (h->oflags & TSN2_HC_DICT) || h->nkeys > h->cap || tsn2_hc_find(h, tsn2_k_symiter) >= 0) continue;
    int j = tsn2_hc_find(h, tsn2_k_next);
    if (j < 0 || (tsn2_hc_attr(h, (uint32_t)j) & TSN2_A_ACC)) continue;
    TsnIterMethods2 *m = &tsn2_coll_methods[map];
    *m = (TsnIterMethods2){ h, q->hc, (uint32_t)i, (uint32_t)j, q->s[i], p->s[j] };
    tsn2_gc_root(&m->iter_fn);
    tsn2_gc_root(&m->next_fn);
  }
}

TSN2_FN TSN2_RCOLD void tsn2_iter_lib_init(void) {
  TsnV sc = tsn2_getc(tsn2_ov(tsn2_global), "Symbol");
  tsn2_symiter_v = tsn2_getc(sc, "iterator"); tsn2_gc_root(&tsn2_symiter_v);
  tsn2_hasinst_sym = tsn2_getc(sc, "hasInstance"); tsn2_gc_root(&tsn2_hasinst_sym); tsn2_hasinst_init(); tsn2_fn_setlen((TsnFn2 *)tsn2_o(tsn2_hasinst_fn), 1);   // instanceof (tsn2_class.h)
  tsn2_symasynciter_v = tsn2_getc(sc, "asyncIterator"); tsn2_gc_root(&tsn2_symasynciter_v);
  tsn2_symtag_v = tsn2_getc(sc, "toStringTag"); tsn2_gc_root(&tsn2_symtag_v);
  tsn2_k_next = tsn2_iname("next"); tsn2_k_done = tsn2_iname("done");
  tsn2_k_value = tsn2_iname("value"); tsn2_k_return = tsn2_iname("return"); tsn2_k_throw = tsn2_iname("throw");
}
// called at the end of tsn2_init_async with the generator, async generator and array-iterator prototypes
TSN2_VAR TsnObj2 *tsn2_asynciter_proto; TSN2_VAR TsnObj2 *tsn2_gen_protos[2]; TSN2_VAR TsnObj2 *tsn2_genfn_protos[2];
TSN2_FN void tsn2_iter_protos_init(TsnObj2 *gp, TsnObj2 *ap, TsnObj2 *ip) {
  TsnV self = tsn2_closure(tsn2_iter_self, "[Symbol.iterator]", 0, NULL);
  tsn2_obj_addkey_ap(gp, tsn2_k_symiter, self, TSN2_A_NOENUM);
  tsn2_obj_addkey_ap(ip, tsn2_k_symiter, self, TSN2_A_NOENUM);
  tsn2_setproto(tsn2_ov(gp), tsn2_ov(tsn2_iterator_proto)); tsn2_setproto(tsn2_ov(ip), tsn2_ov(tsn2_iterator_proto));
  // %AsyncIteratorPrototype%: the prototype of the async generators' prototype, it holds [Symbol.asyncIterator]
  TsnObj2 *aip = tsn2_new_plain(2); tsn2_asynciter_proto = aip; tsn2_gc_root_obj(&tsn2_asynciter_proto);
  tsn2_obj_addkey_ap(aip, tsn2_k_symasynciter, tsn2_closure(tsn2_iter_self, "[Symbol.asyncIterator]", 0, NULL), TSN2_A_NOENUM);
  tsn2_setproto(tsn2_ov(ap), tsn2_ov(tsn2_asynciter_proto));
  tsn2_gen_protos[0] = gp; tsn2_gen_protos[1] = ap; tsn2_gc_root_obj(&tsn2_gen_protos[0]); tsn2_gc_root_obj(&tsn2_gen_protos[1]);
  // @@toStringTag (tsn2_init_async runs after tsn2_lib2_init, which tags the others)
  tsn2_def_tag(gp, "Generator"); tsn2_def_tag(ap, "AsyncGenerator");
  for (int k = 0; k < 3; k++) tsn2_fnkind_hc(k == 0 ? TSN2_FN_GEN : k == 1 ? TSN2_FN_GEN | TSN2_FN_AGEN : TSN2_FN_ASYNC);   // made before the built-ins are sealed
}
// %GeneratorFunction.prototype% / %AsyncGeneratorFunction.prototype% / %AsyncFunction.prototype% (k 0 / 1 / 2; made at start-up,
// tsn2_iter_protos_init), each with its constructor (%GeneratorFunction% ...: code from strings, refused like Function)
// and @@toStringTag; the generator ones hold `prototype` (the generators' prototype, whose `constructor` they are)
TSN2_VAR TsnObj2 *tsn2_asyncfn_proto; TSN2_VAR TsnHC2 *tsn2_fnkind_hcs[3];
TSN2_NATIVE(tsn2_function_call);   // tsn2_lib.h
TSN2_FN TsnV tsn2_function_ctor(struct TsnFn2 *self, int argc, const TsnV *argv, TsnV nt);
TSN2_FN TsnV tsn2_fnkind_proto(int k);
TSN2_FN TsnV tsn2_genfn_proto(bool async) { return tsn2_fnkind_proto(async ? 1 : 0); }
TSN2_FN TsnV tsn2_fnkind_proto(int k) {
  TsnObj2 **slot = k == 2 ? &tsn2_asyncfn_proto : &tsn2_genfn_protos[k];
  if (!*slot) {
    static const char *names[3] = { "GeneratorFunction", "AsyncGeneratorFunction", "AsyncFunction" };
    *slot = tsn2_obj_alloc(tsn2_hc_newroot(4, TSN2_K_PLAIN, tsn2_function_proto)); tsn2_gc_root_obj(slot);
    TsnV c = tsn2_native_ctor(names[k], tsn2_function_call, tsn2_function_ctor);
    tsn2_fn_setlen((TsnFn2 *)tsn2_o(c), 1);
    tsn2_setproto(c, tsn2_getc(tsn2_ov(tsn2_global), "Function"));
    tsn2_defv(tsn2_o(c), "prototype", tsn2_ov(*slot), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
    tsn2_defv(*slot, "constructor", c, TSN2_A_NOENUM | TSN2_A_RO);
    if (k < 2) {
      // (not tsn2_defv: that would mark the generators' prototype a sealed built-in, and programs patch its next)
      tsn2_obj_addkey_ap(*slot, tsn2_iname("prototype"), tsn2_ov(tsn2_gen_protos[k]), TSN2_A_NOENUM | TSN2_A_RO);
      tsn2_defv(tsn2_gen_protos[k], "constructor", tsn2_ov(*slot), TSN2_A_NOENUM | TSN2_A_RO);
    }
    tsn2_def_tag(*slot, names[k]);
  }
  return tsn2_ov(*slot);
}
// the class of a new async / generator / async generator function object (tsn2_closure_u)
TSN2_FN TsnHC2 *tsn2_fnkind_hc(uint32_t flags) {
  int k = flags & TSN2_FN_AGEN ? 1 : flags & TSN2_FN_GEN ? 0 : 2;
  if (!tsn2_fnkind_hcs[k]) { tsn2_fnkind_hcs[k] = tsn2_hc_proot(1, TSN2_K_FUNC, tsn2_o(tsn2_fnkind_proto(k))); }
  return tsn2_fnkind_hcs[k];
}
#endif
