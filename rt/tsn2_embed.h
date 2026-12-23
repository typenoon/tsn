// One statically linked runtime per process. The host owns the outermost
// catch, the lifetime of callback data, and the decision to pump another turn.
#ifndef TSN2_EMBED_H
#define TSN2_EMBED_H
#ifdef TSN2_MULTI
#error "TSN2_EMBED requires a single translation unit"
#endif

TSN2_VAR bool tsn2_embed_busy;
TSN2_VAR __thread bool tsn2_embed_owner;
TSN2_VAR unsigned tsn2_embed_state;  // 0 fresh, 1 open, 2 permanently closed
TSN2_VAR bool tsn2_embed_first;

// Call in the public wrapper before touching *any* runtime state. No lock is
// held by a rejected call, even when a host callback tries to reenter.
TSN2_FN bool tsn2_embed_enter(void *frame, bool init) {
  bool expected = false;
  if (!frame || !__atomic_compare_exchange_n(&tsn2_embed_busy, &expected, true, false, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED))
    return false;
  if (init ? tsn2_embed_state != 0 : (tsn2_embed_state != 1 || !tsn2_embed_owner)) {
    __atomic_clear(&tsn2_embed_busy, __ATOMIC_RELEASE);
    return false;
  }
  if (init) {
    tsn2_embed_state = 1;
    tsn2_embed_owner = tsn2_embed_first = true;
  }
  // The host's previous frame may be gone. Persistent values must be in
  // static slots or registered roots, never in the caller's stack or heap.
  tsn2_gc.stack_base = (char *)frame;
  return true;
}

// One non-waiting turn. The budget limits dispatches, not time spent inside
// user code. On an exception leave all unstarted work rooted for the next turn.
TSN2_FN bool tsn2_embed_step(void) {
  tsn2_embed_budget = 1024;
  if (tsn2_embed_first) {
    tsn2_embed_first = false;
    tsn2_gc_turns_on();
    tsn2_embed_resume_mq = tsn2_esm;
  }
  if (tsn2_embed_resume_mq) {
    tsn2_embed_resume_mq = false;
    tsn2_run_microtasks();
  }
  if (!tsn2_embed_yield()) tsn2_ticks_and_rejections();
  if (!tsn2_loop_start_ns) tsn2_loop_start_ns = tsn2_loop_ns();
  tsn2_gc_timers();
  if (!tsn2_embed_yield()) tsn2_run_timers();
  if (tsn2_tlist_dead) tsn2_tlist_del(NULL);
  // Only process the initial prefix. A callback can append, reallocate, or
  // cancel another immediate. Keep the queue visible to tsn2_async_trace.
  uint32_t done = 0, end = tsn2_nimms;
  while (done < end && !tsn2_embed_yield()) {
    TsnTimer2 *t = tsn2_imms[done++];
    if (!t->active) continue;
    tsn2_embed_budget--;
    t->active = false;
    tsn2_actx = t->actx;
    tsn2_call(t->fn, t->obj, t->argc, t->argv);
    tsn2_actx = TSN2_UNDEF;
    if (!tsn2_embed_yield()) tsn2_ticks_and_rejections();
  }
  if (done) {
    tsn2_nimms -= done;
    memmove(tsn2_imms, tsn2_imms + done, sizeof(*tsn2_imms) * tsn2_nimms);
  }
  tsn2_gc_timers();
  return tsn2_mq_head != tsn2_mq_tail || tsn2_tq_head != tsn2_tq_tail || tsn2_nunh || tsn2_timers_alive();
}

// Terminal teardown, including a failed initializer. Do not invoke JS here.
// Intern tables, hidden classes and native caches have process lifetime; this
// releases the GC reservations and work queues, but cannot reset a program.
TSN2_FN void tsn2_embed_dispose(void) {
  if (tsn2_on) tsn2_flush();
  while (tsn2_tq_head != tsn2_tq_tail) {
    TsnTickEnt2 *e = &tsn2_tq[tsn2_tq_head++ & (tsn2_tq_cap - 1)];
    if (e->argc > 3) free(e->argv);
  }
  free(tsn2_tq); free(tsn2_mq); free(tsn2_unhandled);
  for (uint32_t i = 0; i < tsn2_ntlists; i++) free(tsn2_tlists[i]);
  tsn2_ntlists = 0;
  tsn2_tlist_del(NULL);
  free(tsn2_tlists); free(tsn2_timers); free(tsn2_imms);
  TsnGc2 *g = &tsn2_gc;
  if (g->inited) {
    munmap(g->lo, TSN2_HEAP_RESERVE);
    munmap(g->cards, TSN2_HEAP_RESERVE >> TSN2_CARD_SHIFT);
    munmap(g->starts, TSN2_HEAP_RESERVE >> 6);
    munmap(g->ymap, TSN2_HEAP_RESERVE >> 12);
    if (g->nlo) {
      munmap(g->nlo, g->nreserve);
      munmap(g->npage, g->nnpages);
      munmap(g->nstarts, g->nreserve >> 6);
    }
    if (tsn2_live) munmap(tsn2_live, TSN2_HEAP_RESERVE >> 7);
  }
  free(g->nruns); free(g->ncons); free(g->pinned); free(g->pinned_refs); free(g->pinned_cons);
  free(g->dcards); free(g->young); free(g->roots); free(g->oroots); free(g->tracers);
  free(g->weak); free(g->grey); free(tsn2_npin_v);
  memset(g, 0, sizeof(*g));
}

// Every successful enter has one leave, after copying results/errors to the
// host. No longjmp across host frames or over the cleanup of temporary roots.
TSN2_FN void tsn2_embed_leave(bool closing) {
  tsn2_pend = false;
  tsn2_exc_val = tsn2_actx = TSN2_UNDEF;
  tsn2_fix_err = NULL;
  tsn2_fix_suffix = NULL;
  tsn2_new_loc = NULL;
  if (closing) {
    tsn2_embed_state = 2;
    tsn2_embed_dispose();
  } else if (!tsn2_nursery_max) {
    // Count only calls that allocate. Extra empty steps between frames
    // must not dilute the signal from an allocation-heavy export.
    uint64_t total = tsn2_gc_total();
    if (total != tsn2_embed_last_total && tsn2_embed_entries < UINT32_MAX)
      tsn2_embed_entries++;
    tsn2_embed_last_total = total;
  }
  tsn2_gc.stack_base = NULL;
  __atomic_clear(&tsn2_embed_busy, __ATOMIC_RELEASE);
}
#endif
