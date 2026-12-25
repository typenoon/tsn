// tsn2_closed.h — the closed-world check (TSN_V2_OPT closed, on by default; src/predict_inh.rs `proto_free`, docs/REPORT-v2opt.md).
// The compiler assumed that a read with a computed key (`o[k]`, k not a constant) never yields a built-in prototype or the
// global object (`o["__proto__"]`, `F[k]` with k = "prototype", `globalThis[k]` with k = "globalThis"): writes through
// values it cannot follow then leave the facts about the built-in prototypes alone. The generated code reads computed keys
// through tsn2_get_elem_cw; a program that breaks the assumption stops with a message instead of running on wrong facts
// (TSN2_CLOSED_COUNT=1: count such reads, print the count at exit, go on).
// Built-in prototypes carry TSN2_HC_BUILTIN (the constructors' `prototype` objects the runtime defines, tsn2_defv, and the
// iterator prototypes), the global object is tsn2_global.
TSN2_VAR bool tsn2_cw_on;          // set by main while the program's modules run (compiled with ckeys; not the runtime's modules)
TSN2_VAR bool tsn2_cw_ck;          // compiled with ckeys: the built-in global objects are marked
TSN2_VAR uint64_t tsn2_cw_hits;
TSN2_FN TSN2_RCOLD void tsn2_cw_report(void) { fprintf(stderr, "tsn: closed world: %llu computed-key reads yielded a built-in prototype, the global object or a defining built-in\n", (unsigned long long)tsn2_cw_hits); }
TSN2_FN __attribute__((noinline, cold)) void tsn2_cw_hit(TsnV k) {
  if (!tsn2_cw_on || tsn2_sealon) return;   // (sealed: reads are allowed)
  if (tsn2_cw_counting) { if (!tsn2_cw_hits++) atexit(tsn2_cw_report); return; }
  const char *ks = tsn2_isstr(k) ? tsn2_str_cstr(tsn2_s(k)) : "(not a string)";
  fprintf(stderr, "tsn: this program read a built-in prototype, the global object or a defining built-in through a computed key "
                  "(o[k] with k = \"%s\": __proto__ / constructor.prototype / globalThis / defineProperty ...); it was compiled assuming "
                  "it never does. Build it with TSN_V2_OPT=-closed\n", ks);
  tsn2_flush(); exit(70);
}
// The compiler also assumed (ckeys) that a computed-key write (`o[k] = v`, tsn2_set_elem) never reaches a built-in
// global object (Math, JSON, Reflect, console, a constructor: the values of the global object's keys when the program
// starts, and those the runtime's modules define, lib/node/internal/globals.ts): their own keys (Math.floor,
// Object.getPrototypeOf) are facts. Such objects carry TSN2_HC_GBUILTIN (only with ckeys); TSN2_CW_GCHK (tsn2_obj.h) stops
// the program at such a write.
TSN2_VAR uint64_t tsn2_cw_ghits;
TSN2_FN TSN2_RCOLD void tsn2_cw_greport(void) { fprintf(stderr, "tsn: closed world: %llu computed-key writes reached a built-in global object\n", (unsigned long long)tsn2_cw_ghits); }
TSN2_FN __attribute__((noinline, cold)) void tsn2_cw_gwrite(TsnV o, TsnV k) {
  (void)o;
  if (!tsn2_cw_on || !tsn2_cw_ck) return;   // (sealed: tsn2_seal_write)
  if (tsn2_cw_counting) { if (!tsn2_cw_ghits++) atexit(tsn2_cw_greport); return; }
  const char *ks = tsn2_isstr(k) ? tsn2_str_cstr(tsn2_s(k)) : "(a computed key or several)";
  fprintf(stderr, "tsn: this program changed a built-in global object (Math, JSON, a constructor, ...) through a computed key "
                  "(o[k] = v with k = \"%s\"); it was compiled assuming it never does. Build it with TSN_V2_OPT=-closed\n", ks);
  tsn2_flush(); exit(70);
}
// a built-in global object: an unshared class (as a prototype's) that carries the flag
TSN2_FN void tsn2_cw_gmark(TsnV v) {
  if (!(tsn2_cw_ck || tsn2_sealon) || !tsn2_isobj(v) || tsn2_o(v) == tsn2_global) return;
  TsnObj2 *p = tsn2_o(v);
  if (p->hc->oflags & TSN2_HC_GBUILTIN) return;
  tsn2_mark_proto(p);
  // (a new class: no inline cache filled before holds it)
  if (p->hc->oflags & TSN2_HC_PROTO) p->hc = tsn2_hc_flagged(p->hc, TSN2_HC_GBUILTIN);
}
// (ckeys) the built-ins that define keys or read prototypes (src/predict.rs DEFINERS, predict_inh.rs PROTO_GETTERS):
// a computed-key read that yields one stops the program as a prototype does (the compiler then assumed no `o[k]` is one)
TSN2_FN TSN2_RCOLD void tsn2_cw_mark_fns(TsnV o, const char *const *names) {
  if (!tsn2_isobj(o)) return;
  for (; *names; names++) {
    TsnV f = tsn2_getc(o, *names);
    if (tsn2_isobj(f) && tsn2_o(f) != tsn2_global) tsn2_mark_builtin(tsn2_o(f));
  }
}
// main, before the first module of the program runs (ckeys): every data property of the global object
TSN2_FN TSN2_RCOLD void tsn2_cw_gmark_all(void) {
  static bool fns;
  if (!fns) {
    fns = true;
    static const char *const obj[] = {"defineProperty", "defineProperties", "assign", "setPrototypeOf", "getPrototypeOf", "getOwnPropertyDescriptor", "getOwnPropertyDescriptors", NULL};
    static const char *const refl[] = {"defineProperty", "set", "setPrototypeOf", "getPrototypeOf", "getOwnPropertyDescriptor", NULL};
    static const char *const op[] = {"__defineGetter__", "__defineSetter__", "__lookupGetter__", "__lookupSetter__", NULL};
    tsn2_cw_mark_fns(tsn2_getc(tsn2_ov(tsn2_global), "Object"), obj);
    tsn2_cw_mark_fns(tsn2_getc(tsn2_ov(tsn2_global), "Reflect"), refl);
    tsn2_cw_mark_fns(tsn2_ov(tsn2_object_proto), op);
  }
  TsnHC2 *h = tsn2_global->hc;
  uint32_t n = h->nkeys;
  for (uint32_t i = 0; i < n && i < tsn2_global->hc->nkeys; i++) {
    TsnHC2 *g = tsn2_global->hc;
    if (g->attr && (g->attr[i] & TSN2_A_ACC)) continue;
    tsn2_cw_gmark(tsn2_getk(tsn2_ov(tsn2_global), g->keys[i]));
  }
}
// sealed (opt seal): the global objects programs write to are not built-ins to seal
static const char *const tsn2_seal_open[] = {"process", "console", NULL};
TSN2_FN bool tsn2_seal_is_open(const char *n) { for (const char *const *p = tsn2_seal_open; *p; p++) if (!strcmp(*p, n)) return true; return false; }
// lib/node/internal/globals.ts: a global a runtime module defines
TSN2_FN TsnV __tsn2_cw_mark(TsnV v, TsnV name) {
  if (tsn2_sealon && tsn2_isstr(name)) { char *n = tsn2_str_cstr(tsn2_s(name)); bool open = tsn2_seal_is_open(n); free(n); if (open) return TSN2_UNDEF; }
  tsn2_cw_gmark(v); return TSN2_UNDEF;
}

// ---- opt seal (src/predict_seal.rs): the built-in prototypes, constructors and global objects are sealed ----
// A write to one (a [[Set]], a definition, a delete, a [[SetPrototypeOf]], Object.assign's target ...) while the program's
// modules run stops the program, unless the compiler saw it (the exception table: tsn2_seal_exc, "X.k" / "X.prototype.k")
// or it is a static programs are meant to write (tsn2_seal_white, the same as predict_seal.rs WHITELIST). The table's
// entries: "dX.k" (a definition in plain sight: any write) / "=X.k" (an assignment: a [[Set]], a new key, a delete).
// TSN2_CLOSED_COUNT=1: each (object, key, write) is listed at exit instead; TSN2_SEAL_LIB=1 lists the writes of the runtime's
// own module inits too (allowed). Sealed: TSN2_HC_BUILTIN (prototypes) and TSN2_HC_GBUILTIN (the values of the global object's
// keys when the program's first module starts, tsn2_seal_start, and those lib defines: __tsn2_cw_mark).
TSN2_VAR const char *const *tsn2_seal_exc;
TSN2_VAR bool tsn2_seal_started;
static const char *const tsn2_seal_white[] = {"Error.stackTraceLimit", "Error.prepareStackTrace", "RegExp.input", "RegExp.$_", "RegExp.multiline", "RegExp.$*",
  "Symbol.asyncIterator", "Symbol.observable", "Symbol.dispose", "Symbol.asyncDispose", "Symbol.metadata",
  "Reflect.decorate", "Reflect.metadata", "Reflect.defineMetadata", "Reflect.hasMetadata", "Reflect.hasOwnMetadata", "Reflect.getMetadata", "Reflect.getOwnMetadata", "Reflect.getMetadataKeys", "Reflect.getOwnMetadataKeys", "Reflect.deleteMetadata", NULL};
// the name of sealed object p: "X" / "X.prototype" for a global X, else what its constructor says (malloc'd)
TSN2_FN TSN2_RCOLD char *tsn2_seal_name(TsnObj2 *p) {
  TsnHC2 *g = tsn2_global->hc;
  for (uint32_t i = 0; i < g->nkeys; i++) {
    if (tsn2_hc_attr(g, i) & TSN2_A_ACC) continue;
    TsnV v = *tsn2_slot(tsn2_global, i);
    if (!tsn2_isobj(v)) continue;
    TsnObj2 *o = tsn2_o(v);
    const char *suf = NULL;
    if (o == p) suf = "";
    else if (o->hc->kind == TSN2_K_FUNC) {
      int j = tsn2_hc_find(o->hc, tsn2_k_prototype);
      if (j >= 0 && !(tsn2_hc_attr(o->hc, (uint32_t)j) & TSN2_A_ACC) && *tsn2_slot(o, (uint32_t)j) == tsn2_ov(p)) suf = ".prototype";
    }
    if (!suf) continue;
    char *n = tsn2_str_cstr(g->keys[i]);
    size_t l = strlen(n) + strlen(suf) + 1;
    char *r = (char *)malloc(l);
    snprintf(r, l, "%s%s", n, suf);
    free(n);
    return r;
  }
  int j = tsn2_hc_find(p->hc, tsn2_iname("constructor"));
  if (j >= 0 && !(tsn2_hc_attr(p->hc, (uint32_t)j) & TSN2_A_ACC) && tsn2_isfn(*tsn2_slot(p, (uint32_t)j))) {
    TsnFn2 *f = (TsnFn2 *)tsn2_o(*tsn2_slot(p, (uint32_t)j));
    size_t l = strlen(f->name ? f->name : "?") + 16;
    char *r = (char *)malloc(l);
    snprintf(r, l, "%s.prototype", f->name ? f->name : "?");
    return r;
  }
  if (p->hc->kind == TSN2_K_FUNC) { const char *n = ((TsnFn2 *)p)->name; return strdup(n && *n ? n : "(a built-in function)"); }
  return strdup("(a built-in object)");
}
TSN2_FN TSN2_RCOLD bool tsn2_seal_listed(const char *const *t, const char *w) { if (t) for (; *t; t++) if (!strcmp(*t, w)) return true; return false; }
#define TSN2_SEAL_NCOUNT 512
TSN2_VAR char *tsn2_seal_seen[TSN2_SEAL_NCOUNT];
TSN2_VAR uint64_t tsn2_seal_nseen[TSN2_SEAL_NCOUNT];
TSN2_FN TSN2_RCOLD void tsn2_seal_report(void) {
  for (int i = 0; i < TSN2_SEAL_NCOUNT && tsn2_seal_seen[i]; i++) fprintf(stderr, "tsn: sealed write: %s x%llu\n", tsn2_seal_seen[i], (unsigned long long)tsn2_seal_nseen[i]);
}
TSN2_FN TSN2_RCOLD void tsn2_seal_count(const char *w) {
  int i = 0;
  for (; i < TSN2_SEAL_NCOUNT && tsn2_seal_seen[i]; i++) if (!strcmp(tsn2_seal_seen[i], w)) { tsn2_seal_nseen[i]++; return; }
  if (i == 0) atexit(tsn2_seal_report);
  if (i < TSN2_SEAL_NCOUNT) { tsn2_seal_seen[i] = strdup(w); tsn2_seal_nseen[i] = 1; }
}
// What the seal protects is the keys a built-in has: a key that a sealed constructor or namespace object (Error, Object,
// Math, JSON ...: TSN2_HC_GBUILTIN, not a prototype) neither has nor inherits may be added by the program (bluebird's
// `Error.__BluebirdErrorTypes__` through a helper), and a key added that way is the program's: it may be set, redefined and
// deleted. The compiler assumes nothing about a key it does not know on such an object (it is read at run time). A new
// key of a built-in prototype stays an error: it changes what the name means on every instance (the method sets of
// primitive receivers and of the class hierarchy are facts).
TSN2_VAR struct { TsnObj2 *o; TsnStr2 *k; } *tsn2_seal_own;
TSN2_VAR uint32_t tsn2_seal_nown, tsn2_seal_cown;
TSN2_FN TSN2_RCOLD bool tsn2_seal_added(TsnObj2 *p, TsnStr2 *k, const char *op) {
  if (!k || (p->hc->oflags & TSN2_HC_BUILTIN) || !(p->hc->oflags & TSN2_HC_GBUILTIN)) return false;
  for (uint32_t i = 0; i < tsn2_seal_nown; i++) if (tsn2_seal_own[i].o == p && tsn2_seal_own[i].k == k) return true;
  if (strcmp(op, "add")) return false;
  if (p->hc->kind == TSN2_K_FUNC && (k == tsn2_k_prototype || k == tsn2_k_name || k == tsn2_k_length)) return false;   // (made on first use)
  for (TsnObj2 *q = p; q; q = q->hc->proto) if (q->hc->kind == TSN2_K_PROXY || tsn2_hc_find(q->hc, k) >= 0) return false;
  if (tsn2_seal_nown == tsn2_seal_cown) {
    tsn2_seal_cown = tsn2_seal_cown ? tsn2_seal_cown * 2 : 16;
    tsn2_seal_own = realloc(tsn2_seal_own, tsn2_seal_cown * sizeof *tsn2_seal_own);
    if (!tsn2_seal_own) tsn2_oom();
  }
  tsn2_seal_own[tsn2_seal_nown].o = p; tsn2_seal_own[tsn2_seal_nown++].k = k;
  return true;
}
// k is one of the well-known symbols (the Symbol constructor's own symbol-valued properties): the compiled code relies on them
TSN2_FN TSN2_RCOLD bool tsn2_seal_wk(TsnStr2 *k) {
  TsnV sc = tsn2_getc(tsn2_ov(tsn2_global), "Symbol");
  if (!tsn2_isobj(sc)) return true;
  TsnObj2 *c = tsn2_o(sc);
  for (uint32_t i = 0; i < c->hc->nkeys; i++)
    if (!(tsn2_hc_attr(c->hc, i) & TSN2_A_ACC) && tsn2_issym(*tsn2_slot(c, i)) && tsn2_sym(*tsn2_slot(c, i)) == k) return true;
  return false;
}
TSN2_FN __attribute__((noinline, cold)) void tsn2_seal_write(TsnObj2 *p, TsnStr2 *k, const char *op) {
  bool lib = !tsn2_cw_on;
  if (lib && !tsn2_seal_started) return;   // (the runtime's own setup)
  const char *e = lib ? getenv("TSN2_SEAL_LIB") : NULL;
  if (lib && !(e && *e == '1')) return;     // a runtime module's init
  if (!lib && tsn2_seal_added(p, k, op)) return;
  char *x = tsn2_seal_name(p);
  char *ks = k ? tsn2_str_cstr(k) : strdup("[[Prototype]]");
  size_t l = strlen(x) + strlen(ks) + 2;
  char *w = (char *)malloc(l);
  snprintf(w, l, "%s.%s", x, ks);
  // (the table: "dX.k" a definition there too, "=X.k" a [[Set]], a new key or a delete only)
  bool def = !strcmp(op, "define") || !strcmp(op, "setPrototypeOf");
  char *pw = (char *)malloc(l + 1);
  bool ok = lib || tsn2_seal_listed(tsn2_seal_white, w);
  if (!ok) { pw[0] = 'd'; memcpy(pw + 1, w, l); ok = tsn2_seal_listed(tsn2_seal_exc, pw); }
  if (!ok && !def) { pw[0] = '='; ok = tsn2_seal_listed(tsn2_seal_exc, pw); }
  free(pw);
  if (!ok || lib) {
    if (lib || tsn2_cw_counting) {
      size_t m = l + strlen(op) + 16;
      char *t = (char *)malloc(m);
      snprintf(t, m, "%s (%s%s)", w, op, lib ? ", lib init" : "");
      tsn2_seal_count(t);
      free(t);
    } else if (k && tsn2_key_symbol(k) && !tsn2_seal_wk(k)) {
      // a symbol the program made is no fact of the compiled code (it knows no such key by name; the caches that hold a lookup of
      // it are dropped by the prototype epoch): core-js's Function.prototype[Symbol("Symbol.metadata")]. The count mode lists it.
    } else {
      tsn2_flush();   // (the program's output so far first)
      if (!strcmp(op, "add") && (p->hc->oflags & TSN2_HC_BUILTIN))
        fprintf(stderr, "tsn: tsn's closed world does not allow adding property '%s' to the built-in prototype %s at run time (it would "
                        "change what '%s' means on every such value; a patch written in plain sight, %s.%s = ..., is allowed); "
                        "build with TSN_V2_OPT=-seal if that is needed\n", ks, x, ks, x, ks);
      else
        fprintf(stderr, "tsn: tsn's closed world does not allow changing property '%s' of built-in object %s at run time (%s); "
                        "build with TSN_V2_OPT=-seal if that is needed\n", ks, x, op);
      tsn2_flush(); exit(70);
    }
  }
  free(w); free(ks); free(x);
}
// main, before the program's first module: the built-in global objects (opt seal)
TSN2_FN TSN2_RCOLD void tsn2_seal_start(void) {
  TsnHC2 *h = tsn2_global->hc;
  for (uint32_t i = 0; i < h->nkeys; i++) {
    TsnHC2 *g = tsn2_global->hc;
    if (i >= g->nkeys || (tsn2_hc_attr(g, i) & TSN2_A_ACC)) continue;
    char *n = tsn2_str_cstr(g->keys[i]);
    bool open = tsn2_seal_is_open(n);
    free(n);
    if (!open) tsn2_cw_gmark(*tsn2_slot(tsn2_global, i));
  }
}
static inline __attribute__((always_inline)) TsnV tsn2_get_elem_cw(TsnV o, TsnV k) {
  TsnV v = tsn2_get_elem(o, k);
  if (__builtin_expect(tsn2_isobj(v), 0) && __builtin_expect((tsn2_o(v)->hc->oflags & TSN2_HC_BUILTIN) || tsn2_o(v) == tsn2_global, 0) && tsn2_cw_on && !tsn2_isnum(k))
    tsn2_cw_hit(k);
  return v;
}
