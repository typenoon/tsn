// tsn2_exc.h — exceptions for the v2 runtime (docs/design-v2-ir.md decision §8.1). Included at the end of tsn2.h.
//
// Throwing sets a thread-global pending-exception flag and value; generated code checks the flag after every operation
// that may throw and follows the operation's exception edge (a handler block, or return from the function). Natives that
// call back into JS check the flag after each call and return at once. No setjmp/longjmp.
//
// Error objects are w-v2lib's (tsn2_err.h); this file gives them their creation location (TsnErr2.loc: the `new` site,
// or the operation that raised a runtime error), which Node's uncaught-exception header shows.
#ifndef TSN2_EXC_H
#define TSN2_EXC_H

// TsnLoc2: a source location, decoded by tsn2_loc_info (tsn2_srcpos.h): the module's file path (Node maps locations
// through the TypeScript transform's source map), 1-based line and column, the callee as V8 prints it ("" when the location
// is not a call), the enclosing function's name ("" for the module body / anonymous functions); its line's text as Node
// shows it (TypeScript syntax blanked) is tsn2_line_text(url, line).

// GC: the pending exception (tsn2_exc_val) and the other statics here are scanned with the program's static data; the
// async runtime keeps its state in GC blocks (tsn2_async.h, docs/REPORT-v2gc.md "async").

enum { TSN2_E_ERROR, TSN2_E_TYPE, TSN2_E_RANGE, TSN2_E_SYNTAX, TSN2_E_REFERENCE, TSN2_E_EVAL, TSN2_E_URI, TSN2_E_AGG, TSN2_E_N };

static inline bool tsn2_iserr(TsnV v) { return tsn2_isobj(v) && tsn2_o(v)->hc->kind == TSN2_K_ERROR; }
static inline const TsnLoc2 **tsn2_err_locp(TsnObj2 *o) { return &((TsnErr2 *)o)->loc; }
TSN2_FN const TsnLoc2 *tsn2_err_resolve_loc(const TsnErr2 *e);

TSN2_FN TsnStr2 *tsn2_k(const char *s) { return tsn2_iname(s); }
TSN2_FN TsnV tsn2_cstr(const char *s) { return tsn2_sv(tsn2_str_utf8(s, strlen(s))); }
TSN2_FN void tsn2_bstr(TsnBuf2 *b, TsnStr2 *s) { tsn2_str_utf8out(b, s); }
// own data property (create or overwrite)
TSN2_FN void tsn2_put(TsnObj2 *o, const char *k, TsnV v) {
  TsnStr2 *key = tsn2_k(k); int i = tsn2_hc_find(o->hc, key);
  if (i < 0) tsn2_obj_addkey(tsn2_ov(o), key, v); else { TsnV *sl = tsn2_slot(o, (uint32_t)i); *sl = v; tsn2_wb(sl); }
}
// own non-enumerable data property (built-ins' properties)
TSN2_FN void tsn2_put_hidden(TsnObj2 *o, const char *k, TsnV v) {
  TsnStr2 *key = tsn2_k(k); int i = tsn2_hc_find(o->hc, key);
  if (i < 0) tsn2_obj_addkey_a(tsn2_ov(o), key, v, TSN2_A_NOENUM); else { TsnV *sl = tsn2_slot(o, (uint32_t)i); *sl = v; tsn2_wb(sl); }
}
TSN2_FN TsnV tsn2_native(const char *name, TsnCode2 code) { return tsn2_closure(code, name, 0, NULL); }
// util.inspect of v into b (strings raw when raw_str: Node's noSideEffectsToString)
TSN2_FN void tsn2_inspect_buf(TsnBuf2 *b, TsnV v, bool raw_str) {
  if (raw_str && tsn2_isstr(v)) { tsn2_bstr(b, tsn2_s(v)); return; }
  TsnSB2 sb = {0}; tsn2_inspect_into(&sb, v, 2, false); tsn2_bstr(b, tsn2_sb_done(&sb));
}

// a new error of kind k with message msg (no location yet)
TSN2_FN TsnV tsn2_new_error(int k, const char *msg) {
  tsn2_new_loc = NULL;
  TsnV m = tsn2_cstr(msg);
  return tsn2_err_make(tsn2_err_protos[k], 1, &m);
}

// new XError(message, options) of kind k created at loc (the runtime's own errors; rt/tsn2_node.h)
TSN2_FN TsnV tsn2_mk_error(int k, TsnV msg, TsnV opts, const TsnLoc2 *loc) {
  TsnV args[2] = { msg, opts };
  tsn2_new_loc = loc;
  return tsn2_err_make(tsn2_err_protos[k], 2, args);
}

// ---- raising ----
TSN2_FN void tsn2_throw(TsnV v, const TsnLoc2 *loc) {
  tsn2_pend = true; tsn2_exc_val = v;
  if (loc && tsn2_iserr(v) && !*tsn2_err_locp(tsn2_o(v))) *tsn2_err_locp(tsn2_o(v)) = loc;
}
static inline void tsn2_rethrow(TsnV v) { tsn2_pend = true; tsn2_exc_val = v; }
static inline TsnV tsn2_catch(void) { tsn2_pend = false; return tsn2_exc_val; }
// a built-in v2 does not implement yet (tsn2_str.h): an Error with code ERR_TSN_UNSUPPORTED, thrown where the built-in was
// called. Nothing is printed unless asked for (TSN_V2_UNSUPPORTED_STACK=1, or TSN_TRACE_UNSUPPORTED=1 for the line alone): a
// refusal the program catches is silent, as a library's probe of an optional feature expects, and one it does not catch is a
// normal uncaught error with this message on stderr. The line (once per distinct refusal) names the operation.
TSN2_FNS TsnV tsn2_unsup(const char *what) {
  if (tsn2_unsupported_hook || getenv("TSN_TRACE_UNSUPPORTED")) {
    static char **seen; static size_t n;
    size_t k = 0;
    while (k < n && strcmp(seen[k], what)) k++;
    if (k == n) {
      seen = (char **)realloc(seen, sizeof *seen * (n + 1)); seen[n++] = strdup(what);
      tsn2_flush();
      fprintf(stderr, "v2: %s not supported yet\n", what);
      if (tsn2_unsupported_hook) tsn2_unsupported_hook();
    }
  }
  size_t z = strlen(what) + 32; char *m = (char *)malloc(z);
  snprintf(m, z, "v2: %s not supported yet", what);
  TsnV e = tsn2_new_error(TSN2_E_ERROR, m);
  free(m);
  tsn2_put(tsn2_o(e), "code", tsn2_cstr("ERR_TSN_UNSUPPORTED"));
  tsn2_rethrow(e);
  return TSN2_UNDEF;
}
// an error raised by the runtime: the first check point that sees it gives it its location (and the callee text for
// "x is not a function": V8 names the expression, which only the call site knows)
TSN2_VAR TsnObj2 *tsn2_fix_err; TSN2_VAR const char *tsn2_fix_suffix;
TSN2_FN void tsn2_raise(int kind, const char *msg) {
  TsnV e = tsn2_new_error(kind, msg);
  tsn2_fix_err = NULL;
  tsn2_throw(e, NULL);
}
// a write to a getter-only property of a function: a TypeError whose text V8 builds from the function's source text, which
// the program does not keep. The throw and `instanceof TypeError` work; reading the message says not supported.
TSN2_NATIVE(tsn2_getter_only_fn_msg) { TSN2_UNUSED; return tsn2_unsup("the TypeError text of a write to a getter-only property of a function (it quotes the function's source)"); }
TSN2_FN void tsn2_throw_getter_only_fn(void) {
  TsnV e = tsn2_new_error(1, "");
  tsn2_def_getter(e, tsn2_sv(tsn2_k_message), tsn2_native("message", tsn2_getter_only_fn_msg));
  tsn2_fix_err = NULL;
  tsn2_throw(e, NULL);
}
TSN2_FN void tsn2_raise_callee(const char *what, const char *suffix) {
  char *m = (char *)malloc(strlen(what) + strlen(suffix) + 1); strcpy(m, what); strcat(m, suffix);
  tsn2_raise(TSN2_E_TYPE, m); free(m);
  tsn2_fix_err = tsn2_o(tsn2_exc_val); tsn2_fix_suffix = suffix;
#ifdef TSN2_PCLOC
  const TsnLoc2 *cl = tsn2_err_resolve_loc((const TsnErr2 *)tsn2_o(tsn2_exc_val));
  if (cl) {
    size_t n; const char *c = tsn2_loc_callee(cl, &n);
    if (c) {
      size_t k = strlen(suffix) + 1;
      char *m2 = (char *)malloc(n + k); if (!m2) tsn2_oom();
      memcpy(m2, c, n); memcpy(m2 + n, suffix, k);
      tsn2_put_hidden(tsn2_o(tsn2_exc_val), "message", tsn2_cstr(m2)); free(m2);
    }
    tsn2_fix_err = NULL;
  }
#endif
}
// at a check point that found the flag set: the location of the operation that threw (the first check point only). Out of
// line: the program has one such call per check point (REPORT-v2pi §29).
TSN2_FN __attribute__((noinline)) void tsn2_at(const TsnLoc2 *l) {
  TsnV v = tsn2_exc_val;
  if (!tsn2_iserr(v)) return;
  TsnObj2 *o = tsn2_o(v);
  if (o == tsn2_fix_err) {
    tsn2_fix_err = NULL;
    size_t n; const char *c = tsn2_loc_callee(l, &n);
    if (c) {
      size_t k = strlen(tsn2_fix_suffix) + 1;
      char *m = (char *)malloc(n + k); if (!m) tsn2_oom();
      memcpy(m, c, n); memcpy(m + n, tsn2_fix_suffix, k);
      tsn2_put_hidden(o, "message", tsn2_cstr(m)); free(m);
    }
  }
  if (!*tsn2_err_locp(o)) *tsn2_err_locp(o) = l;
}

// the value part of "x is not a function" when no expression text is known (V8's %ToString of the callee for
// builtins: `number 3`, `string "x"`, `#<Object>`)
TSN2_FN void tsn2_val_text(TsnBuf2 *b, TsnV v) {
  if (tsn2_isstr(v)) { tsn2_bputs(b, "string \""); tsn2_bstr(b, tsn2_s(v)); tsn2_bputs(b, "\""); return; }
  if (tsn2_isobj(v)) { tsn2_bputs(b, tsn2_isarr(v) ? "#<Array>" : "#<Object>"); return; }
  if (tsn2_isnum(v)) tsn2_bputs(b, "number ");
  else if (v == TSN2_TRUE || v == TSN2_FALSE) tsn2_bputs(b, "boolean ");
  tsn2_bstr(b, tsn2_s(tsn2_tostr(v)));
}
// a callback argument of a built-in that is not callable (no call site names it)
TSN2_FN void tsn2_bad_cb(TsnV f) {
  TsnBuf2 b = {0}; tsn2_val_text(&b, f); tsn2_bputs(&b, " is not a function"); tsn2_bput(&b, "", 1);
  tsn2_raise(TSN2_E_TYPE, b.p); free(b.p);
}
// a callee that is not callable: the call site's check point puts the expression text in (tsn2_at)
TSN2_FN void tsn2_not_callable(TsnV f, const char *suffix) {
  TsnBuf2 b = {0}; tsn2_val_text(&b, f); tsn2_bput(&b, "", 1);
  tsn2_raise_callee(b.p, suffix); free(b.p);
}

// new AggregateError(errors, message, options) (20.5.7.1): errors through the iteration protocol
TSN2_FN TsnV tsn2_agg_construct(TsnFn2 *self, int argc, const TsnV *argv, TsnV nt) {
  (void)self;
  TsnV errs = argc > 0 ? argv[0] : TSN2_UNDEF;
  TsnV e = tsn2_err_make(tsn2_proto_from_ctor(nt, tsn2_err_protos[TSN2_E_AGG]), argc > 1 ? argc - 1 : 0, argv + 1);
  if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_isarr(errs)) {   // IteratorToList(GetIterator(errors))
    TsnV rec = tsn2_get_iterator(errs); if (tsn2_pend) return TSN2_UNDEF;
    errs = tsn2_iter_rest(rec); if (tsn2_pend) return TSN2_UNDEF;
  }
  TsnArr2 *a = (TsnArr2 *)tsn2_o(errs);
  tsn2_put_hidden(tsn2_o(e), "errors", tsn2_new_arr(a->len, tsn2_arr_els_v(a)));
  return e;
}
TSN2_FN TsnV tsn2_agg_call(struct TsnFn2 *self, TsnV t, int argc, const TsnV *argv) { (void)t; return tsn2_agg_construct(self, argc, argv, tsn2_ov((TsnObj2 *)self)); }
TSN2_FN TsnV tsn2_new_agg(const char *msg, TsnV errors) {
  TsnV e = tsn2_new_error(TSN2_E_AGG, msg);
  tsn2_put_hidden(tsn2_o(e), "errors", errors);
  return e;
}

// Error.captureStackTrace(obj, fn?): obj.stack = the header ("Name: message", formatted at the first read, as V8 does) and
// the frames above fn (rt/tsn2_stack.h). Error objects reuse their internal stack slot; other objects get a
// non-enumerable accessor (env[0] = the frames text, formatted at the capture, or false; env[1] = a one-element array for
// the value).
TSN2_FN bool tsn2_stack_needs_frames(void) {
  TsnV lim = tsn2_getc(tsn2_error_ctor_v, "stackTraceLimit");
  return !(tsn2_isnum(lim) && tsn2_toint_d(tsn2_d(lim)) <= 0);
}
TSN2_FN TsnV tsn2_cst_get(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)argc; (void)argv; TsnArr2 *cell = (TsnArr2 *)tsn2_o(f->env[1]);
  if (tsn2_arr_get(cell, 0) != TSN2_HOLE) return tsn2_arr_get(cell, 0);
  TsnV s = TSN2_UNDEF;
  if (tsn2_isarr(f->env[0])) {   // captured with Error.prepareStackTrace set: the CallSite objects
    TsnV sites = f->env[0];
    if (!tsn2_bt_prepared(t, sites, &s)) {   // (not set any more: the usual text)
      TsnStr2 *h = tsn2_err_tostring(t);
      for (uint32_t i = 0; i < tsn2_arr(sites)->len; i++) { h = tsn2_str_cat(h, tsn2_s(tsn2_cs("\n    at "))); h = tsn2_str_cat(h, tsn2_tostr_s(tsn2_getc(tsn2_arr_get(tsn2_arr(sites), i), "#text"))); }
      s = tsn2_sv(h);
    }
    if (tsn2_pend) return TSN2_UNDEF;
  } else {
    TsnStr2 *h = tsn2_err_tostring(t);
    if (tsn2_isstr(f->env[0])) h = tsn2_str_cat(h, tsn2_s(f->env[0]));
    s = tsn2_sv(h);
  }
  tsn2_arr_put((TsnArr2 *)tsn2_o(f->env[1]), 0, s);
  return s;
}
TSN2_FN TsnV tsn2_cst_set(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)t; tsn2_arr_put((TsnArr2 *)tsn2_o(f->env[1]), 0, argc ? argv[0] : TSN2_UNDEF); return TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_error_capture) {
  TSN2_UNUSED; TsnV o = TSN2_ARG(0), fn = TSN2_ARG(1);
  if (!tsn2_isobj(o)) { tsn2_raise(TSN2_E_TYPE, "invalid_argument"); return TSN2_UNDEF; }   // V8's message for a primitive (sic)
  bool frames = tsn2_stack_needs_frames();
  uintptr_t skip = tsn2_isobj(fn) && tsn2_o(fn)->hc->kind == TSN2_K_FUNC ? (uintptr_t)((TsnFn2 *)tsn2_o(fn))->code : 0;
  void *bt = frames ? tsn2_bt_capture(skip) : NULL;
  if (tsn2_o(o)->hc->kind == TSN2_K_ERROR) {
    TsnErr2 *e = (TsnErr2 *)tsn2_o(o);
    e->frames = frames; e->stack = TSN2_UNDEF; e->bt = bt; tsn2_wb(&e->bt);
    return TSN2_UNDEF;
  }
  TsnV ftext = TSN2_FALSE;
  if (frames && tsn2_bt_prepare_set()) ftext = tsn2_bt_sites(bt, NULL);
  else if (frames) { TsnBuf2 b = {0}; tsn2_bt_format(bt, &b, NULL); ftext = tsn2_sv(tsn2_str_utf8(b.p ? b.p : "", b.n)); free(b.p); }
  TsnV hole = TSN2_HOLE;
  TsnV env[2] = { ftext, tsn2_new_arr(1, &hole) };   // env[1]: a one-element array shared by getter and setter
  tsn2_def_getter(o, tsn2_sv(tsn2_k_stack), tsn2_closure_v(tsn2_cst_get, "", 2, env));
  tsn2_def_setter(o, tsn2_sv(tsn2_k_stack), tsn2_closure_v(tsn2_cst_set, "", 2, env));
  return TSN2_UNDEF;
}

TSN2_FN void tsn2_init_async(void);
TSN2_FN void tsn2_init_exc(void) {
  // made with the collector paused (old space, never moved); reachable from the global object
  tsn2_gc.inhibit++;
  TsnObj2 *p = tsn2_obj_alloc(tsn2_hc_newroot(4, TSN2_K_PLAIN, tsn2_error_proto));
  tsn2_err_protos[TSN2_E_AGG] = p; tsn2_err_roots[TSN2_E_AGG] = tsn2_hc_newroot(1, TSN2_K_ERROR, p);
  tsn2_gc_root_obj(&tsn2_err_protos[TSN2_E_AGG]);
  TsnV c = tsn2_native_ctor("AggregateError", tsn2_agg_call, tsn2_agg_construct);
  tsn2_o(c)->hc = tsn2_hc_newroot(1, TSN2_K_FUNC, tsn2_o(tsn2_error_ctor_v));
  tsn2_defv(tsn2_o(c), "prototype", tsn2_ov(p), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(p, "constructor", c, TSN2_A_NOENUM);
  tsn2_defv(p, "name", tsn2_cs("AggregateError"), TSN2_A_NOENUM);
  tsn2_defv(p, "message", tsn2_cs(""), TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "AggregateError", c, TSN2_A_NOENUM);
  tsn2_defn(tsn2_o(tsn2_error_ctor_v), "captureStackTrace", tsn2_error_capture);
  tsn2_init_async();
  tsn2_gc.inhibit--;
}

// ---- uncaught exceptions: Node's report on stderr, exit code 1 ----
// The stack of an error being reported: "Name: message" and its creation frame (V8 prints every frame; v2 knows the
// one). Node prints inspect(err): own properties and [cause] follow the stack as console.log shows them.
TSN2_FN bool tsn2_err_synth_frame(TsnObj2 *o, TsnV *out) {
  TsnBuf2 b = {0};
  tsn2_bstr(&b, tsn2_err_tostring(tsn2_ov(o)));
  TsnLocInfo2 l;
  if (tsn2_loc_info(tsn2_err_resolve_loc((const TsnErr2 *)o), &l)) {
    char t[64]; snprintf(t, sizeof t, ":%u:%u", l.line, l.col);
    tsn2_bputs(&b, "\n    at ");
    if (*l.fn) { tsn2_bputs(&b, l.fn); tsn2_bputs(&b, " ("); }
    tsn2_bputs(&b, l.url); tsn2_bputs(&b, t);
    if (*l.fn) tsn2_bputs(&b, ")");
  }
  *out = tsn2_sv(tsn2_str_utf8(b.p, b.n)); free(b.p);
  return true;
}
TSN2_FN void tsn2_uncaught_exit(int code);
// an exception nobody caught: process 'uncaughtException' listeners (tsn2_uncaught_hook) handle it and the program goes
// on; one of them throwing ends the program with 7, as in Node; without listeners, Node's report and exit 1
TSN2_FN void tsn2_uncaught(void) {
#ifdef TSN2_EMBED
  // The host owns the outermost catch. Keep the exception pending until it gets there.
  return;
#endif
  if (tsn2_uncaught_hook) {
    TsnV v = tsn2_exc_val; tsn2_pend = false;
    if (tsn2_uncaught_hook(v, TSN2_UNDEF, 0)) { if (!tsn2_pend) return; tsn2_uncaught_exit(7); }
    tsn2_exc_val = v; tsn2_pend = true;
  }
  tsn2_uncaught_exit(1);
}
TSN2_FN void tsn2_uncaught_exit(int code) {
  TsnV v = tsn2_exc_val; tsn2_pend = false;
  if (tsn2_uncaught_hook && code == 1) { tsn2_uncaught_hook(tsn2_num(1), TSN2_UNDEF, 2); tsn2_pend = false; }   // process 'exit'

  tsn2_flush();
  TsnBuf2 b = {0};
  if (tsn2_iserr(v)) {
    TsnLocInfo2 l;
    if (tsn2_loc_info(tsn2_err_resolve_loc((const TsnErr2 *)tsn2_o(v)), &l)) {
      char t[32]; snprintf(t, sizeof t, ":%u\n", l.line);
      size_t tl = 0; const char *tx = tsn2_line_text(l.url, l.line, &tl);
      tsn2_bputs(&b, l.url); tsn2_bputs(&b, t); if (tx) tsn2_bput(&b, tx, tl); tsn2_bputs(&b, "\n");
      for (uint32_t i = 1; i < l.col; i++) tsn2_bputs(&b, " ");
      tsn2_bputs(&b, "^\n\n");
    }
    // inspect(err) with the frame v2 knows standing in for V8's stack
    tsn2_err_synth = tsn2_err_synth_frame;
    tsn2_inspect_buf(&b, v, false); tsn2_pend = false;
    tsn2_bputs(&b, "\n\n");
  } else {
    // an ES module's top level runs inside Node's module job: the report names Node's own frame
    tsn2_bputs(&b, "\nnode:internal/modules/run_main:107\n    triggerUncaughtException(\n    ^\n");
    tsn2_inspect_buf(&b, v, false);
    tsn2_bputs(&b, "\n");
    if (!tsn2_isobj(v)) tsn2_bputs(&b, "(Use `node --trace-uncaught ...` to show where the exception was thrown)\n");
    tsn2_bputs(&b, "\n");
  }
  fwrite(b.p, 1, b.n, stderr); fflush(stderr); free(b.p);
  exit(code);
}

// ---- data-driven dynamic module-graph evaluation (src/hir_meta.rs eval_graph; docs/REPORT-v2size.md §11) ----
// Each unique dynamic module step lives once in tsn2_mod_tab; each import()/require(esm) graph passes a delta-varint
// sequence of indices into that table, replacing per-module evaluate wrappers and O(N^2) unrolled call chains.
typedef struct TsnModStep2 {
  TsnV *flag;
  TsnV (*fn)(TsnV *, TsnV, TsnV);
  uint8_t kind;   // 0 = guarded (fn checks/sets flag itself), 1 = cached (undef -> true / [err]), 2 = once (undef -> true)
} TsnModStep2;
extern const TsnModStep2 tsn2_mod_tab[] TSN2_WEAK_REF;
TSN2_FN TsnV tsn2_eval_mods(const uint8_t *seq, uint32_t n) {
  if (!tsn2_mod_tab) return TSN2_UNDEF;
  int64_t idx = 0;
  const uint8_t *p = seq;
  for (uint32_t i = 0; i < n; i++) {
    uint64_t u = 0; int sh = 0; uint8_t b;
    do { b = *p++; u |= (uint64_t)(b & 0x7fu) << sh; sh += 7; } while (b & 0x80u);
    idx += (int64_t)((u >> 1) ^ -(int64_t)(u & 1u));
    const TsnModStep2 *s = &tsn2_mod_tab[idx];
    if (s->kind == 0) {
      s->fn(NULL, TSN2_UNDEF, TSN2_UNDEF);
      if (tsn2_pend) return TSN2_UNDEF;
    } else if (s->kind == 2) {
      if (*s->flag == TSN2_UNDEF) {
        *s->flag = TSN2_TRUE;
        s->fn(NULL, TSN2_UNDEF, TSN2_UNDEF);
        if (tsn2_pend) return TSN2_UNDEF;
      }
    } else {
      TsnV f = *s->flag;
      if (f == TSN2_UNDEF) {
        *s->flag = TSN2_TRUE;
        s->fn(NULL, TSN2_UNDEF, TSN2_UNDEF);
        if (tsn2_pend) {
          TsnV ex = tsn2_catch();
          *s->flag = tsn2_new_arr(1, &ex);
          tsn2_rethrow(tsn2_arr_get((const TsnArr2 *)tsn2_o(*s->flag), 0));
          return TSN2_UNDEF;
        }
      } else if (f != TSN2_TRUE) {
        tsn2_rethrow(tsn2_arr_get((const TsnArr2 *)tsn2_o(f), 0));
        return TSN2_UNDEF;
      }
    }
  }
  return TSN2_UNDEF;
}
#endif
