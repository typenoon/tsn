// tsn2_lib.h — the v2 built-in library primitives (docs/design-v2-ir.md §8.5): the global object, ToPrimitive, Object, Number,
// Math, the global functions, Array.prototype. Strings: tsn2_lib_str.h; JSON: tsn2_json.h; Map/Set: tsn2_coll.h; Error:
// tsn2_err.h; console / util.inspect: tsn2_inspect.h. Included by tsn2.h after the object model.
//
// Globals are ordinary properties of one global object: the compiler turns a free name into [[Get]] on it (no per-name
// special cases), and calls go through the ordinary [[Get]] / [[Call]] / [[Construct]] paths.
#ifndef TSN2_LIB_H
#define TSN2_LIB_H

#define TSN2_ARG(i) (argc > (i) ? argv[(i)] : TSN2_UNDEF)
#define TSN2_NATIVE(fn) TSN2_FN TsnV fn(struct TsnFn2 *self_, TsnV t, int argc, const TsnV *argv)
#define TSN2_UNUSED (void)self_; (void)t; (void)argc; (void)argv

TSN2_VAR TsnObj2 *tsn2_global;
TSN2_VAR TsnObj2 *tsn2_error_proto;

// ---- errors (v2 has no catch yet: a throw ends the program the way an uncaught error does) ----
TSN2_FN void tsn2_throw_msg(const char *ctor, const char *msg) {
  tsn2_flush();
  fprintf(stderr, "%s: %s\n", ctor, msg);
  exit(1);
}
// tsn2_throw_range: tsn2_big.h (same output)

// ---- small helpers ----
TSN2_FN TsnObj2 *tsn2_new_plain(uint32_t cap) { return tsn2_obj_alloc(tsn2_hc_root(cap)); }
TSN2_FN void tsn2_defv(TsnObj2 *o, const char *name, TsnV v, uint8_t a) {
  tsn2_obj_addkey_ap(o, tsn2_iname(name), v, a);
  if (tsn2_isobj(v) && !strcmp(name, "prototype")) tsn2_mark_builtin(tsn2_o(v));   // a built-in constructor's (tsn2_closed.h)
}
TSN2_FN TsnV tsn2_native_ctor(const char *name, TsnCode2 call, TsnCtor2 ctor) { return tsn2_closure_c(call, ctor, 0, name, 0, NULL); }
// new Number / new String / new Boolean: a wrapper of what the function's call would return (tsn2_primw.h)
TSN2_FN TsnObj2 *tsn2_proto_from_ctor(TsnV nt, TsnObj2 *dflt);
TSN2_FN TsnV tsn2_wrapper_ctor(struct TsnFn2 *self, int argc, const TsnV *argv, TsnV nt) {
  bool str = !strcmp(self->name, "String");
  if (str && argc && tsn2_issym(argv[0])) { tsn2_throw_type_r("%s", "Cannot convert a Symbol value to a string"); return TSN2_UNDEF; }
  TsnV prim = self->code(self, TSN2_UNDEF, argc, argv); if (tsn2_pend) return TSN2_UNDEF;
  TsnObj2 *dflt = str ? tsn2_string_proto : !strcmp(self->name, "Number") ? tsn2_number_proto : tsn2_boolean_proto;
  TsnObj2 *proto = tsn2_proto_from_ctor(nt, dflt); if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_primw_new(prim, proto);
}
TSN2_FN TsnV tsn2_getc(TsnV o, const char *k) { return tsn2_getk(o, tsn2_iname(k)); }
TSN2_FN void tsn2_setk(TsnV o, TsnStr2 *k, TsnV v) { TsnIC2 ic = {0}; tsn2_set(o, k, v, &ic); }
TSN2_FN TsnStr2 *tsn2_tostr_s(TsnV v) { return tsn2_s(tsn2_tostr(v)); }
TSN2_FN TsnStr2 *tsn2_sym_text(TsnStr2 *k);            // tsn2_sym.h
TSN2_FN void tsn2_assign_symbols(TsnV dst, TsnV src);  // tsn2_sym.h
TSN2_FN TsnV tsn2_idxstr(uint32_t i) { return tsn2_tostr(tsn2_num(i)); }
static inline double tsn2_toint_d(double d) {
  if (fabs(d) < 4503599627370496.0) return (double)(int64_t)d;   // (no libm call; -0 becomes 0)
  return d != d ? 0 : d;                                          // above 2^52 every double is an integer
}
// relative index (slice, splice, at ...): ToIntegerOrInfinity then clamp into [0, len]
// Fast path when v is already a number (avoids tsn2_tonum + tsn2_toint_d on every string/array slice; REPORT-v2v1 2.8).
TSN2_FN uint32_t tsn2_relidx(TsnV v, uint32_t len, uint32_t dflt) {
  if (__builtin_expect(tsn2_isnum(v), 1)) {
    double d = tsn2_d(v);
    if (__builtin_expect(d >= 0 && d <= (double)len, 1)) return (uint32_t)d;
    if (d > (double)len) return len;
    if (d != d) return 0;   // NaN -> 0
    if (d <= -1.0) {
      double t = d > -4503599627370496.0 ? (double)(int64_t)d : d;
      t += (double)len;
      return t <= 0 ? 0 : (uint32_t)t;
    }
    return 0;   // -1 < d < 0: ToIntegerOrInfinity(d) == 0
  }
  if (v == TSN2_UNDEF) return dflt;
  double d = tsn2_toint_d(tsn2_tonum(v));
  if (d < 0) { d += len; return d < 0 ? 0 : (uint32_t)d; }
  return d > len ? len : (uint32_t)d;
}
// Inline fast path for slice(): in-range [0, len] / [-len, -1] numbers and undefined avoid any call or frame on the hot path (REPORT-v2v1 2.10).
static inline bool tsn2_relidx_in(TsnV v, uint32_t len, uint32_t dflt, uint32_t *out) {
  if (__builtin_expect(tsn2_isnum(v), 1)) {
    double d = tsn2_d(v);
    if (__builtin_expect(d >= 0 && d <= (double)len, 1)) { *out = (uint32_t)d; return true; }
    if (d <= -1.0 && d >= -(double)len) { *out = (uint32_t)((int64_t)len + (int64_t)d); return true; }
  } else if (__builtin_expect(v == TSN2_UNDEF, 1)) { *out = dflt; return true; }
  return false;
}
static inline uint32_t tsn2_touint32(double d) { return (uint32_t)tsn2_toi32(d); }   // (ToUint32 is ToInt32's bits)
TSN2_FN void tsn2_need_fn(TsnV f) { if (!tsn2_iscallable(f)) tsn2_not_fn(f); }
// V8's text of a value in a built-in's TypeError with no call site: `undefined`, `object null`, `number 5`,
// `boolean true`, `string "s"`, and only the type for objects, functions, symbols and BigInts
TSN2_FN TsnStr2 *tsn2_sym_text(TsnStr2 *k);   // tsn2_sym.h
TSN2_FN void tsn2_typed_text(TsnBuf2 *b, TsnV v) {
  if (v == TSN2_UNDEF) tsn2_bputs(b, "undefined");
  else if (v == TSN2_NULL) tsn2_bputs(b, "object null");
  else if (tsn2_isnum(v)) { tsn2_bputs(b, "number "); tsn2_str_utf8out(b, tsn2_tostr_s(v)); }
  else if (v == TSN2_TRUE || v == TSN2_FALSE) tsn2_bputs(b, v == TSN2_TRUE ? "boolean true" : "boolean false");
  else if (tsn2_isstr(v)) { tsn2_bputs(b, "string \""); tsn2_str_utf8out(b, tsn2_s(v)); tsn2_bputs(b, "\""); }
  else if (tsn2_isbig(v)) tsn2_bputs(b, "bigint");
  else if (tsn2_issym(v)) tsn2_bputs(b, "symbol");
  else tsn2_bputs(b, tsn2_iscallable(v) ? "function" : "object");
}
// V8's NoSideEffectsToString for messages: strings as they are, symbols as Symbol(desc), objects #<Object>
TSN2_FN void tsn2_plain_text(TsnBuf2 *b, TsnV v) {
  if (tsn2_issym(v)) tsn2_str_utf8out(b, tsn2_sym_text(tsn2_sym(v)));
  else if (tsn2_isobj(v)) tsn2_bputs(b, tsn2_isarr(v) ? "#<Array>" : "#<Object>");
  else tsn2_str_utf8out(b, tsn2_tostr_s(v));
}
// raise TypeError `<head><text of v><tail>` (text: tsn2_typed_text when typed, else tsn2_plain_text)
TSN2_FN void tsn2_raise_type_v(const char *head, TsnV v, const char *tail, bool typed) {
  TsnBuf2 b = {0}; tsn2_bputs(&b, head);
  if (typed) tsn2_typed_text(&b, v); else tsn2_plain_text(&b, v);
  tsn2_bputs(&b, tail); tsn2_bput(&b, "", 1);
  tsn2_raise(1 /* TSN2_E_TYPE */, b.p); free(b.p);
}
TSN2_FN void tsn2_raise_not_iterable(TsnV v) { tsn2_raise_type_v("", v, " is not iterable (cannot read property Symbol(Symbol.iterator))", true); }
// the same check, raised as a catchable TypeError (false: the caller returns at once)
TSN2_FN bool tsn2_need_fn_r(TsnV f) { if (tsn2_iscallable(f)) return true; tsn2_raise_type_v("", f, " is not a function", true); return false; }
TSN2_FN TsnArr2 *tsn2_arr(TsnV v) { return (TsnArr2 *)tsn2_o(v); }
// an element read where a hole reads as undefined (Array.prototype has no index keys)
static inline TsnV tsn2_el(const TsnArr2 *a, uint32_t i) { TsnV v = tsn2_arr_get(a, i); return v == TSN2_HOLE ? TSN2_UNDEF : v; }
TSN2_FN void tsn2_arr_push1(TsnV a, TsnV x) { TsnArr2 *p = tsn2_arr(a); tsn2_arr_reserve(a, p->len + 1); tsn2_arr_append(tsn2_arr(a), x); }

// ---- ToPrimitive (ECMA-262 7.1.1; Date's own @@toPrimitive by kind) ----
TSN2_FN TsnV tsn2_toprim_exotic(TsnV v, int hint, bool *done);   // tsn2_iter.h: a user [Symbol.toPrimitive] method
TSN2_FNS TsnV tsn2_toprim(TsnV v, int hint) {
  if (!tsn2_isobj(v)) return v;
  { bool done = false; TsnV r = tsn2_toprim_exotic(v, hint, &done); if (done) return r; }
  if (hint == 0 && tsn2_o(v)->hc->kind == 12 /* TSN2_K_DATE */) hint = 2;   // Date's [Symbol.toPrimitive]: default is string
  static TsnStr2 *k_valueOf, *k_toString;
  if (!k_valueOf) { k_valueOf = tsn2_iname("valueOf"); k_toString = tsn2_iname("toString"); }
  TsnStr2 *order[2] = { hint == 2 ? k_toString : k_valueOf, hint == 2 ? k_valueOf : k_toString };
  for (int i = 0; i < 2; i++) {
    TsnV m = tsn2_getk(v, order[i]);
    if (tsn2_pend) return TSN2_UNDEF;
    if (!tsn2_iscallable(m)) continue;
    TsnV r = tsn2_call(m, v, 0, NULL);
    if (tsn2_pend) return TSN2_UNDEF;
    if (!tsn2_isobj(r)) return r;
  }
  tsn2_throw_type_r("%s", "Cannot convert object to primitive value");
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_toprim_str(TsnV v) { return tsn2_tostr(tsn2_toprim(v, 2)); }
TSN2_FN double tsn2_toprim_num(TsnV v) { return tsn2_tonum(tsn2_toprim(v, 1)); }

// ---- own keys in property order (OrdinaryOwnPropertyKeys for string keys): array indices ascending, then insertion order ----
typedef struct { TsnStr2 *k; uint32_t pos; double idx; } TsnKeyPos2;
TSN2_FN int tsn2_keypos_cmp(const void *a, const void *b) {
  const TsnKeyPos2 *x = (const TsnKeyPos2 *)a, *y = (const TsnKeyPos2 *)b;
  if (x->idx != y->idx) return x->idx < 0 ? 1 : y->idx < 0 ? -1 : (x->idx < y->idx ? -1 : 1);
  return x->pos < y->pos ? -1 : x->pos > y->pos;
}
// positions (into hc->keys) of o's own keys, in property order; enumerable ones only when enum_only. Caller frees.
TSN2_FN uint32_t *tsn2_own_order(TsnObj2 *o, bool enum_only, uint32_t *n_out) {
  if (o->hc->kind == TSN2_K_PROXY) { tsn2_unsup("enumerating the keys of a Proxy here (JSON / Object.assign / spread)"); return *n_out = 0, (uint32_t *)malloc(sizeof(uint32_t)); }
  if (o->hc->kind == TSN2_K_MODNS) { tsn2_unsup("enumerating the keys of a module namespace object here"); return *n_out = 0, (uint32_t *)malloc(sizeof(uint32_t)); }
  TsnHC2 *h = o->hc; uint32_t n = 0; bool any_idx = false;
  TsnKeyPos2 *kp = (TsnKeyPos2 *)malloc(sizeof(TsnKeyPos2) * (h->nkeys + 1));
  for (uint32_t i = 0; i < h->nkeys; i++) {
    if (enum_only && (tsn2_hc_attr(h, i) & TSN2_A_NOENUM)) continue;
    if (tsn2_key_private(h->keys[i]) || tsn2_key_symbol(h->keys[i])) continue;   // #names: never enumerated; symbols: not string keys
    int64_t ix = tsn2_index_key(h->keys[i]);
    if (h->kind == TSN2_K_FUNC && (h->keys[i] == tsn2_k_length || h->keys[i] == tsn2_k_name)) ix = 0x100000000ll + (h->keys[i] == tsn2_k_name);   // its first keys, whenever redefined
    kp[n].k = h->keys[i]; kp[n].pos = i; kp[n].idx = (double)ix; n++;
    if (ix >= 0) any_idx = true;
  }
  if (any_idx) qsort(kp, n, sizeof *kp, tsn2_keypos_cmp);
  uint32_t *r = (uint32_t *)malloc(sizeof(uint32_t) * (n + 1));
  for (uint32_t i = 0; i < n; i++) r[i] = kp[i].pos;
  free(kp); *n_out = n;
  return r;
}
TSN2_FN TsnV tsn2_proxy_enum_own(TsnV v, int kind);   // tsn2_proxy.h
// EnumerableOwnProperties(o, kind): kind 0 keys, 1 values, 2 entries — as a new array
TSN2_FN TsnV tsn2_enum_own(TsnV v, int kind) {
  if (tsn2_nullish(v)) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return TSN2_UNDEF; }   // callers check tsn2_pend
  TsnV r = tsn2_new_arr(0, NULL);
  if (tsn2_isstr(v)) {
    TsnStr2 *s = tsn2_s(v);
    for (uint32_t i = 0; i < s->len; i++) {
      TsnV k = tsn2_idxstr(i), x = tsn2_str_at(s, i);
      tsn2_arr_push1(r, kind == 0 ? k : kind == 1 ? x : tsn2_new_arr(2, (TsnV[]){k, x}));
    }
    return r;
  }
  if (!tsn2_isobj(v)) return r;
  TsnObj2 *o = tsn2_o(v);
  if (tsn2_plain_order(o)) {
    const TsnHC2 *h = o->hc;
    if (h->nkeys) tsn2_arr_reserve(r, h->nkeys);
    for (uint32_t i = 0; i < h->nkeys; i++) {
      TsnStr2 *k = h->keys[i];
      if (tsn2_key_symbol(k) || tsn2_key_private(k)) continue;
      int j = o->hc == h ? (int)i : tsn2_hc_find(o->hc, k);   // (a getter may have changed the object)
      uint8_t at = j < 0 ? TSN2_A_NOENUM : tsn2_hc_attr(o->hc, (uint32_t)j);
      if (at & TSN2_A_NOENUM) continue;
      if (kind == 0) { tsn2_arr_append(tsn2_arr(r), tsn2_sv(k)); continue; }
      TsnV x = at & TSN2_A_ACC ? tsn2_getk(v, k) : *tsn2_slot(o, (uint32_t)j);
      if (tsn2_pend) break;
      tsn2_arr_append(tsn2_arr(r), kind == 1 ? x : tsn2_new_arr(2, (TsnV[]){tsn2_sv(k), x}));
    }
    return r;
  }
  if (o->hc->kind == TSN2_K_PROXY) return tsn2_pxh.enum_own(v, kind);
  if (o->hc->kind == TSN2_K_MODNS) return tsn2_modns_enum_own(v, kind);
  if (o->hc->kind == TSN2_K_BYTES) {   // a typed array's elements are own enumerable properties
    int64_t len = tsn2_bytes_len(o);
    for (int64_t i = 0; i < len; i++) {
      TsnV k = tsn2_idxstr((uint32_t)i), x = TSN2_UNDEF; tsn2_bytes_get(o, i, &x);
      tsn2_arr_push1(r, kind == 0 ? k : kind == 1 ? x : tsn2_new_arr(2, (TsnV[]){k, x}));
    }
  }
  if (o->hc->kind == TSN2_K_ARRAY) {
    TsnArr2 *a = (TsnArr2 *)o;
    for (uint32_t i = 0; i < a->len; i++) {
      if (tsn2_arr_get(a, i) == TSN2_HOLE) continue;
      TsnV k = tsn2_idxstr(i), x = tsn2_arr_get(a, i);
      tsn2_arr_push1(r, kind == 0 ? k : kind == 1 ? x : tsn2_new_arr(2, (TsnV[]){k, x}));
    }
  }
  uint32_t n; uint32_t *ord = tsn2_own_order(o, true, &n);
  const TsnHC2 *h = o->hc;
  for (uint32_t j = 0; j < n; j++) {
    TsnStr2 *k = h->keys[ord[j]];
    if (kind == 0) { tsn2_arr_push1(r, tsn2_sv(k)); continue; }
    if (o->hc != h) {   // an accessor changed the object: is the key still there, and enumerable?
      int p = tsn2_hc_find(o->hc, k);
      if (p < 0 || (tsn2_hc_attr(o->hc, (uint32_t)p) & TSN2_A_NOENUM)) continue;
    }
    TsnV x = o->hc == h && h->kind == TSN2_K_PLAIN && !(tsn2_hc_attr(h, ord[j]) & TSN2_A_ACC) ? *tsn2_slot(o, ord[j]) : tsn2_getk(v, k);   // [[Get]]: accessors run
    if (tsn2_pend) break;
    tsn2_arr_push1(r, kind == 1 ? x : tsn2_new_arr(2, (TsnV[]){tsn2_sv(k), x}));
  }
  free(ord);
  return r;
}
// Object.keys(v).length without the array (src/lir_opt.rs keys_len: a keys call whose one use is its length). May throw.
TSN2_FN int64_t tsn2_keys_count(TsnV v) {
  if (tsn2_isobj(v) && tsn2_plain_order(tsn2_o(v))) {
    const TsnHC2 *h = tsn2_o(v)->hc; int64_t n = 0;
    for (uint32_t i = 0; i < h->nkeys; i++) {
      TsnStr2 *k = h->keys[i];
      if (tsn2_key_symbol(k) || tsn2_key_private(k) || (tsn2_hc_attr(h, i) & TSN2_A_NOENUM)) continue;
      n++;
    }
    return n;
  }
  TsnV r = tsn2_enum_own(v, 0);
  return tsn2_pend ? 0 : (int64_t)tsn2_arr(r)->len;
}

// ---- Object ----
TSN2_NATIVE(tsn2_object_call) { TSN2_UNUSED; TsnV v = TSN2_ARG(0); if (tsn2_isobj(v)) return v; if (tsn2_nullish(v)) return tsn2_ov(tsn2_new_plain(4)); return tsn2_primw_of(v); }
TSN2_FN TsnV tsn2_object_ctor(struct TsnFn2 *self_, int argc, const TsnV *argv, TsnV nt) { (void)nt; return tsn2_object_call(self_, TSN2_UNDEF, argc, argv); }
TSN2_NATIVE(tsn2_object_keys) { TSN2_UNUSED; return tsn2_enum_own(TSN2_ARG(0), 0); }
TSN2_NATIVE(tsn2_object_values) { TSN2_UNUSED; return tsn2_enum_own(TSN2_ARG(0), 1); }
TSN2_NATIVE(tsn2_object_entries) { TSN2_UNUSED; return tsn2_enum_own(TSN2_ARG(0), 2); }
TSN2_NATIVE(tsn2_object_assign) {
  TSN2_UNUSED; TsnV to = TSN2_ARG(0);
  if (tsn2_nullish(to)) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return TSN2_UNDEF; }
  if (!tsn2_isobj(to)) return tsn2_unsup("Object.assign to a primitive");
  for (int i = 1; i < argc; i++) {
    TsnV src = argv[i];
    if (tsn2_nullish(src) || (!tsn2_isobj(src) && !tsn2_isstr(src))) continue;
    if (tsn2_isobj(src) && tsn2_plain_order(tsn2_o(src))) { tsn2_copy_plain(to, src, true); if (tsn2_pend) return TSN2_UNDEF; continue; }
    TsnV ents = tsn2_enum_own(src, 2); if (tsn2_pend) return TSN2_UNDEF;
    TsnArr2 *e = tsn2_arr(ents);
    for (uint32_t j = 0; j < e->len; j++) { TsnArr2 *kv = tsn2_arr(tsn2_arr_get(e, j)); tsn2_setk(to, tsn2_key(tsn2_arr_get(kv, 0)), tsn2_arr_get(kv, 1)); if (tsn2_pend) return TSN2_UNDEF; }
    tsn2_assign_symbols(to, src);
  }
  return to;
}
TSN2_NATIVE(tsn2_object_fromentries) {
  TSN2_UNUSED; TsnV it = TSN2_ARG(0);
  if (tsn2_nullish(it)) { tsn2_throw_type_r("%s is not iterable (cannot read property Symbol(Symbol.iterator))", it == TSN2_NULL ? "null" : "undefined"); return TSN2_UNDEF; }
  if (!tsn2_isarr(it)) { it = tsn2_get_iterator(it); if (tsn2_pend) return TSN2_UNDEF; it = tsn2_iter_rest(it); if (tsn2_pend) return TSN2_UNDEF; }
  TsnV r = tsn2_ov(tsn2_new_plain(8)); TsnArr2 *a = tsn2_arr(it);
  for (uint32_t i = 0; i < a->len; i++) {
    TsnV e = tsn2_el(a, i);
    if (!tsn2_isobj(e)) { tsn2_raise_type_v("Iterator value ", e, " is not an entry object", false); return TSN2_UNDEF; }
    tsn2_def_own(r, tsn2_key(tsn2_getk(e, tsn2_iname("0"))), tsn2_getk(e, tsn2_iname("1")), 0);   // CreateDataPropertyOrThrow
  }
  return r;
}
// Object.prototype.toString: "[object Tag]" by built-in kind (a string @@toStringTag replaces it: tsn2_objproto_tostring)
TSN2_FN const char *tsn2_builtin_tag(TsnV v) {
  if (v == TSN2_UNDEF) return "Undefined";
  if (v == TSN2_NULL) return "Null";
  if (tsn2_isnum(v)) return "Number";
  if (tsn2_isstr(v)) return "String";
  if (v == TSN2_TRUE || v == TSN2_FALSE) return "Boolean";
  if (tsn2_issym(v)) return "Symbol";
  if (tsn2_isbig(v)) return "BigInt";
  switch (tsn2_o(v)->hc->kind) {
    case TSN2_K_ARRAY: return "Array";
    case TSN2_K_FUNC: return "Function";
    case TSN2_K_ERROR: return "Error";
    case 16: return "Arguments";  // TSN2_K_ARGS (tsn2_args.h)
    case TSN2_K_MAP: return "Map";
    case TSN2_K_SET: return "Set";
    case 12: return "Date";      // TSN2_K_DATE (tsn2_date.h)
    case 10: return "WeakMap";   // TSN2_K_WEAKMAP (tsn2_weak.h)
    case 11: return "WeakSet";   // TSN2_K_WEAKSET
    case 14: return "RegExp";    // TSN2_K_REGEXP (tsn2_regex.h)
    case TSN2_K_MODNS: return "Module";   // its @@toStringTag
    case 0x46: return "Promise";          // TSN2_K_PROMISE (tsn2_async.h; its prototype's @@toStringTag)
    case 0x47: return "Generator";        // TSN2_K_GEN
    case 0x48: return "AsyncGenerator";   // TSN2_K_AGEN
    case TSN2_K_PRIMW: return tsn2_primw_type(((TsnPrimW2 *)tsn2_o(v))->prim);
    default: return "Object";
  }
}
// with @@toStringTag: a string-valued tag on the object or its prototypes replaces the built-in tag
TSN2_NATIVE(tsn2_objproto_tostring) {
  TSN2_UNUSED;
  if (tsn2_isobj(t)) {
    static TsnStr2 *k_tag;
    if (!k_tag) k_tag = tsn2_sym(tsn2_getc(tsn2_getc(tsn2_ov(tsn2_global), "Symbol"), "toStringTag"));
    TsnV tag = tsn2_getk(t, k_tag); if (tsn2_pend) return TSN2_UNDEF;
    if (tsn2_isstr(tag)) { TsnSB2 b = {0}; for (const char *c = "[object "; *c; c++) tsn2_sb_unit(&b, (uint8_t)*c); tsn2_sb_str(&b, tsn2_s(tag)); tsn2_sb_unit(&b, ']'); return tsn2_sv(tsn2_sb_done(&b)); }
  }
  char b[40]; snprintf(b, sizeof b, "[object %s]", tsn2_builtin_tag(t)); return tsn2_sv(tsn2_cstr1(b));
}
TSN2_NATIVE(tsn2_objproto_valueof) { TSN2_UNUSED; if (tsn2_nullish(t)) tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return t; }
TSN2_NATIVE(tsn2_object_hasown);   // tsn2_proxy.h
TSN2_NATIVE(tsn2_objproto_hasown) {
  if (__builtin_expect(argc >= 1 && tsn2_isobj(t) && tsn2_isstr(argv[0]) && tsn2_o(t)->hc->kind == TSN2_K_PLAIN, 1))
    return tsn2_object_hasown(self_, TSN2_UNDEF, 2, (TsnV[]){ t, argv[0] });
  if (!tsn2_isobj(t) || tsn2_o(t)->hc->kind == TSN2_K_PROXY || tsn2_o(t)->hc->kind == TSN2_K_FUNC || tsn2_o(t)->hc->kind == TSN2_K_ERROR)
    return tsn2_object_hasown(self_, TSN2_UNDEF, 2, (TsnV[]){ t, TSN2_ARG(0) });
  TsnStr2 *k = tsn2_key(TSN2_ARG(0));
  if (tsn2_pend) return TSN2_UNDEF;
  TsnObj2 *o = tsn2_o(t);
  if (o->hc->kind == TSN2_K_ARRAY) { int64_t i = tsn2_index_key(k); if (i >= 0) return tsn2_bool(i < tsn2_arr(t)->len && tsn2_arr_get(tsn2_arr(t), i) != TSN2_HOLE); if (k == tsn2_k_length) return TSN2_TRUE; }
  if (o->hc->kind == TSN2_K_MODNS) return tsn2_bool(tsn2_modns_has(t, k));
  if (o->hc->kind == TSN2_K_BYTES) { int r = tsn2_bytes_has(o, k); if (r >= 0) return tsn2_bool(r); }
  return tsn2_bool(tsn2_hc_find(o->hc, k) >= 0);
}
// Function.prototype.call / apply / bind
TSN2_FN bool tsn2_iscallable(TsnV v);
TSN2_FN bool tsn2_fn_this_check(TsnV t, const char *m) {   // false: TypeError raised
  if (tsn2_iscallable(t)) return true;
  if (tsn2_issym(t)) { tsn2_unsup("the TypeError of Function.prototype.call / apply on a symbol"); return false; }
  char b[160]; snprintf(b, sizeof b, "Function.prototype.%s was called on %s, which is %s and not a function", m,
    tsn2_isobj(t) ? "#<Object>" : tsn2_str_cstr(tsn2_tostr_s(t)), tsn2_isobj(t) ? "an object" : tsn2_isstr(t) ? "a string" : tsn2_isnum(t) ? "a number" : t == TSN2_TRUE || t == TSN2_FALSE ? "a boolean" : t == TSN2_NULL ? "null" : t == TSN2_UNDEF ? "a undefined" : "a bigint");
  tsn2_throw_type_r("%s", b);
  return false;
}
TSN2_FN TsnArr2 *tsn2_this_arr_ro(TsnV t);   // tsn2_args.h: an array, or a snapshot of an array-like
TSN2_NATIVE(tsn2_fnproto_call) { TSN2_UNUSED; if (!tsn2_fn_this_check(t, "call")) return TSN2_UNDEF; return tsn2_call(t, TSN2_ARG(0), argc > 1 ? argc - 1 : 0, argc > 1 ? argv + 1 : NULL); }
TSN2_NATIVE(tsn2_fnproto_apply) {
  TSN2_UNUSED; if (!tsn2_fn_this_check(t, "apply")) return TSN2_UNDEF;
  TsnV args = TSN2_ARG(1);
  if (tsn2_nullish(args)) return tsn2_call(t, TSN2_ARG(0), 0, NULL);
  if (!tsn2_isarr(args) && !tsn2_isobj(args)) { tsn2_throw_type_r("%s", "CreateListFromArrayLike called on non-object"); return TSN2_UNDEF; }
  if (!tsn2_isarr(args) && tsn2_o(args)->hc->kind == TSN2_K_FUNC) return tsn2_unsup("Function.prototype.apply with a function as the argument list");
  if (!tsn2_isarr(args)) {
    TsnObj2 *o = tsn2_o(args); TsnHC2 *h = o->hc;
    if (h->kind == 16 /* TSN2_K_ARGS */ && !(h->oflags & TSN2_HC_DICT) && h->nkeys >= 3 && h->keys[h->nkeys - 3] == tsn2_k_length) {
      uint32_t n = h->nkeys - 3;
      if (!(tsn2_hc_attr(h, n) & TSN2_A_ACC) && *tsn2_slot(o, n) == tsn2_num(n)) {
        bool plain = true;
        for (uint32_t i = 0; i < n; i++) {
          if ((tsn2_hc_attr(h, i) & TSN2_A_ACC) || tsn2_index_key(h->keys[i]) != (int64_t)i) { plain = false; break; }
        }
        if (plain) {
          TsnV sb[16], *v = n <= 16 ? sb : (TsnV *)malloc(sizeof(TsnV) * (n + 1));
          for (uint32_t i = 0; i < n; i++) v[i] = *tsn2_slot(o, i);
          TSN2_TMP_ROOTS(v, n);
          TsnV r = tsn2_call(t, TSN2_ARG(0), (int)n, v);
          if (v != sb) free(v);
          return r;
        }
      }
    }
  }
  TsnArr2 *a = tsn2_this_arr_ro(args); if (!a) return TSN2_UNDEF;   // CreateListFromArrayLike (tsn2_args.h)
  TsnV sb[16], *v = a->len <= 16 ? sb : (TsnV *)malloc(sizeof(TsnV) * (a->len + 1));
  for (uint32_t i = 0; i < a->len; i++) v[i] = tsn2_el(a, i);
  TSN2_TMP_ROOTS(v, a->len);
  TsnV r = tsn2_call(t, TSN2_ARG(0), (int)a->len, v);
  if (v != sb) free(v);
  return r;
}
// a bound function: env = [target, boundThis, boundArgs...]. The argument list is in `sb` (16 values) when it fits.
TSN2_FN TsnV *tsn2_bound_args(TsnFn2 *self, int argc, const TsnV *argv, int *n, TsnV *sb) {
  int nb = (int)self->nenv - 2;
  TsnV *v = nb + argc <= 16 ? sb : (TsnV *)malloc(sizeof(TsnV) * (size_t)(nb + argc + 1));
  for (int i = 0; i < nb; i++) v[i] = self->env[2 + i];
  for (int i = 0; i < argc; i++) v[nb + i] = argv[i];
  *n = nb + argc;
  return v;
}
TSN2_FN TsnV tsn2_bound_call(struct TsnFn2 *self, TsnV t, int argc, const TsnV *argv) {
  (void)t; int n; TsnV sb[16]; TsnV *v = tsn2_bound_args(self, argc, argv, &n, sb);
  TSN2_TMP_ROOTS(v, (size_t)n);
  TsnV r = tsn2_call(self->env[0], self->env[1], n, v); if (v != sb) free(v); return r;
}
TSN2_FN TsnV tsn2_bound_construct(struct TsnFn2 *self, int argc, const TsnV *argv, TsnV nt) {
  int n; TsnV sb[16]; TsnV *v = tsn2_bound_args(self, argc, argv, &n, sb);
  TSN2_TMP_ROOTS(v, (size_t)n);
  if (nt == tsn2_ov((TsnObj2 *)self)) nt = self->env[0];
  TsnV r = tsn2_construct(self->env[0], n, v, nt, tsn2_s(tsn2_cs("target"))); if (v != sb) free(v); return r;
}
TSN2_FN bool tsn2_isctor(TsnV v);
static inline void tsn2_fn_setlen(TsnFn2 *f, double n);
// "bound <name>": interned (a function's name is a C string it keeps; was a malloc per bind, never freed)
TSN2_FN bool tsn2_bound_ascii(TsnStr2 *f) { for (uint32_t i = 0; i < f->len; i++) if ((uint8_t)f->b[i] - 1u >= 0x7Fu) return false; return true; }
TSN2_FN const char *tsn2_bound_name(TsnV nm) {
  char sb[128];
  if (tsn2_isstr(nm)) {
    TsnStr2 *f = tsn2_flat(tsn2_s(nm));
    if (f->kind == TSN2_S1 && f->len <= sizeof sb - 8 && tsn2_bound_ascii(f)) {   // (the name is UTF-8: ASCII is its own)
      memcpy(sb, "bound ", 6); memcpy(sb + 6, f->b, f->len);
      TsnStr2 *r = tsn2_intern(sb, 6 + (size_t)f->len);
      if (r->kind == TSN2_S1) return r->b;   // (the same units held two-byte: a C string of its own below)
    }
  }
  char *base = tsn2_isstr(nm) ? tsn2_str_cstr(tsn2_s(nm)) : strdup("");
  size_t n = strlen(base); char *name = (char *)malloc(n + 7); memcpy(name, "bound ", 6); memcpy(name + 6, base, n + 1);
  free(base);
  return name;
}
TSN2_NATIVE(tsn2_fnproto_bind) {
  TSN2_UNUSED; if (!tsn2_fn_this_check(t, "bind")) return TSN2_UNDEF;
  int nb = argc > 1 ? argc - 1 : 0;
  TsnV sb[16];
  TsnV *env = nb + 2 <= 16 ? sb : (TsnV *)malloc(sizeof(TsnV) * (size_t)(nb + 2));
  env[0] = t; env[1] = TSN2_ARG(0);
  for (int i = 0; i < nb; i++) env[2 + i] = argv[1 + i];
  TSN2_TMP_ROOTS(env, (size_t)(nb + 2));   // the name lookup may collect
  TsnV tl = tsn2_getk(env[0], tsn2_k_length);
  if (tsn2_pend) { if (env != sb) free(env); return TSN2_UNDEF; }
  const char *name = tsn2_bound_name(tsn2_getk(t, tsn2_k_name));
  TsnV f = tsn2_closure_cv(tsn2_bound_call, tsn2_isctor(t) ? tsn2_bound_construct : NULL, name, (uint32_t)(nb + 2), env);
  if (env != sb) free(env);
  if (tsn2_isnum(tl)) tsn2_fn_setlen((TsnFn2 *)tsn2_o(f), tsn2_toint(tl) - nb);   // max(0, target length - bound arguments)
  return f;
}
// Function.prototype.toString: built-ins (the runtime's C functions, and lib/js functions marked TSN2_FN_BUILTIN) are
// "function name() { [native code] }" (a bound function: "function () { [native code] }", as V8); a function of the
// program needs its source text (refused)
TSN2_NATIVE(tsn2_fnproto_tostring) {
  TSN2_UNUSED;
  return tsn2_fnsrc_tostring(t);   // tsn2_fnsrc.h
}
// Function(...) / new Function(...): v2 compiles ahead of time and cannot generate code from strings. A catchable EvalError
// (what V8 throws when code generation from strings is disallowed), marked as a v2 limit, so a program that probes for
// it (typebox's Environment.CanEvaluate: try { new Function(...) } catch { ...another path }) takes its other path, and
// one that does not catch it stops with the message.
TSN2_VAR const char *tsn2_fn_codegen_msg TSN2_I(= "v2: code generation from strings (Function / new Function) not supported yet");
TSN2_NATIVE(tsn2_function_call) { TSN2_UNUSED; tsn2_raise(5 /* TSN2_E_EVAL */, tsn2_fn_codegen_msg); return TSN2_UNDEF; }
TSN2_FN TsnV tsn2_function_ctor(struct TsnFn2 *self, int argc, const TsnV *argv, TsnV nt) {
  (void)self; (void)argc; (void)argv; (void)nt; tsn2_raise(5 /* TSN2_E_EVAL */, tsn2_fn_codegen_msg); return TSN2_UNDEF;
}

// ---- Boolean ----
TSN2_NATIVE(tsn2_boolean_call) { TSN2_UNUSED; return tsn2_bool(tsn2_truthy(TSN2_ARG(0))); }
TSN2_NATIVE(tsn2_boolproto_tostring) { TSN2_UNUSED; if (tsn2_is_primw(t) && tsn2_isbool(tsn2_primw_unwrap(t))) t = tsn2_primw_unwrap(t); if (t != TSN2_TRUE && t != TSN2_FALSE) { tsn2_throw_type_r("%s", "Boolean.prototype.toString requires that 'this' be a Boolean"); return TSN2_UNDEF; } return tsn2_tostr(t); }
TSN2_NATIVE(tsn2_boolproto_valueof) { TSN2_UNUSED; if (tsn2_is_primw(t) && tsn2_isbool(tsn2_primw_unwrap(t))) t = tsn2_primw_unwrap(t); if (t != TSN2_TRUE && t != TSN2_FALSE) { tsn2_throw_type_r("%s", "Boolean.prototype.valueOf requires that 'this' be a Boolean"); return TSN2_UNDEF; } return t; }

// ---- Number ----
TSN2_FN double tsn2_this_num(TsnV t, const char *m) {
  if (tsn2_is_primw(t) && tsn2_isnum(tsn2_primw_unwrap(t))) t = tsn2_primw_unwrap(t);
  if (!tsn2_isnum(t)) { char b[160]; snprintf(b, sizeof b, "%s requires that 'this' be a Number", m); tsn2_throw_type_r("%s", b); return 0; }   // callers check tsn2_pend
  return tsn2_d(t);
}
TSN2_NATIVE(tsn2_number_call) {
  TSN2_UNUSED; if (!argc) return tsn2_num(0);
  TsnV v = tsn2_isobj(argv[0]) ? tsn2_toprim(argv[0], 1) : argv[0];
  if (tsn2_isbig(v)) { size_t n; char *d = tsn2_big_dec(tsn2_b(v), &n); d = (char *)realloc(d, n + 1); d[n] = 0; double x = strtod(d, NULL); free(d); return tsn2_num(x); }   // correctly rounded
  return tsn2_isnum(v) ? v : tsn2_num(tsn2_tonum(v));
}
TSN2_NATIVE(tsn2_number_isinteger) { TSN2_UNUSED; TsnV v = TSN2_ARG(0); if (!tsn2_isnum(v)) return TSN2_FALSE; double d = tsn2_d(v); return tsn2_bool(isfinite(d) && trunc(d) == d); }
TSN2_NATIVE(tsn2_number_issafeinteger) { TSN2_UNUSED; TsnV v = TSN2_ARG(0); if (!tsn2_isnum(v)) return TSN2_FALSE; double d = tsn2_d(v); return tsn2_bool(isfinite(d) && trunc(d) == d && fabs(d) <= 9007199254740991.0); }
TSN2_NATIVE(tsn2_number_isfinite) { TSN2_UNUSED; TsnV v = TSN2_ARG(0); return tsn2_bool(tsn2_isnum(v) && isfinite(tsn2_d(v))); }
TSN2_NATIVE(tsn2_number_isnan) { TSN2_UNUSED; TsnV v = TSN2_ARG(0); return tsn2_bool(tsn2_isnum(v) && tsn2_d(v) != tsn2_d(v)); }
TSN2_NATIVE(tsn2_global_isnan) { TSN2_UNUSED; double d = tsn2_tonum(TSN2_ARG(0)); return tsn2_bool(d != d); }
// a native that ignores its receiver called with one argument, out of line (OOp::CallNative of src/lir_opt.rs NUM_FAST:
// a site's slow path is one call with two register arguments)
TSN2_FN __attribute__((noinline)) TsnV tsn2_native1(TsnCode2 f, TsnV a) { return f(NULL, TSN2_UNDEF, 1, &a); }
TSN2_NATIVE(tsn2_global_isfinite) { TSN2_UNUSED; return tsn2_bool(isfinite(tsn2_tonum(TSN2_ARG(0)))); }

// Number::toString(radix) for radix != 10 (V8 DoubleToRadixCString: shortest digits that read back to the same double)
TSN2_FNS TsnStr2 *tsn2_num_radix(double value, int radix) {
  static const char chars[] = "0123456789abcdefghijklmnopqrstuvwxyz";
  enum { K = 2200 };
  char buffer[K]; int ic = K / 2, fc = ic;
  bool negative = value < 0; if (negative) value = -value;
  if (value < 9007199254740992.0 && value == (double)(uint64_t)value) {   // an integer
    uint64_t n = (uint64_t)value;
    do buffer[--ic] = chars[n % (unsigned)radix]; while (n /= (unsigned)radix);
    if (negative) buffer[--ic] = '-';
    return tsn2_str1(buffer + ic, (size_t)(fc - ic));
  }
  double integer = floor(value), fraction = value - integer;
  double delta = 0.5 * (nextafter(value, INFINITY) - value);
  double mind = nextafter(0.0, 1.0); if (delta < mind) delta = mind;
  if (fraction >= delta) {
    buffer[fc++] = '.';
    do {
      fraction *= radix; delta *= radix;
      int digit = (int)fraction;
      buffer[fc++] = chars[digit];
      fraction -= digit;
      if (fraction > 0.5 || (fraction == 0.5 && (digit & 1))) {
        if (fraction + delta > 1) {
          for (;;) {
            fc--;
            if (fc == K / 2) { integer += 1; break; }
            char c = buffer[fc]; int d = c > '9' ? (c - 'a' + 10) : (c - '0');
            if (d + 1 < radix) { buffer[fc++] = chars[d + 1]; break; }
          }
          break;
        }
      }
    } while (fraction >= delta);
  }
  for (;;) { int e; frexp(integer / radix, &e); if (e - 53 > 0) { integer /= radix; buffer[--ic] = '0'; } else break; }
  do {
    double rem = fmod(integer, radix);
    buffer[--ic] = chars[(int)rem];
    integer = (integer - rem) / radix;
  } while (integer > 0);
  if (negative) buffer[--ic] = '-';
  return tsn2_str1(buffer + ic, (size_t)(fc - ic));
}
TSN2_NATIVE(tsn2_numproto_tostring) {
  TSN2_UNUSED; double d = tsn2_this_num(t, "Number.prototype.toString"); if (tsn2_pend) return TSN2_UNDEF;
  TsnV rv = TSN2_ARG(0);
  double r = rv == TSN2_UNDEF ? 10 : tsn2_toint_d(tsn2_tonum(rv));
  if (r < 2 || r > 36) { tsn2_throw_range("toString() radix argument must be between 2 and 36"); return TSN2_UNDEF; }
  if (r == 10 || d != d || isinf(d)) return tsn2_tostr(tsn2_num(d));
  if (d == 0) return tsn2_cs("0");
  return tsn2_sv(tsn2_num_radix(d, (int)r));
}
TSN2_NATIVE(tsn2_numproto_valueof) { TSN2_UNUSED; double d = tsn2_this_num(t, "Number.prototype.valueOf"); return tsn2_pend ? TSN2_UNDEF : tsn2_num(d); }
// exact decimal expansion of |x| (glibc prints doubles exactly): digits before and after the point
TSN2_FN char *tsn2_exact_dec(double x, size_t *intlen) {
  size_t cap = 1200; char *b = (char *)malloc(cap);
  int n = snprintf(b, cap, "%.1100f", fabs(x));
  if (n < 0 || (size_t)n >= cap) { b = (char *)realloc(b, (size_t)n + 1); snprintf(b, (size_t)n + 1, "%.1100f", fabs(x)); }
  *intlen = (size_t)(strchr(b, '.') - b);
  return b;
}
// round the digit string d (len n, all digits) half-up at position keep: returns new string (may gain a leading 1)
TSN2_FN char *tsn2_round_digits(const char *d, size_t n, size_t keep, bool *carry_out) {
  char *r = (char *)malloc(keep + 2); memcpy(r + 1, d, keep); r[0] = '0'; r[keep + 1] = 0;
  bool up = keep < n && d[keep] >= '5';
  if (up) { size_t i = keep; while (i > 0) { if (r[i] == '9') { r[i] = '0'; i--; } else { r[i]++; break; } } if (i == 0) r[0] = '1'; }
  *carry_out = r[0] == '1';
  return r;
}
// methods that exist in Node but not here yet: an explicit unsupported exit instead of "is not a function"
TSN2_NATIVE(tsn2_unsup_toexp) { TSN2_UNUSED; return tsn2_unsup("Number.prototype.toExponential"); }
TSN2_NATIVE(tsn2_unsup_normalize) { TSN2_UNUSED; return tsn2_unsup("String.prototype.normalize"); }
// the decimal text of x >= 0 with f digits after the point, exact, ties up (toFixed); 0: not for this (x >= 2^63, below 2^-64, f > 18)
TSN2_FNS size_t tsn2_fixed(double x, unsigned f, char *out) {
  uint64_t b; memcpy(&b, &x, 8);
  int e = (int)(b >> 52) - 1075;   // x = m * 2^e
  uint64_t m = (b & 0xFFFFFFFFFFFFFull) | 0x10000000000000ull, in;
  if (f > 18 || e > 10) return 0;
  char d[40]; size_t n = 0, o = 0;
  if (x == 0) { m = 0; e = 0; }
  if (e < -116) return 0;
  unsigned s = e < 0 ? (unsigned)-e : 0;
  in = e >= 0 ? m << e : s < 64 ? m >> s : 0;
  unsigned __int128 one = (unsigned __int128)1 << s, r = s ? (unsigned __int128)m & (one - 1) : 0;   // the fraction, in 2^-s: below 2^116
  for (unsigned i = 0; i < f; i++) { r *= 10; d[n++] = (char)('0' + (int)(r >> s)); r &= one - 1; }
  if (s && r >= one >> 1) {
    size_t i = n;
    while (i && d[i - 1] == '9') d[--i] = '0';
    if (i) d[i - 1]++; else in++;
  }
  char t[24]; size_t k = 0;
  do t[k++] = (char)('0' + in % 10); while (in /= 10);
  while (k) out[o++] = t[--k];
  if (f) { out[o++] = '.'; memcpy(out + o, d, n); o += n; }
  return o;
}
TSN2_NATIVE(tsn2_numproto_tofixed) {
  TSN2_UNUSED; double x = tsn2_this_num(t, "Number.prototype.toFixed"); if (tsn2_pend) return TSN2_UNDEF;
  double f = tsn2_toint_d(tsn2_tonum(TSN2_ARG(0)));
  if (f < 0 || f > 100) { tsn2_throw_range("toFixed() digits argument must be between 0 and 100"); return TSN2_UNDEF; }
  if (x != x) return tsn2_cs("NaN");
  if (fabs(x) >= 1e21 || isinf(x)) return tsn2_tostr(tsn2_num(x));
  char fx[64]; fx[0] = '-';
  size_t fn = tsn2_fixed(fabs(x), (unsigned)f, fx + 1);
  if (fn) return tsn2_sv(tsn2_str1(x < 0 ? fx : fx + 1, x < 0 ? fn + 1 : fn));
  size_t il; char *e = tsn2_exact_dec(x, &il);
  // digits = integer part + fraction digits; keep il + f of them, half-up on the exact value (ties: larger n)
  size_t nd = strlen(e) - 1; char *dg = (char *)malloc(nd + 1); memcpy(dg, e, il); memcpy(dg + il, e + il + 1, nd - il); dg[nd] = 0;
  bool carry; char *r = tsn2_round_digits(dg, nd, il + (size_t)f, &carry);
  TsnBuf2 b = {0};
  // sign: x < 0 prints '-' (also when it rounds to zero: (-0.0001).toFixed(2) = "-0.00"); -0 prints no sign
  if (x < 0) tsn2_bputs(&b, "-");
  const char *start = carry ? r : r + 1; size_t ilen = il + (carry ? 1 : 0);
  // strip leading zeros of the integer part (keep one)
  size_t z = 0; while (z + 1 < ilen && start[z] == '0') z++;
  tsn2_bput(&b, start + z, ilen - z);
  if (f > 0) { tsn2_bputs(&b, "."); tsn2_bput(&b, start + ilen, (size_t)f); }
  TsnStr2 *s = tsn2_str1(b.p, b.n);
  free(b.p); free(r); free(dg); free(e);
  return tsn2_sv(s);
}
TSN2_NATIVE(tsn2_numproto_toprecision) {
  TSN2_UNUSED; double x = tsn2_this_num(t, "Number.prototype.toPrecision"); if (tsn2_pend) return TSN2_UNDEF;
  if (TSN2_ARG(0) == TSN2_UNDEF) return tsn2_tostr(tsn2_num(x));
  double pd = tsn2_toint_d(tsn2_tonum(TSN2_ARG(0)));
  if (x != x || isinf(x)) return tsn2_tostr(tsn2_num(x));
  if (pd < 1 || pd > 100) { tsn2_throw_range("toPrecision() argument must be between 1 and 100"); return TSN2_UNDEF; }
  int p = (int)pd; TsnBuf2 b = {0};
  if (x < 0) { tsn2_bputs(&b, "-"); x = -x; }
  char *digits; int e;
  if (x == 0) { digits = (char *)malloc((size_t)p + 1); memset(digits, '0', (size_t)p); digits[p] = 0; e = 0; }
  else {
    size_t il; char *ex = tsn2_exact_dec(x, &il);
    size_t nd = strlen(ex) - 1; char *dg = (char *)malloc(nd + 1); memcpy(dg, ex, il); memcpy(dg + il, ex + il + 1, nd - il); dg[nd] = 0;
    size_t lead = 0; while (lead < nd && dg[lead] == '0') lead++;
    e = (int)il - (int)lead - 1;   // exponent of the first significant digit
    bool carry; char *r = tsn2_round_digits(dg + lead, nd - lead, (size_t)p, &carry);
    digits = (char *)malloc((size_t)p + 1);
    if (carry) { memcpy(digits, r, (size_t)p); e++; } else memcpy(digits, r + 1, (size_t)p);
    digits[p] = 0; free(r); free(dg); free(ex);
  }
  if (e < -6 || e >= p) {
    tsn2_bput(&b, digits, 1);
    if (p > 1) { tsn2_bputs(&b, "."); tsn2_bput(&b, digits + 1, (size_t)p - 1); }
    char eb[16]; snprintf(eb, sizeof eb, "e%c%d", e >= 0 ? '+' : '-', abs(e)); tsn2_bputs(&b, eb);
  } else if (e == p - 1) tsn2_bput(&b, digits, (size_t)p);
  else if (e >= 0) { tsn2_bput(&b, digits, (size_t)e + 1); tsn2_bputs(&b, "."); tsn2_bput(&b, digits + e + 1, (size_t)(p - e - 1)); }
  else { tsn2_bputs(&b, "0."); for (int i = 0; i < -(e + 1); i++) tsn2_bputs(&b, "0"); tsn2_bput(&b, digits, (size_t)p); }
  TsnStr2 *s = tsn2_str1(b.p, b.n); free(b.p); free(digits);
  return tsn2_sv(s);
}

// parseFloat: the longest prefix that is a StrDecimalLiteral
TSN2_NATIVE(tsn2_global_parsefloat) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0)));
  uint32_t i = 0, n = s->len;
  while (i < n && tsn2_is_jsws(tsn2_cu(s, i))) i++;
  char buf[512]; size_t k = 0;
  uint32_t j = i;
  if (j < n && (tsn2_cu(s, j) == '+' || tsn2_cu(s, j) == '-')) buf[k++] = (char)tsn2_cu(s, j++);
  static const char inf[] = "Infinity";
  bool isinf_ = true; for (int q = 0; q < 8; q++) if (j + q >= n || tsn2_cu(s, j + q) != (uint16_t)inf[q]) { isinf_ = false; break; }
  if (isinf_) return tsn2_num(k && buf[0] == '-' ? -INFINITY : INFINITY);
  size_t md = 0, mark;
  while (j < n && tsn2_cu(s, j) >= '0' && tsn2_cu(s, j) <= '9') { if (k < 400) buf[k++] = (char)tsn2_cu(s, j); md++; j++; }
  if (j < n && tsn2_cu(s, j) == '.') { if (k < 400) buf[k++] = '.'; j++; while (j < n && tsn2_cu(s, j) >= '0' && tsn2_cu(s, j) <= '9') { if (k < 400) buf[k++] = (char)tsn2_cu(s, j); md++; j++; } }
  if (!md) return tsn2_num(NAN);
  mark = k;
  if (j < n && (tsn2_cu(s, j) | 32) == 'e') {
    size_t kk = k; buf[kk++] = 'e'; uint32_t jj = j + 1;
    if (jj < n && (tsn2_cu(s, jj) == '+' || tsn2_cu(s, jj) == '-')) buf[kk++] = (char)tsn2_cu(s, jj++);
    size_t ed = 0; while (jj < n && tsn2_cu(s, jj) >= '0' && tsn2_cu(s, jj) <= '9' && kk < 500) { buf[kk++] = (char)tsn2_cu(s, jj++); ed++; }
    if (ed) mark = kk;
  }
  buf[mark] = 0;
  return tsn2_num(strtod(buf, NULL));
}
// parseInt (ECMA-262 19.2.5)
// eval: a non-string is returned as it is (the specification); source text would need a compiler at run time
// (a catchable EvalError, as Function(...) below: a program that probes for it takes its other path)
TSN2_NATIVE(tsn2_global_eval) { TSN2_UNUSED; if (!tsn2_isstr(TSN2_ARG(0))) return TSN2_ARG(0); tsn2_raise(5 /* TSN2_E_EVAL */, "v2: code generation from strings (eval) not supported yet"); return TSN2_UNDEF; }
TSN2_NATIVE(tsn2_global_parseint) {
  TSN2_UNUSED;
  {   // a one-byte string of at most 13 units starting with a digit (not "0x"), radix 10 / 16 / none: the digits as an integer
      // (13 digits are below 2^53 in either radix, so the value is exact)
    TsnV a0 = TSN2_ARG(0), a1 = TSN2_ARG(1);
    if (tsn2_isstr(a0) && (a1 == TSN2_UNDEF || (tsn2_isnum(a1) && (tsn2_d(a1) == 16 || tsn2_d(a1) == 10)))) {
      TsnStr2 *s0 = tsn2_s(a0); uint32_t o, n = s0->len; TsnStr2 *f = tsn2_flat_at(s0, &o);
      if (f->kind == TSN2_S1 && n && n <= 13) {
        const uint8_t *p = (const uint8_t *)tsn2_s1p(f) + o; unsigned R = a1 == TSN2_UNDEF ? 10 : (unsigned)tsn2_d(a1);
        if ((unsigned)(p[0] - '0') < 10 && !(n > 1 && p[0] == '0' && (p[1] | 32) == 'x')) {
          uint64_t m = 0;
          for (uint32_t i = 0; i < n; i++) {
            unsigned c = p[i], d = c - '0' < 10 ? c - '0' : (c | 32) - 'a' < 26 ? (c | 32) - 'a' + 10 : 99;
            if (d >= R) break;
            m = m * R + d;
          }
          return tsn2_num((double)m);
        }
      }
    }
  }
  TsnStr2 *s = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0)));
  int32_t R = tsn2_toi32(tsn2_tonum(TSN2_ARG(1)));
  uint32_t i = 0, n = s->len;
  while (i < n && tsn2_is_jsws(tsn2_cu(s, i))) i++;
  int sign = 1;
  if (i < n && (tsn2_cu(s, i) == '+' || tsn2_cu(s, i) == '-')) { if (tsn2_cu(s, i) == '-') sign = -1; i++; }
  bool strip = true;
  if (R != 0) { if (R < 2 || R > 36) return tsn2_num(NAN); if (R != 16) strip = false; } else R = 10;
  if (strip && i + 1 < n && tsn2_cu(s, i) == '0' && (tsn2_cu(s, i + 1) | 32) == 'x') { i += 2; R = 16; }
  uint32_t st = i;
  while (i < n) {
    uint16_t c = tsn2_cu(s, i); int d = c >= '0' && c <= '9' ? c - '0' : (c | 32) >= 'a' && (c | 32) <= 'z' ? (c | 32) - 'a' + 10 : 99;
    if (d >= R) break;
    i++;
  }
  if (i == st) return tsn2_num(NAN);
  double v;
  if (R == 10) {   // decimal: correctly rounded (V8 uses strtod for radix 10)
    char *b = (char *)malloc(i - st + 1); for (uint32_t q = st; q < i; q++) b[q - st] = (char)tsn2_cu(s, q); b[i - st] = 0;
    v = strtod(b, NULL); free(b);
  } else if ((R & (R - 1)) == 0) {   // power of two radix: exact with round-half-even on the bits (V8 InternalStringToIntDouble)
    int bits = R == 2 ? 1 : R == 4 ? 2 : R == 8 ? 3 : R == 16 ? 4 : 5;
    // accumulate up to 53 significant bits exactly, then round
    uint64_t m = 0; int exp = 0; uint32_t q = st;
    while (q < i && tsn2_cu(s, q) == '0') q++;
    int over = 0; bool sticky = false; int dropped_top = -1;
    for (; q < i; q++) {
      uint16_t c = tsn2_cu(s, q); int d = c <= '9' ? c - '0' : (c | 32) - 'a' + 10;
      if (!over) {
        m = (m << bits) | (uint64_t)d;
        if (m >> 53) {   // too many bits: shift the excess out, remembering the rounding bits
          int extra = 0; while ((m >> extra) >> 53) extra++;
          uint64_t lost = m & ((1ull << extra) - 1);
          dropped_top = (int)((lost >> (extra - 1)) & 1); sticky = (lost & ((1ull << (extra - 1)) - 1)) != 0;
          m >>= extra; exp = extra; over = 1;
        }
      } else { exp += bits; if (d) sticky = true; }
    }
    if (over && dropped_top == 1 && (sticky || (m & 1))) { m++; if (m >> 53) { m >>= 1; exp++; } }
    v = ldexp((double)m, exp);
  } else {
    // other radixes: V8's NumberParseIntHelper::HandleGenericCase: parts whose multiplier stays within 32 bits
    // (0xFFFFFFFF / 36), each folded in as v = v * multiplier + part in double
    v = 0;
    for (uint32_t q = st; q < i;) {
      uint32_t part = 0, mult = 1;
      while (q < i) {
        uint32_t m = mult * (uint32_t)R;
        if (m > 0xFFFFFFFFu / 36) break;
        uint16_t c = tsn2_cu(s, q); int d = c <= '9' ? c - '0' : (c | 32) - 'a' + 10;
        part = part * (uint32_t)R + (uint32_t)d; mult = m; q++;
      }
      v = v * (double)mult + part;
    }
  }
  return tsn2_num(sign * v);
}

// ---- Math ----
TSN2_VAR uint64_t tsn2_rng_s[2];
TSN2_FN double tsn2_random(void) {
  if (!tsn2_rng_s[0] && !tsn2_rng_s[1]) { tsn2_rng_s[0] = (uint64_t)time(NULL) * 0x9E3779B97F4A7C15ull ^ (uint64_t)(uintptr_t)&tsn2_rng_s; tsn2_rng_s[1] = tsn2_rng_s[0] * 0xBF58476D1CE4E5B9ull + 1; }
  uint64_t s1 = tsn2_rng_s[0], s0 = tsn2_rng_s[1];
  tsn2_rng_s[0] = s0; s1 ^= s1 << 23; s1 ^= s1 >> 17; s1 ^= s0; s1 ^= s0 >> 26; tsn2_rng_s[1] = s1;
  return (double)((tsn2_rng_s[0] + tsn2_rng_s[1]) >> 11) / 9007199254740992.0;
}
// cbrt as V8 computes it (fdlibm / FreeBSD s_cbrt.c: correctly rounded where glibc is off by an ulp, e.g. cbrt(27))
TSN2_FN double tsn2_cbrt(double x) {
  const uint32_t B1 = 715094163, B2 = 696219795;
  const double P0 = 1.87595182427177009643, P1 = -1.88497979543377169875, P2 = 1.621429720105354466140, P3 = -0.758397934778766047437, P4 = 0.145996192886612446982;
  uint64_t bits; memcpy(&bits, &x, 8);
  uint32_t hx = (uint32_t)(bits >> 32), low = (uint32_t)bits, sign = hx & 0x80000000u; hx ^= sign;
  if (hx >= 0x7ff00000u) return x + x;
  double t = 0.0, r, s, w;
  if (hx < 0x00100000u) {
    if ((hx | low) == 0) return x;
    uint64_t tb = (uint64_t)0x43500000u << 32; memcpy(&t, &tb, 8); t *= x;
    memcpy(&tb, &t, 8); uint32_t high = (uint32_t)(tb >> 32);
    tb = (uint64_t)(sign | ((high & 0x7fffffffu) / 3 + B2)) << 32; memcpy(&t, &tb, 8);
  } else { uint64_t tb = (uint64_t)(sign | (hx / 3 + B1)) << 32; memcpy(&t, &tb, 8); }
  r = (t * t) * (t / x);
  t = t * ((P0 + r * (P1 + r * P2)) + ((r * r) * r) * (P3 + r * P4));
  uint64_t ub; memcpy(&ub, &t, 8); ub = (ub + 0x80000000ull) & 0xffffffffc0000000ull; memcpy(&t, &ub, 8);
  s = t * t; r = x / s; w = t + t; r = (r - t) / (w + r); t = t + t * r;
  return t;
}
// Math's transcendental functions come from V8's own fdlibm port (rt/tsn_fdlibm.h, shared with v1: V8's ieee754.cc in C,
// verbatim). glibc is correctly rounded and V8 is not, so the last bit differs for some inputs (Math.log(3)). pow stays
// tsn2_pow (Node 24's Math.pow is the C library's).
#include "tsn_fdlibm.h"
// tsn2p_math_<nm>: the function of a number, for compiled code that calls it directly (src/predict_natives.rs
// MATH_DIRECT); its NaN is the default one, as tsn2_num's (a double compiled code holds is boxed without a test). One
// copy in the runtime unit (fdlibm's functions are static: a program unit must not get its own).
#define TSN2_MATH1(nm, expr) TSN2_FN double tsn2p_math_##nm(double x) { double r_ = (expr); return r_ != r_ ? NAN : r_; } \
  TSN2_NATIVE(tsn2_math_##nm) { TSN2_UNUSED; double x = tsn2_tonum(TSN2_ARG(0)); return tsn2_num(expr); }
// (hardware operations: no other NaN than their operand's or the default one, tsn2_numr)
#define TSN2_MATH1R(nm, expr) TSN2_NATIVE(tsn2_math_##nm) { TSN2_UNUSED; double x = tsn2_tonum(TSN2_ARG(0)); return tsn2_numr(expr); }
// Math.floor / ceil / trunc / round of a double without a library call (the build baseline is x86-64 without SSE4.1: no
// rounding instruction). Not below 2^52 in magnitude (NaN and the infinities too): an integer already, x itself. Else
// t = the integer towards zero through a 64-bit integer (cvttsd2si, exact). t == x: x is an integer (-0 too: the result is
// x itself). Else x is a fraction and t, t - 1, t + 1 are exact; a zero result of a negative x is -0 (copysign). Bit for
// bit libm's floor / ceil / trunc and Math.round (tests/v2/v2_num_01_round_inline.ts). Plain C conversions, in range: gcc
// folds a constant operand as the instruction would not (NaN to 0). With SSE4.1 in the build's flags floor / ceil / trunc
// are the instruction.
#define TSN2P_FRAC(x) __builtin_expect(fabs(x) < 4503599627370496.0, 1)
static inline __attribute__((always_inline)) double tsn2p_floor(double x) {
#if defined(__SSE4_1__)
  return __builtin_floor(x);
#else
  if (!TSN2P_FRAC(x)) return x;
  double t = (double)(int64_t)x;
  if (t == x) return x;
  return t > x ? t - 1 : t;
#endif
}
static inline __attribute__((always_inline)) double tsn2p_ceil(double x) {
#if defined(__SSE4_1__)
  return __builtin_ceil(x);
#else
  if (!TSN2P_FRAC(x)) return x;
  double t = (double)(int64_t)x;
  if (t == x) return x;
  return copysign(t < x ? t + 1 : t, x);
#endif
}
// (the integer part towards zero; -0.5 is -0)
static inline __attribute__((always_inline)) double tsn2p_trunc(double x) {
#if defined(__SSE4_1__)
  return __builtin_trunc(x);
#else
  if (!TSN2P_FRAC(x)) return x;
  double t = (double)(int64_t)x;
  if (t == x) return x;
  return copysign(t, x);
#endif
}
// Math.round: floor(x + 0.5) of the exact sum (0.49999999999999994 is 0, 2^52 + 1 is itself), -0 for -0.5 <= x < 0.
// d = x - t exactly: x > 0 rounds up from d >= 0.5; x < 0 (t is the ceiling) goes down only when d < -0.5.
static inline __attribute__((always_inline)) double tsn2p_round(double x) {
  if (!TSN2P_FRAC(x)) return x;
  double t = (double)(int64_t)x;
  if (t == x) return x;
  double d = x - t;
  return copysign(d >= 0.5 ? t + 1 : d < -0.5 ? t - 1 : t, x);
}
// The same out of line: what compiled code calls where the function is not hot (src/lir_opt.rs `math_inline`: an inline
// copy is 60 to 110 bytes), and the natives.
TSN2_FN double tsn2_floor(double x) { return tsn2p_floor(x); }
TSN2_FN double tsn2_ceil(double x) { return tsn2p_ceil(x); }
TSN2_FN double tsn2_trunc(double x) { return tsn2p_trunc(x); }
TSN2_FN double tsn2_round(double x) { return tsn2p_round(x); }
// Math.sqrt of a double: the instruction alone (C's sqrt is the instruction and, for a negative operand, a call that sets
// errno: a call site in every function that takes a root). Math.sign, Math.fround: C expressions (a NaN operand is the
// default NaN already: tsn2_num's rule for what compiled code holds).
#if defined(__x86_64__) && defined(__SSE2__)
#include <emmintrin.h>
#endif
static inline __attribute__((always_inline)) double tsn2p_sqrt(double x) {
#if defined(__x86_64__) && defined(__SSE2__)
  return _mm_cvtsd_f64(_mm_sqrt_sd(_mm_setzero_pd(), _mm_set_sd(x)));
#else
  return sqrt(x);
#endif
}
static inline __attribute__((always_inline)) double tsn2p_sign(double x) { return x > 0 ? 1.0 : x < 0 ? -1.0 : x; }
static inline __attribute__((always_inline)) double tsn2p_fround(double x) { return (double)(float)x; }
// Math.floor(x / c) of an integer x and a constant integer c > 0 (src/lir_opt.rs): the quotient towards minus infinity
static inline __attribute__((always_inline)) int64_t tsn2p_floordiv(int64_t x, int64_t c) { int64_t q = x / c; return q - (x % c < 0); }
// Math.clz32: the leading zeros of ToUint32 (ToInt32's bits)
static inline __attribute__((always_inline)) double tsn2p_clz32(double x) { uint32_t u = (uint32_t)tsn2_toi32(x); return u ? (double)__builtin_clz(u) : 32.0; }
TSN2_MATH1R(abs, fabs(x))
TSN2_MATH1R(floor, tsn2_floor(x))
TSN2_MATH1R(ceil, tsn2_ceil(x))
TSN2_MATH1R(trunc, tsn2_trunc(x))
TSN2_MATH1(sign, x != x ? NAN : x > 0 ? 1 : x < 0 ? -1 : x)
TSN2_MATH1R(sqrt, sqrt(x))
TSN2_MATH1(cbrt, tsn2_cbrt(x))
TSN2_MATH1(sin, tsn_ieee_sin(x))
TSN2_MATH1(cos, tsn_ieee_cos(x))
TSN2_MATH1(tan, tsn_ieee_tan(x))
TSN2_MATH1(asin, tsn_ieee_asin(x))
TSN2_MATH1(acos, tsn_ieee_acos(x))
TSN2_MATH1(atan, tsn_ieee_atan(x))
TSN2_MATH1(sinh, tsn_ieee_sinh(x))
TSN2_MATH1(cosh, tsn_ieee_cosh(x))
TSN2_MATH1(tanh, tsn_ieee_tanh(x))
TSN2_MATH1(asinh, tsn_ieee_asinh(x))
TSN2_MATH1(acosh, tsn_ieee_acosh(x))
TSN2_MATH1(atanh, tsn_ieee_atanh(x))
TSN2_MATH1(exp, tsn_ieee_exp(x))
TSN2_MATH1(expm1, tsn_ieee_expm1(x))
TSN2_MATH1(log, tsn_ieee_log(x))
TSN2_MATH1(log2, tsn_ieee_log2(x))
TSN2_MATH1(log10, tsn_ieee_log10(x))
TSN2_MATH1(log1p, tsn_ieee_log1p(x))
TSN2_MATH1(fround, (double)(float)x)
TSN2_MATH1(clz32, (double)(tsn2_touint32(x) ? __builtin_clz(tsn2_touint32(x)) : 32))
TSN2_MATH1(round, tsn2_round(x))
TSN2_NATIVE(tsn2_math_random) { TSN2_UNUSED; return tsn2_num(tsn2_random()); }
TSN2_NATIVE(tsn2_math_pow) { TSN2_UNUSED; return tsn2_num(tsn2_pow(tsn2_tonum(TSN2_ARG(0)), tsn2_tonum(TSN2_ARG(1)))); }
TSN2_FN double tsn2p_math_atan2(double y, double x) { double r_ = tsn_ieee_atan2(y, x); return r_ != r_ ? NAN : r_; }
TSN2_NATIVE(tsn2_math_atan2) { TSN2_UNUSED; double y = tsn2_tonum(TSN2_ARG(0)), x = tsn2_tonum(TSN2_ARG(1)); return tsn2_num(tsn_ieee_atan2(y, x)); }
TSN2_NATIVE(tsn2_math_imul) { TSN2_UNUSED; uint32_t a = tsn2_touint32(tsn2_tonum(TSN2_ARG(0))), b = tsn2_touint32(tsn2_tonum(TSN2_ARG(1))); return tsn2_num((double)(int32_t)(a * b)); }
TSN2_NATIVE(tsn2_math_hypot) {
  TSN2_UNUSED; double m = 0; bool nan = false, inf = false;
  double *xs = (double *)malloc(sizeof(double) * (size_t)(argc + 1));
  for (int i = 0; i < argc; i++) { xs[i] = fabs(tsn2_tonum(argv[i])); if (isinf(xs[i])) inf = true; if (xs[i] != xs[i]) nan = true; if (xs[i] > m) m = xs[i]; }
  if (inf) { free(xs); return tsn2_num(INFINITY); }
  if (nan) { free(xs); return tsn2_num(NAN); }
  if (m == 0) { free(xs); return tsn2_num(0); }
  // V8: scaled sum with Kahan compensation
  double sum = 0, comp = 0;
  for (int i = 0; i < argc; i++) { double r = xs[i] / m; double s = r * r - comp; double p = sum + s; comp = (p - sum) - s; sum = p; }
  free(xs);
  return tsn2_num(sqrt(sum) * m);
}
TSN2_FN TsnV tsn2_minmax(int argc, const TsnV *argv, bool mx) {
  if (argc == 2 && tsn2_isnum(argv[0]) && tsn2_isnum(argv[1])) {
    double a = tsn2_d(argv[0]), b = tsn2_d(argv[1]);
    if (a < b) return argv[mx];
    if (a > b) return argv[!mx];   // (equal: the zeros' signs)
  }
  double r = mx ? -INFINITY : INFINITY; bool nan = false;
  for (int i = 0; i < argc; i++) {
    double x = tsn2_tonum(argv[i]);
    if (x != x) { nan = true; continue; }
    if (mx ? (x > r || (x == 0 && r == 0 && !signbit(x))) : (x < r || (x == 0 && r == 0 && signbit(x)))) r = x;
  }
  return tsn2_num(nan ? NAN : r);
}
TSN2_NATIVE(tsn2_math_max) { TSN2_UNUSED; return tsn2_minmax(argc, argv, true); }
TSN2_NATIVE(tsn2_math_min) { TSN2_UNUSED; return tsn2_minmax(argc, argv, false); }

// ---- Array ----
TSN2_FN bool tsn2_isarray_spec(TsnV v);   // tsn2_proxy.h (IsArray sees through proxies)
TSN2_NATIVE(tsn2_array_isarray) { TSN2_UNUSED; return tsn2_bool(tsn2_isarray_spec(TSN2_ARG(0))); }
TSN2_FN TsnV tsn2_arr_of_ctor(TsnV t, TsnV r, bool with_len);   // tsn2_arrsub.h
TSN2_NATIVE(tsn2_array_of) { TSN2_UNUSED; return tsn2_arr_of_ctor(t, tsn2_new_arr((uint32_t)argc, argv), true); }
TSN2_NATIVE(tsn2_array_call) {
  TSN2_UNUSED;
  if (argc == 1 && tsn2_isnum(argv[0])) {
    double d = tsn2_d(argv[0]);
    if (d != (uint32_t)d) { tsn2_throw_range("Invalid array length"); return TSN2_UNDEF; }
    return tsn2_new_arr_holes((uint32_t)d);   // n holes
  }
  return tsn2_new_arr((uint32_t)argc, argv);
}
TSN2_FN TsnObj2 *tsn2_proto_from_ctor(TsnV nt, TsnObj2 *dflt);
// new Array(...) / super(...) in `class A extends Array`: the instance's [[Prototype]] comes from newTarget (tsn2_arrsub.h)
TSN2_FN TsnV tsn2_array_ctor(struct TsnFn2 *self_, int argc, const TsnV *argv, TsnV nt) {
  TsnObj2 *p = tsn2_proto_from_ctor(nt, tsn2_array_proto);
  if (tsn2_pend) return TSN2_UNDEF;
  TsnV r = tsn2_array_call(self_, TSN2_UNDEF, argc, argv);
  if (!tsn2_pend && p != tsn2_array_proto) tsn2_o(r)->hc = tsn2_hc_with_proto(tsn2_o(r)->hc, p);
  return r;
}
TSN2_FN TsnV tsn2_coll_to_array(TsnV v, bool *ok);   // tsn2_coll.h: Map / Set / their iterators
TSN2_FN bool tsn2_iter_usable(TsnV v);               // tsn2_iter_lib.h: v has a Symbol.iterator method
TSN2_FN TsnV tsn2_array_from_iter(TsnV items, TsnV fn, TsnV ta);   // tsn2_iter_lib.h
// Array.from(items, mapFn, thisArg): arrays, strings (by code point), Map / Set (and their iterators), array-likes
TSN2_FN TsnV tsn2_arr_of_ctor(TsnV t, TsnV r, bool with_len);   // tsn2_arrsub.h
TSN2_NATIVE(tsn2_array_from) {
  TSN2_UNUSED; TsnV items = TSN2_ARG(0), fn = TSN2_ARG(1), ta = TSN2_ARG(2);
  if (fn != TSN2_UNDEF && !tsn2_need_fn_r(fn)) return TSN2_UNDEF;
  if (tsn2_nullish(items)) { tsn2_raise_not_iterable(items); return TSN2_UNDEF; }
  TsnV src;
  bool ok = false, alike = false;
  if (tsn2_isarr(items)) { TsnArr2 *a = tsn2_arr(items); src = tsn2_new_arr(a->len, tsn2_arr_els_v(a)); TsnArr2 *d = tsn2_arr(src); for (uint32_t i = 0; i < d->len; i++) if (tsn2_arr_get(d, i) == TSN2_HOLE) tsn2_arr_put(d, i, TSN2_UNDEF); }
  else if (tsn2_isstr(items)) {
    TsnStr2 *s = tsn2_flat(tsn2_s(items)); src = tsn2_new_arr(0, NULL);
    for (uint32_t i = 0; i < s->len;) {
      uint16_t c = tsn2_cu(s, i); uint32_t w = 1;
      if (c >= 0xD800 && c <= 0xDBFF && i + 1 < s->len && tsn2_cu(s, i + 1) >= 0xDC00 && tsn2_cu(s, i + 1) <= 0xDFFF) w = 2;
      tsn2_arr_push1(src, tsn2_sv(tsn2_str_sub(s, i, i + w))); i += w;
    }
  } else if (tsn2_isobj(items) && (src = tsn2_coll_to_array(items, &ok), ok)) {
  } else if (tsn2_isobj(items) && (src = tsn2_array_from_iter(items, fn, ta)) != TSN2_HOLE) {
    return tsn2_pend ? TSN2_UNDEF : tsn2_arr_of_ctor(t, src, false);
  } else if (tsn2_isobj(items) && tsn2_o(items)->hc->kind != TSN2_K_FUNC) {
    double len = tsn2_toint_d(tsn2_tonum(tsn2_getk(items, tsn2_k_length)));
    if (len < 0) len = 0;
    if (len > 4294967295.0) { tsn2_throw_range("Invalid array length"); return TSN2_UNDEF; }
    src = tsn2_new_arr(0, NULL); alike = true;
    for (uint32_t i = 0; i < (uint32_t)len; i++) tsn2_arr_push1(src, tsn2_get_elem(items, tsn2_num(i)));
  } else { src = tsn2_new_arr(0, NULL); alike = true; }
  if (fn != TSN2_UNDEF) { TsnArr2 *a = tsn2_arr(src); for (uint32_t i = 0; i < a->len; i++) { TsnV args[2] = { tsn2_el(a, i), tsn2_num(i) }; tsn2_arr_put(a, i, tsn2_call(fn, ta, 2, args)); } }
  return tsn2_arr_of_ctor(t, src, alike);   // `this` an Array subclass (tsn2_arrsub.h)
}
TSN2_FN __attribute__((noinline, cold)) TsnV tsn2_arr_slice_slow(TsnV t, int argc, const TsnV *argv) {
  if (!tsn2_isarr(t) && tsn2_isobj(t) && tsn2_o(t)->hc->kind == TSN2_K_PROXY) return tsn2_arr_generic('S', t, argc, argv);
  TsnArr2 *a = tsn2_this_arr_ro(t); if (!a) return TSN2_UNDEF;
  uint32_t s = tsn2_relidx(TSN2_ARG(0), a->len, 0), e = tsn2_relidx(TSN2_ARG(1), a->len, a->len);
  return tsn2_arr_species(t, tsn2_arr_slice_new(a, s, e > s ? e - s : 0), e > s ? e - s : 0, true);
}
TSN2_NATIVE(tsn2_arr_slice) {
  TSN2_UNUSED;
  if (__builtin_expect(tsn2_isarr(t), 1)) {
    TsnArr2 *a = (TsnArr2 *)tsn2_o(t); uint32_t n = a->len, s, e;
    if (__builtin_expect(tsn2_relidx_in(TSN2_ARG(0), n, 0, &s) && tsn2_relidx_in(TSN2_ARG(1), n, n, &e), 1)) {
      uint32_t m = e > s ? e - s : 0;
      return tsn2_arr_species(t, tsn2_arr_slice_new(a, s, m), m, true);
    }
  }
  return tsn2_arr_slice_slow(t, argc, argv);
}
// IsConcatSpreadable (ECMA-262 23.1.3.1.1): an object's own or inherited Symbol.isConcatSpreadable, when not undefined,
// decides whether concat spreads it; without one only an array spreads. The Get may run a getter (and collect): the caller
// checks tsn2_pend.
TSN2_FN bool tsn2_concat_spreadable(TsnV v) {
  if (!tsn2_isobj(v)) return false;
  TsnV sym = tsn2_getc(tsn2_getc(tsn2_ov(tsn2_global), "Symbol"), "isConcatSpreadable");
  if (tsn2_pend) return false;
  TsnV sp = tsn2_getk(v, tsn2_sym(sym));
  if (tsn2_pend) return false;
  if (sp != TSN2_UNDEF) return tsn2_truthy(sp);
  return tsn2_isarr(v) || tsn2_isarray_spec(v);   // IsArray: a Proxy of an array spreads
}
TSN2_NATIVE(tsn2_arr_concat) {
  TSN2_UNUSED;
  if (tsn2_isobj(t) && tsn2_o(t) == tsn2_array_proto) t = tsn2_new_arr(0, NULL);   // Array.prototype.concat(...) (luxon): an empty array
  // (a receiver that is another object, a Proxy of an array: the first item of the generic steps)
  bool gen = !tsn2_isarr(t) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC;
  if (!gen && !tsn2_this_arr(t)) return TSN2_UNDEF;
  TsnV C = gen ? tsn2_arr_species_pre(t) : TSN2_UNDEF;   // (a Proxy of an array: its constructor read first)
  if (tsn2_pend) return TSN2_UNDEF;
  TsnV r;
  if (gen) r = tsn2_new_arr(0, NULL);
  else if (tsn2_concat_spreadable(t)) {
    if (tsn2_pend) return TSN2_UNDEF;
    r = tsn2_arr_slice_new(tsn2_arr(t), 0, tsn2_arr(t)->len);
  } else {
    if (tsn2_pend) return TSN2_UNDEF;
    r = tsn2_new_arr(1, &t);   // a receiver flagged not spreadable is the single element
  }
  for (int i = gen ? -1 : 0; i < argc; i++) {
    TsnV e = i < 0 ? t : argv[i];
    if (!tsn2_concat_spreadable(e)) { if (tsn2_pend) return TSN2_UNDEF; tsn2_arr_push1(r, e); continue; }
    if (tsn2_pend) return TSN2_UNDEF;
    if (tsn2_isarr(e)) { TsnArr2 *b = tsn2_arr(e); for (uint32_t j = 0; j < b->len; j++) tsn2_arr_push1(r, tsn2_arr_get(b, j)); continue; }
    // a spreadable array-like object: every index below its length, a hole where the property is missing
    double d = tsn2_toint_d(tsn2_tonum(tsn2_getk(e, tsn2_k_length)));
    if (tsn2_pend) return TSN2_UNDEF;
    if (d < 0) d = 0;
    if (d > 4294967295.0) { tsn2_throw_range("Invalid array length"); return TSN2_UNDEF; }
    for (uint32_t j = 0, n = (uint32_t)d; j < n; j++) {
      TsnV k = tsn2_num(j);
      bool has = tsn2_has(e, k);
      if (tsn2_pend) return TSN2_UNDEF;
      TsnV el = has ? tsn2_get_elem(e, k) : TSN2_HOLE;
      if (tsn2_pend) return TSN2_UNDEF;
      tsn2_arr_push1(r, el);
    }
  }
  if (gen) return tsn2_arr_species_make(C, r, 0, true);
  return tsn2_arr_species(t, r, 0, true);
}
TSN2_FN int64_t tsn2_from_index(TsnV v, uint32_t len) {
  double d = tsn2_toint_d(tsn2_tonum(v));
  if (d < 0) { d += len; if (d < 0) d = 0; }
  return d >= len ? (int64_t)len : (int64_t)d;
}
TSN2_NATIVE(tsn2_arr_includes) {
  TSN2_UNUSED; TsnV x = TSN2_ARG(0);
  if (argc < 2 && tsn2_isarr(t)) {   // an array without holes from the start: the same value first, then SameValueZero
    TsnArr2 *a = (TsnArr2 *)tsn2_o(t); uint32_t i = 0;
    for (; i < a->len; i++) { TsnV v = tsn2_arr_get(a, i); if (v == x) return TSN2_TRUE; if (v == TSN2_HOLE) break; if (tsn2_samevaluezero(v, x)) return TSN2_TRUE; }
    if (i == a->len) return TSN2_FALSE;
  }
  if (__builtin_expect(!tsn2_isarr(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind == TSN2_K_PROXY) return tsn2_arr_generic('i', t, argc, argv);
  TsnArr2 *a = tsn2_this_arr_ro(t); if (!a) return TSN2_UNDEF;
  for (int64_t i = tsn2_from_index(TSN2_ARG(1), a->len); i < a->len; i++) if (tsn2_samevaluezero(tsn2_el(a, (uint32_t)i), x)) return TSN2_TRUE;
  return TSN2_FALSE;
}
TSN2_NATIVE(tsn2_arr_indexof2) {
  TSN2_UNUSED;
  if (__builtin_expect(tsn2_isarr(t) && argc == 1, 1)) {
    TsnArr2 *a = (TsnArr2 *)tsn2_o(t); uint32_t len = a->len;
    if (!len) return tsn2_num(-1);
    TsnV x = argv[0];
    if (tsn2_isstr(x)) {
      TsnStr2 *xs = tsn2_s(x);
      for (uint32_t i = 0; i < len; i++) {
        TsnV v = tsn2_arr_get(a, i);
        if (v == x) return tsn2_num((double)i);
        if (tsn2_isstr(v) && (!xs->interned || !tsn2_s(v)->interned) && tsn2_str_eq(tsn2_s(v), xs)) return tsn2_num((double)i);
      }
      return tsn2_num(-1);
    }
    for (uint32_t i = 0; i < len; i++) {
      TsnV v = tsn2_arr_get(a, i);
      if (v != TSN2_HOLE && tsn2_stricteq(v, x)) return tsn2_num((double)i);
    }
    return tsn2_num(-1);
  }
  if (__builtin_expect(!tsn2_isarr(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind == TSN2_K_PROXY) return tsn2_arr_generic('n', t, argc, argv);
  TsnArr2 *a = tsn2_this_arr_ro(t); if (!a) return TSN2_UNDEF; TsnV x = TSN2_ARG(0);
  for (int64_t i = tsn2_from_index(TSN2_ARG(1), a->len); i < a->len; i++) if (tsn2_arr_get(a, i) != TSN2_HOLE && tsn2_stricteq(tsn2_arr_get(a, i), x)) return tsn2_num((double)i);
  return tsn2_num(-1);
}
TSN2_NATIVE(tsn2_arr_lastindexof) {
  TSN2_UNUSED;
  if (__builtin_expect(tsn2_isarr(t) && argc == 1, 1)) {
    TsnArr2 *a = (TsnArr2 *)tsn2_o(t); uint32_t len = a->len;
    if (!len) return tsn2_num(-1);
    TsnV x = argv[0];
    if (tsn2_isstr(x)) {
      TsnStr2 *xs = tsn2_s(x);
      for (int64_t i = (int64_t)len - 1; i >= 0; i--) {
        TsnV v = tsn2_arr_get(a, (uint32_t)i);
        if (v == x) return tsn2_num((double)i);
        if (tsn2_isstr(v) && (!xs->interned || !tsn2_s(v)->interned) && tsn2_str_eq(tsn2_s(v), xs)) return tsn2_num((double)i);
      }
      return tsn2_num(-1);
    }
    for (int64_t i = (int64_t)len - 1; i >= 0; i--) {
      TsnV v = tsn2_arr_get(a, (uint32_t)i);
      if (v != TSN2_HOLE && tsn2_stricteq(v, x)) return tsn2_num((double)i);
    }
    return tsn2_num(-1);
  }
  if (__builtin_expect(!tsn2_isarr(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind == TSN2_K_PROXY) return tsn2_arr_generic('l', t, argc, argv);
  TsnArr2 *a = tsn2_this_arr_ro(t); if (!a) return TSN2_UNDEF; TsnV x = TSN2_ARG(0);
  if (!a->len) return tsn2_num(-1);
  double d = argc > 1 ? tsn2_toint_d(tsn2_tonum(argv[1])) : (double)a->len - 1;
  if (d < 0) d += a->len;
  if (d >= a->len) d = (double)a->len - 1;
  for (int64_t i = (int64_t)d; i >= 0; i--) if (tsn2_arr_get(a, i) != TSN2_HOLE && tsn2_stricteq(tsn2_arr_get(a, i), x)) return tsn2_num((double)i);
  return tsn2_num(-1);
}
TSN2_NATIVE(tsn2_arr_reverse) {
  if (__builtin_expect(TSN2_ARR_GENERIC(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('r', t, argc, argv);
  TSN2_UNUSED; TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF;
  if (tsn2_arr_wcheck(a, 'r', 0, 0, 0)) return TSN2_UNDEF;
  for (uint32_t i = 0, j = a->len ? a->len - 1 : 0; i < j; i++, j--) { TsnV x = tsn2_arr_get(a, i); tsn2_arr_put(a, i, tsn2_arr_get(a, j)); tsn2_arr_put(a, j, x); }
  tsn2_wb_range(tsn2_arr_els_v(a), a->len);
  return t;
}
// ---- the mutating Array.prototype methods on an object that is not an array (ECMA-262 23.1.3, step by step) ----
// A Proxy of an array (valtio: every store goes through the `set` trap), an array-like (`Array.prototype.push.call(o, x)`).
// which: 'p' push, 'o' pop, 's' shift, 'u' unshift, 'x' splice, 'r' reverse, 't' sort, 'f' fill, 'c' copyWithin, 'a' at; for a Proxy only (the
// order of its traps; an array-like keeps tsn2_this_arr_ro's snapshot): 'S' slice, 'i' includes, 'n' indexOf, 'l' lastIndexOf, 'j' join. A strict [[Set]] / delete that fails throws.
TSN2_FN TsnV tsn2_delete(TsnV o, TsnV kv);   // tsn2_syn.h
TSN2_FN TsnV tsn2_arr_sort(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv);
TSN2_FN __attribute__((noinline, cold)) TsnV tsn2_arr_generic(int which, TsnV t, int argc, const TsnV *argv) {
#define G_CHK if (tsn2_pend) return TSN2_UNDEF
#define G_SETLEN(n) do { tsn2_setk(t, tsn2_k_length, tsn2_num((double)(n))); G_CHK; } while (0)
#define G_MOVE(from, to) do { TsnV fk_ = tsn2_num((double)(from)), tk_ = tsn2_num((double)(to)); bool h_ = tsn2_has(t, fk_); G_CHK; \
    if (h_) { TsnV v_ = tsn2_get_elem(t, fk_); G_CHK; tsn2_set_elem(t, tk_, v_); } else tsn2_delete(t, tk_); G_CHK; } while (0)
  double len = tsn2_toint_d(tsn2_tonum(tsn2_getk(t, tsn2_k_length))); G_CHK;
  if (len < 0) len = 0;
  if (len > 9007199254740991.0) len = 9007199254740991.0;
  switch (which) {
  case 'p':
    for (int i = 0; i < argc; i++) { tsn2_set_elem(t, tsn2_num(len + i), argv[i]); G_CHK; }
    G_SETLEN(len + argc);
    return tsn2_num(len + argc);
  case 'o': {
    if (len == 0) { G_SETLEN(0); return TSN2_UNDEF; }
    TsnV k = tsn2_num(len - 1), v = tsn2_get_elem(t, k); G_CHK;
    tsn2_delete(t, k); G_CHK;
    G_SETLEN(len - 1);
    return v;
  }
  case 's': {
    if (len == 0) { G_SETLEN(0); return TSN2_UNDEF; }
    TsnV first = tsn2_get_elem(t, tsn2_num(0)); G_CHK;
    for (double k = 1; k < len; k++) G_MOVE(k, k - 1);
    tsn2_delete(t, tsn2_num(len - 1)); G_CHK;
    G_SETLEN(len - 1);
    return first;
  }
  case 'u':
    if (argc > 0) {
      for (double k = len; k > 0; k--) G_MOVE(k - 1, k + argc - 1);
      for (int j = 0; j < argc; j++) { tsn2_set_elem(t, tsn2_num(j), argv[j]); G_CHK; }
    }
    G_SETLEN(len + argc);
    return tsn2_num(len + argc);
  case 't': {   // sort: the elements it has, sorted as an array's, written back; the rest deleted
    TsnV tmp = tsn2_new_arr(0, NULL);
    for (double k = 0; k < len; k++) {
      TsnV fk = tsn2_num(k); bool h = tsn2_has(t, fk); G_CHK;
      if (h) { TsnV v = tsn2_get_elem(t, fk); G_CHK; tsn2_arr_push1(tmp, v); }
    }
    tsn2_arr_sort(NULL, tmp, argc, argv); G_CHK;
    uint32_t n = tsn2_arr(tmp)->len;
    for (uint32_t k = 0; k < n; k++) { tsn2_set_elem(t, tsn2_num(k), tsn2_arr_get(tsn2_arr(tmp), k)); G_CHK; }
    for (double k = n; k < len; k++) { TsnV fk = tsn2_num(k); bool h = tsn2_has(t, fk); G_CHK; if (h) { tsn2_delete(t, fk); G_CHK; } }
    return t;
  }
  case 'r':
    for (double lo = 0, hi = len - 1; lo < hi; lo++, hi--) {
      TsnV lk = tsn2_num(lo), hk = tsn2_num(hi);
      bool lh = tsn2_has(t, lk); G_CHK; TsnV lv = lh ? tsn2_get_elem(t, lk) : TSN2_UNDEF; G_CHK;
      bool hh = tsn2_has(t, hk); G_CHK; TsnV hv = hh ? tsn2_get_elem(t, hk) : TSN2_UNDEF; G_CHK;
      if (hh) tsn2_set_elem(t, lk, hv); else if (lh) tsn2_delete(t, lk); G_CHK;
      if (lh) tsn2_set_elem(t, hk, lv); else if (hh) tsn2_delete(t, hk); G_CHK;
    }
    return t;
  case 'S': {   // slice
    double rs = tsn2_toint_d(tsn2_tonum(argc > 0 ? argv[0] : TSN2_UNDEF)); G_CHK;
    double s = rs < 0 ? (len + rs > 0 ? len + rs : 0) : (rs < len ? rs : len);
    double re = argc > 1 && argv[1] != TSN2_UNDEF ? tsn2_toint_d(tsn2_tonum(argv[1])) : len; G_CHK;
    double e = re < 0 ? (len + re > 0 ? len + re : 0) : (re < len ? re : len);
    double cnt = e > s ? e - s : 0;
    if (cnt > 4294967295.0) { tsn2_throw_range("Invalid array length"); return TSN2_UNDEF; }
    TsnV C = tsn2_arr_species_pre(t); G_CHK;
    TsnV a = tsn2_new_arr(0, NULL);
    tsn2_arr_setlen(a, (uint32_t)cnt);
    for (double k = 0; k < cnt; k++) {
      TsnV fk = tsn2_num(s + k); bool h = tsn2_has(t, fk); G_CHK;
      if (h) { TsnV v = tsn2_get_elem(t, fk); G_CHK; tsn2_arr_put(tsn2_arr(a), (uint32_t)k, v); }
    }
    return tsn2_arr_species_make(C, a, (uint32_t)cnt, true);
  }
  case 'i': case 'n': {   // includes (Get only, SameValueZero) / indexOf (HasProperty, then Get; strict equality)
    if (len == 0) return which == 'i' ? TSN2_FALSE : tsn2_num(-1);
    double n = tsn2_toint_d(tsn2_tonum(argc > 1 ? argv[1] : TSN2_UNDEF)); G_CHK;
    if (n >= len) return which == 'i' ? TSN2_FALSE : tsn2_num(-1);
    double k = n >= 0 ? n : (len + n > 0 ? len + n : 0);
    TsnV x = argc > 0 ? argv[0] : TSN2_UNDEF;
    for (; k < len; k++) {
      TsnV fk = tsn2_num(k);
      if (which == 'n') { bool h = tsn2_has(t, fk); G_CHK; if (!h) continue; }
      TsnV v = tsn2_get_elem(t, fk); G_CHK;
      if (which == 'i' ? tsn2_samevaluezero(v, x) : tsn2_stricteq(v, x)) return which == 'i' ? TSN2_TRUE : tsn2_num(k);
    }
    return which == 'i' ? TSN2_FALSE : tsn2_num(-1);
  }
  case 'l': {   // lastIndexOf
    if (len == 0) return tsn2_num(-1);
    double n = argc > 1 ? tsn2_toint_d(tsn2_tonum(argv[1])) : len - 1; G_CHK;
    double k = n >= 0 ? (n < len - 1 ? n : len - 1) : len + n;
    TsnV x = argc > 0 ? argv[0] : TSN2_UNDEF;
    for (; k >= 0; k--) {
      TsnV fk = tsn2_num(k); bool h = tsn2_has(t, fk); G_CHK; if (!h) continue;
      TsnV v = tsn2_get_elem(t, fk); G_CHK;
      if (tsn2_stricteq(v, x)) return tsn2_num(k);
    }
    return tsn2_num(-1);
  }
  case 'j': {   // join
    TsnStr2 *sep = NULL;
    if (argc > 0 && argv[0] != TSN2_UNDEF) { sep = tsn2_s(tsn2_tostr(argv[0])); G_CHK; }
    TsnSB2 b = {0};
    for (double k = 0; k < len; k++) {
      if (k > 0) { if (sep) tsn2_sb_str(&b, sep); else tsn2_sb_unit(&b, ','); }
      TsnV v = tsn2_get_elem(t, tsn2_num(k)); if (tsn2_pend) { free(b.u); return TSN2_UNDEF; }
      if (!tsn2_nullish(v)) { TsnV x = tsn2_tostr(v); if (tsn2_pend) { free(b.u); return TSN2_UNDEF; } tsn2_sb_str(&b, tsn2_s(x)); }
    }
    return tsn2_sv(tsn2_sb_done(&b));
  }
  case 'a': {   // at
    double d = tsn2_toint_d(tsn2_tonum(argc > 0 ? argv[0] : TSN2_UNDEF)); G_CHK;
    if (d < 0) d += len;
    if (d < 0 || d >= len) return TSN2_UNDEF;
    return tsn2_get_elem(t, tsn2_num(d));
  }
  case 'c': {   // copyWithin (23.1.3.4): backwards when the ranges overlap that way
    double rt_ = tsn2_toint_d(tsn2_tonum(argc > 0 ? argv[0] : TSN2_UNDEF)); G_CHK;
    double to = rt_ < 0 ? (len + rt_ > 0 ? len + rt_ : 0) : (rt_ < len ? rt_ : len);
    double rf = tsn2_toint_d(tsn2_tonum(argc > 1 ? argv[1] : TSN2_UNDEF)); G_CHK;
    double from = rf < 0 ? (len + rf > 0 ? len + rf : 0) : (rf < len ? rf : len);
    double re = argc > 2 && argv[2] != TSN2_UNDEF ? tsn2_toint_d(tsn2_tonum(argv[2])) : len; G_CHK;
    double fin = re < 0 ? (len + re > 0 ? len + re : 0) : (re < len ? re : len);
    double cnt = fin - from < len - to ? fin - from : len - to;
    if (cnt <= 0) return t;
    if (from < to && to < from + cnt) for (double k = cnt - 1; k >= 0; k--) G_MOVE(from + k, to + k);
    else for (double k = 0; k < cnt; k++) G_MOVE(from + k, to + k);
    return t;
  }
  case 'f': {
    double rs = argc > 1 ? tsn2_toint_d(tsn2_tonum(argv[1])) : 0; G_CHK;
    double re = argc > 2 && argv[2] != TSN2_UNDEF ? tsn2_toint_d(tsn2_tonum(argv[2])) : len; G_CHK;
    double s = rs < 0 ? (len + rs > 0 ? len + rs : 0) : (rs < len ? rs : len), e = re < 0 ? (len + re > 0 ? len + re : 0) : (re < len ? re : len);
    for (double k = s; k < e; k++) { tsn2_set_elem(t, tsn2_num(k), argc > 0 ? argv[0] : TSN2_UNDEF); G_CHK; }
    return t;
  }
  default: {
    double rs = argc > 0 ? tsn2_toint_d(tsn2_tonum(argv[0])) : 0; G_CHK;
    double start = rs < 0 ? (len + rs > 0 ? len + rs : 0) : (rs < len ? rs : len);
    int items = argc > 2 ? argc - 2 : 0;
    double del = argc == 0 ? 0 : argc == 1 ? len - start : tsn2_toint_d(tsn2_tonum(argv[1])); G_CHK;
    if (del < 0) del = 0;
    if (del > len - start) del = len - start;
    TsnV C = tsn2_arr_species_pre(t); G_CHK;
    TsnV a = tsn2_new_arr(0, NULL);
    tsn2_arr_setlen(a, (uint32_t)del);
    for (double k = 0; k < del; k++) {
      TsnV fk = tsn2_num(start + k); bool h = tsn2_has(t, fk); G_CHK;
      TsnV v = h ? tsn2_get_elem(t, fk) : TSN2_HOLE; G_CHK;
      tsn2_arr_put(tsn2_arr(a), (uint32_t)k, v);
    }
    if (items < del) {
      for (double k = start; k < len - del; k++) G_MOVE(k + del, k + items);
      for (double k = len; k > len - del + items; k--) { tsn2_delete(t, tsn2_num(k - 1)); G_CHK; }
    } else if (items > del) {
      for (double k = len - del; k > start; k--) G_MOVE(k + del - 1, k + items - 1);
    }
    for (int j = 0; j < items; j++) { tsn2_set_elem(t, tsn2_num(start + j), argv[2 + j]); G_CHK; }
    G_SETLEN(len - del + items);
    return tsn2_arr_species_make(C, a, (uint32_t)del, true);
  }
  }
#undef G_CHK
#undef G_SETLEN
#undef G_MOVE
}
TSN2_NATIVE(tsn2_arr_shift) {
  if (__builtin_expect(TSN2_ARR_GENERIC(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('s', t, argc, argv);
  TSN2_UNUSED; TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF;
  if (tsn2_arr_wcheck(a, 's', 0, 0, 0)) return TSN2_UNDEF;
  if (!a->len) return TSN2_UNDEF;
  TsnV x = tsn2_el(a, 0); memmove(tsn2_arr_els_v(a), tsn2_arr_els_v(a) + 1, sizeof(TsnV) * (a->len - 1)); a->len--; tsn2_wb_range(tsn2_arr_els_v(a), a->len);
  return x;
}
TSN2_NATIVE(tsn2_arr_unshift) {
  if (__builtin_expect(TSN2_ARR_GENERIC(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('u', t, argc, argv);
  TSN2_UNUSED; TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF; uint32_t n = a->len;
  if (tsn2_arr_wcheck(a, 'u', 0, 0, (uint32_t)argc)) return TSN2_UNDEF;
  tsn2_arr_setlen_p(a, n + (uint32_t)argc);
  memmove(tsn2_arr_els_v(a) + argc, tsn2_arr_els_v(a), sizeof(TsnV) * n);
  if (argc) { tsn2_arr_mark_nn(a); memcpy(tsn2_arr_els_v(a), argv, sizeof(TsnV) * (size_t)argc); }
  tsn2_wb_range(tsn2_arr_els_v(a), a->len);
  return tsn2_num(a->len);
}
TSN2_FN bool tsn2_arr_species_plain(TsnV t);   // tsn2_js.h
// splice; want: the caller reads the result (else, on a plain array, the removed elements are not copied into a new one)
TSN2_FN TsnV tsn2_arr_splice_do(TsnV t, int argc, const TsnV *argv, bool want) {
  if (__builtin_expect(TSN2_ARR_GENERIC(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('x', t, argc, argv);
  TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF; uint32_t len = a->len;
  uint32_t s = tsn2_relidx(TSN2_ARG(0), len, 0), dc;
  if (argc == 0) dc = 0;
  else if (argc == 1) dc = len - s;
  else { double d = tsn2_toint_d(tsn2_tonum(argv[1])); dc = d < 0 ? 0 : d > len - s ? len - s : (uint32_t)d; }
  uint32_t ni = argc > 2 ? (uint32_t)argc - 2 : 0;
  if (tsn2_arr_wcheck(a, 'x', s, dc, ni)) return TSN2_UNDEF;
  if (!want && !tsn2_arr_species_plain(t)) want = true;   // (a species constructor runs: the result is made as always)
  TsnV removed = want ? tsn2_new_arr(dc, tsn2_arr_els_v(a) + s) : TSN2_UNDEF;
  if (ni > dc) { tsn2_arr_setlen_p(a, len + ni - dc); memmove(tsn2_arr_els_v(a) + s + ni, tsn2_arr_els_v(a) + s + dc, sizeof(TsnV) * (len - s - dc)); }
  else if (ni < dc) { memmove(tsn2_arr_els_v(a) + s + ni, tsn2_arr_els_v(a) + s + dc, sizeof(TsnV) * (len - s - dc)); a->len = len - (dc - ni); }
  for (uint32_t i = 0; i < ni; i++) tsn2_arr_put(a, s + i, argv[2 + i]);
  tsn2_wb_range(tsn2_arr_els_v(a), a->len);
  return want ? tsn2_arr_species(t, removed, dc, true) : TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_arr_splice) { TSN2_UNUSED; return tsn2_arr_splice_do(t, argc, argv, true); }
TSN2_NATIVE(tsn2_arr_fill) {
  if (__builtin_expect(TSN2_ARR_GENERIC(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('f', t, argc, argv);
  TSN2_UNUSED; TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF;
  uint32_t s = tsn2_relidx(TSN2_ARG(1), a->len, 0), e = tsn2_relidx(TSN2_ARG(2), a->len, a->len);
  if (tsn2_arr_wcheck(a, 'f', s, e, 0)) return TSN2_UNDEF;
  for (uint32_t i = s; i < e; i++) tsn2_arr_put(a, i, TSN2_ARG(0));
  tsn2_wb_range(tsn2_arr_els_v(a), a->len);
  return t;
}
TSN2_NATIVE(tsn2_arr_at) {
  if (__builtin_expect(!tsn2_isarr(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('a', t, argc, argv);
  TSN2_UNUSED; TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF;
  uint32_t len = a->len;   // (the length before the index's conversion: a valueOf may change the array)
  double d = tsn2_toint_d(tsn2_tonum(TSN2_ARG(0))); if (d < 0) d += len;
  return d < 0 || d >= len || d >= a->len ? TSN2_UNDEF : tsn2_el(a, (uint32_t)d);
}
TSN2_FN void tsn2_flat_into(TsnV r, TsnArr2 *a, double depth) {
  for (uint32_t i = 0; i < a->len; i++) {
    if (tsn2_arr_get(a, i) == TSN2_HOLE) continue;
    if (depth > 0 && tsn2_isarr(tsn2_arr_get(a, i))) tsn2_flat_into(r, tsn2_arr(tsn2_arr_get(a, i)), depth - 1);
    else tsn2_arr_push1(r, tsn2_arr_get(a, i));
  }
}
TSN2_NATIVE(tsn2_arr_flat) {
  TSN2_UNUSED; TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF;
  double d = TSN2_ARG(0) == TSN2_UNDEF ? 1 : tsn2_toint_d(tsn2_tonum(TSN2_ARG(0)));
  TsnV r = tsn2_new_arr(0, NULL); tsn2_flat_into(r, a, d); return tsn2_arr_species(t, r, 0, false);
}
TSN2_NATIVE(tsn2_arr_tostring) { TSN2_UNUSED; return tsn2_arr_join(self_, t, 0, NULL); }
// sort: stable merge sort; undefined last; default order compares ToString by code units
typedef struct { TsnV cmp; TsnStr2 **keys; } TsnSortCtx2;
TSN2_FN bool tsn2_sort_le(TsnSortCtx2 *c, TsnV *v, uint32_t i, uint32_t j) {  // element i may stay before element j
  if (c->cmp == TSN2_UNDEF) return tsn2_str_cmp(c->keys[i], c->keys[j]) <= 0;
  TsnV args[2] = { v[i], v[j] };
  double d = tsn2_tonum(tsn2_call(c->cmp, TSN2_UNDEF, 2, args));
  return !(d > 0);
}
TSN2_FN void tsn2_msort(TsnSortCtx2 *c, TsnV *v, uint32_t *ix, uint32_t *tmp, uint32_t n) {
  if (n < 2) return;
  uint32_t h = n / 2;
  tsn2_msort(c, v, ix, tmp, h); tsn2_msort(c, v, ix + h, tmp, n - h);
  uint32_t i = 0, j = h, k = 0;
  while (i < h && j < n) tmp[k++] = tsn2_sort_le(c, v, ix[i], ix[j]) ? ix[i++] : ix[j++];
  while (i < h) tmp[k++] = ix[i++];
  while (j < n) tmp[k++] = ix[j++];
  memcpy(ix, tmp, sizeof(uint32_t) * n);
}
#include "tsn2_sort.h"
typedef struct { TsnV *cmp; TsnV *v; } TsnSortUser2;   // the comparator and the rooted element array
TSN2_FN double tsn2_sort_user_cmp(void *ctx, const void *x, const void *y) {   // x, y: uint32 indices into v
  if (tsn2_pend) return 0;   // the comparator threw: finish without calling it again, the caller rethrows
  TsnSortUser2 *u = (TsnSortUser2 *)ctx;
  TsnV args[2] = { u->v[*(const uint32_t *)x], u->v[*(const uint32_t *)y] };
  return tsn2_tonum(tsn2_call(*u->cmp, TSN2_UNDEF, 2, args));
}
TSN2_NATIVE(tsn2_arr_sort) {
  TSN2_UNUSED; TsnV cmp = TSN2_ARG(0);
  if (cmp != TSN2_UNDEF && !tsn2_iscallable(cmp)) { tsn2_raise_type_v("The comparison function must be either a function or undefined: ", cmp, "", false); return TSN2_UNDEF; }
  if (__builtin_expect(TSN2_ARR_GENERIC(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('t', t, argc, argv);
  TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF;
  if (tsn2_arr_wcheck(a, 't', 0, 0, 0)) return TSN2_UNDEF;
  uint32_t n = 0, nu = 0, len = a->len;
  TsnV *v = (TsnV *)calloc(len + 1, sizeof(TsnV));
  TSN2_TMP_ROOTS(v, len + 1);   // the comparator may collect
  uint32_t nh = 0;   // holes go last, after the undefineds
  for (uint32_t i = 0; i < len; i++) { if (tsn2_arr_get(a, i) == TSN2_HOLE) nh++; else if (tsn2_arr_get(a, i) == TSN2_UNDEF) nu++; else v[n++] = tsn2_arr_get(a, i); }
  TsnSortCtx2 c = { cmp, NULL };
  TsnV *kv = cmp == TSN2_UNDEF ? (TsnV *)malloc(sizeof(TsnV) * (n + 1)) : NULL;
  TSN2_TMP_ROOTS(kv, kv ? n : 0);   // the keys stay alive while c.keys (malloc'd) points at them
  if (cmp == TSN2_UNDEF) {   // ToString of every element first (may allocate), then the string pointers (no allocation after)
    for (uint32_t i = 0; i < n; i++) kv[i] = TSN2_UNDEF;
    for (uint32_t i = 0; i < n; i++) kv[i] = tsn2_tostr(v[i]);
    c.keys = (TsnStr2 **)malloc(sizeof(TsnStr2 *) * (n + 1)); for (uint32_t i = 0; i < n; i++) c.keys[i] = tsn2_s(kv[i]);
  }
  uint32_t *ix = (uint32_t *)malloc(sizeof(uint32_t) * (n + 1)), *tmp = (uint32_t *)malloc(sizeof(uint32_t) * (n + 1));
  for (uint32_t i = 0; i < n; i++) ix[i] = i;
  TsnSortUser2 u = { &cmp, v };
  if (cmp == TSN2_UNDEF) tsn2_msort(&c, v, ix, tmp, n);   // a consistent order: any stable sort gives V8's result
  else tsn2_timsort(ix, sizeof(uint32_t), n, tsn2_sort_user_cmp, &u);   // V8's exact algorithm (inconsistent comparators)
  a = tsn2_arr(t);
  if (a->len < len) tsn2_arr_setlen_p(a, len);
  for (uint32_t i = 0; i < n; i++) { tsn2_arr_put(a, i, v[ix[i]]); }
  for (uint32_t i = n; i < n + nu; i++) tsn2_arr_put(a, i, TSN2_UNDEF);
  for (uint32_t i = n + nu; i < len; i++) tsn2_arr_put(a, i, TSN2_HOLE);
  tsn2_wb_range(tsn2_arr_els_v(a), len);
  free(v); free(kv); free(ix); free(tmp); free(c.keys);
  if (tsn2_pend) return TSN2_UNDEF;
  return t;
}

// ---- the global object ----
TSN2_FN TsnObj2 *tsn2_string_ctor_init(void);
TSN2_FN TsnV tsn2_json_object(void);
TSN2_FN void tsn2_coll_init(void);
TSN2_FN void tsn2_err_init(void);
TSN2_FN TsnV tsn2_console_object(void);

TSN2_FN TsnObj2 *tsn2_ns(const char *name) {   // a namespace object (Math, JSON, console) as a global
  TsnObj2 *o = tsn2_new_plain(32);
  tsn2_defv(tsn2_global, name, tsn2_ov(o), TSN2_A_NOENUM);
  return o;
}
TSN2_FN void tsn2_proxy_init(void);   // tsn2_proxy.h
TSN2_FN void tsn2_integ_init(void);   // tsn2_integ_lib.h
TSN2_FN void tsn2_iter_lib_init(void);  // tsn2_iter_lib.h
TSN2_FN void tsn2_args_init(void);      // tsn2_args.h
TSN2_FN void tsn2_arrsub_init(void);    // tsn2_arrsub.h
TSN2_FN void tsn2_weak_init(void);    // tsn2_weak.h
TSN2_FN void tsn2_sym_init(void);     // tsn2_sym.h
TSN2_FN void tsn2_misc_init(void);    // tsn2_misc.h
#if __has_include("tsn2_regex.h")   // RegExp (tsn2_regex.h): the hooks below call into it
#define TSN2_HAVE_REGEX 1
TSN2_FN bool tsn2_isregexp(TsnV v);
TSN2_FN TsnV tsn2_regexp_str_match(TsnV s, TsnV re);
TSN2_FN TsnV tsn2_regexp_str_matchall(TsnV s, TsnV re);
TSN2_FN TsnV tsn2_regexp_str_replace(TsnV s, TsnV re, TsnV repl, bool all);
TSN2_FN TsnV tsn2_regexp_str_split(TsnV s, TsnV re, TsnV limit);
TSN2_FN bool tsn2_re_proto_call(TsnV t, TsnStr2 *S, TsnV o, bool split, TsnV lim, TsnV *out);
TSN2_FN TsnV tsn2_regexp_str_search(TsnV s, TsnV re);
TSN2_FN bool tsn2_regexp_kind_get(TsnObj2 *o, TsnStr2 *k, TsnV *out);
TSN2_FN void tsn2_regexp_inspect(TsnSB2 *out, TsnObj2 *o);
TSN2_FN void tsn2_regexp_init(void);
#endif
#if __has_include("tsn2_date.h")
TSN2_FN void tsn2_date_init(void);    // tsn2_date.h
#endif
TSN2_FN void tsn2_lib2_init(void);   // tsn2_lib2.h
// The built-in groups a program may do without (src/emit_c.rs `groups`): main sets a group's installer before tsn2_start when
// the program names something of it (or may reach the global object dynamically); unset, the group is not installed and,
// nothing else naming its code, the link leaves that out (hello: RegExp, Date, JSON, String.prototype.normalize).
TSN2_VAR void (*tsn2_grp_regexp)(int phase);   // tsn2_regexp_grp: 0 String.prototype's methods, 1 RegExp
// what the rest of the runtime calls of RegExp's (set by tsn2_regexp_grp; no RegExp exists while they are unset)
typedef struct {
  bool (*proto_call)(TsnV t, TsnStr2 *S, TsnV o, bool split, TsnV lim, TsnV *out);
  TsnV (*split)(TsnV s, TsnV re, TsnV limit);
  TsnV (*replace)(TsnV s, TsnV re, TsnV repl, bool all);
  bool (*kind_get)(TsnObj2 *o, TsnStr2 *k, TsnV *out);
  void (*inspect)(TsnSB2 *out, TsnObj2 *o);
} TsnRxHooks2;
TSN2_VAR TsnRxHooks2 tsn2_rxh;
TSN2_FN void tsn2_regexp_grp(int phase);
TSN2_VAR void (*tsn2_grp_date)(void);
TSN2_VAR void (*tsn2_grp_json)(void);
TSN2_VAR void (*tsn2_grp_normalize)(void);
TSN2_FN void tsn2_json_init(void);
TSN2_FN void tsn2_normalize_init(void);
TSN2_VAR void (*tsn2_grp_math)(void);
TSN2_VAR void (*tsn2_grp_coll)(void);
TSN2_VAR void (*tsn2_grp_case)(void);
TSN2_VAR void (*tsn2_grp_proxy)(void);
TSN2_VAR void (*tsn2_grp_reflect)(void);
TSN2_FN void tsn2_coll_grp(void);
TSN2_FN void tsn2_case_grp(void);
TSN2_FN void tsn2_proxy_grp(void);
TSN2_FN void tsn2_reflect_grp(void);
// the Math group (src/emit_c.rs group_inits)
TSN2_FN TSN2_RCOLD void tsn2_math_grp(void) {
  TsnObj2 *m = tsn2_ns("Math");
  tsn2_defv(m, "E", tsn2_num(2.718281828459045), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(m, "LN10", tsn2_num(2.302585092994046), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(m, "LN2", tsn2_num(0.6931471805599453), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(m, "LOG10E", tsn2_num(0.4342944819032518), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(m, "LOG2E", tsn2_num(1.4426950408889634), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(m, "PI", tsn2_num(3.141592653589793), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(m, "SQRT1_2", tsn2_num(0.7071067811865476), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(m, "SQRT2", tsn2_num(1.4142135623730951), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
#define TSN2_DEFM(nm) (tsn2_defn)(m, #nm, tsn2_math_##nm)
  TSN2_DEFM(abs); TSN2_DEFM(floor); TSN2_DEFM(ceil); TSN2_DEFM(trunc); TSN2_DEFM(sign); TSN2_DEFM(sqrt); TSN2_DEFM(cbrt);
  TSN2_DEFM(sin); TSN2_DEFM(cos); TSN2_DEFM(tan); TSN2_DEFM(asin); TSN2_DEFM(acos); TSN2_DEFM(atan); TSN2_DEFM(atan2);
  TSN2_DEFM(sinh); TSN2_DEFM(cosh); TSN2_DEFM(tanh); TSN2_DEFM(asinh); TSN2_DEFM(acosh); TSN2_DEFM(atanh);
  TSN2_DEFM(exp); TSN2_DEFM(expm1); TSN2_DEFM(log); TSN2_DEFM(log2); TSN2_DEFM(log10); TSN2_DEFM(log1p);
  TSN2_DEFM(fround); TSN2_DEFM(clz32); TSN2_DEFM(round); TSN2_DEFM(random); TSN2_DEFM(pow); TSN2_DEFM(imul);
  TSN2_DEFM(hypot); TSN2_DEFM(max); TSN2_DEFM(min);
#undef TSN2_DEFM
}
TSN2_FN void tsn2_init_protos(void) {
  tsn2_k_prototype = tsn2_iname("prototype"); tsn2_k_constructor = tsn2_iname("constructor");
  tsn2_k_name = tsn2_iname("name"); tsn2_k_length = tsn2_iname("length"); tsn2_k_arguments = tsn2_iname("arguments"); tsn2_k_caller = tsn2_iname("caller");
  tsn2_k_message = tsn2_iname("message"); tsn2_k_stack = tsn2_iname("stack"); tsn2_k_cause = tsn2_iname("cause");
  // Object.prototype first: every default root class points at it
  tsn2_object_proto = tsn2_obj_alloc(tsn2_hc_newroot(32, TSN2_K_PLAIN, NULL));
  tsn2_empty_ro = tsn2_ov(tsn2_obj_alloc(tsn2_hc_root(4)));
  tsn2_gc_root(&tsn2_empty_ro);
  tsn2_function_proto = tsn2_new_plain(32);
  tsn2_array_proto = tsn2_new_plain(32);
  tsn2_number_proto = tsn2_new_plain(16);
  tsn2_boolean_proto = tsn2_new_plain(4);
  tsn2_string_proto = tsn2_new_plain(32);
  tsn2_global = tsn2_new_plain(32);
  tsn2_defn(tsn2_object_proto, "toString", tsn2_objproto_tostring);
  tsn2_defn(tsn2_object_proto, "valueOf", tsn2_objproto_valueof);
  tsn2_defn(tsn2_object_proto, "hasOwnProperty", tsn2_objproto_hasown);
  tsn2_defn(tsn2_function_proto, "toString", tsn2_fnproto_tostring);
  tsn2_defn(tsn2_function_proto, "call", tsn2_fnproto_call);
  tsn2_defn(tsn2_function_proto, "apply", tsn2_fnproto_apply);
  tsn2_defn(tsn2_function_proto, "bind", tsn2_fnproto_bind);
  tsn2_init_array_proto();
  tsn2_defn(tsn2_array_proto, "slice", tsn2_arr_slice);
  tsn2_defn(tsn2_array_proto, "concat", tsn2_arr_concat);
  tsn2_defn(tsn2_array_proto, "includes", tsn2_arr_includes);
  tsn2_defn(tsn2_array_proto, "lastIndexOf", tsn2_arr_lastindexof);
  tsn2_defn(tsn2_array_proto, "sort", tsn2_arr_sort);
  tsn2_defn(tsn2_array_proto, "reverse", tsn2_arr_reverse);
  tsn2_defn(tsn2_array_proto, "splice", tsn2_arr_splice);
  tsn2_defn(tsn2_array_proto, "shift", tsn2_arr_shift);
  tsn2_defn(tsn2_array_proto, "unshift", tsn2_arr_unshift);
  tsn2_defn(tsn2_array_proto, "fill", tsn2_arr_fill);
  tsn2_defn(tsn2_array_proto, "at", tsn2_arr_at);
  tsn2_defn(tsn2_array_proto, "flat", tsn2_arr_flat);
  tsn2_defn(tsn2_array_proto, "toString", tsn2_arr_tostring);
  // indexOf with fromIndex replaces the slice's version
  if (tsn2_mp_tsn2_arr_indexof) { *tsn2_slot(tsn2_array_proto, (uint32_t)tsn2_hc_find(tsn2_array_proto->hc, tsn2_iname("indexOf"))) = tsn2_closure(tsn2_arr_indexof2, "indexOf", 0, NULL); tsn2_wb_range(tsn2_array_proto, 1 + tsn2_array_proto->hc->cap); }
  tsn2_defn(tsn2_number_proto, "toString", tsn2_numproto_tostring);
  tsn2_defn(tsn2_number_proto, "toFixed", tsn2_numproto_tofixed);
  tsn2_defn(tsn2_number_proto, "toExponential", tsn2_unsup_toexp);
  tsn2_defn(tsn2_string_proto, "normalize", tsn2_unsup_normalize);
  tsn2_defn(tsn2_number_proto, "toPrecision", tsn2_numproto_toprecision);
  tsn2_defn(tsn2_number_proto, "valueOf", tsn2_numproto_valueof);
  tsn2_defn(tsn2_boolean_proto, "toString", tsn2_boolproto_tostring);
  tsn2_defn(tsn2_boolean_proto, "valueOf", tsn2_boolproto_valueof);

  // constructors and namespaces
  TsnV objc = tsn2_native_ctor("Object", tsn2_object_call, tsn2_object_ctor);
  TsnObj2 *oc = tsn2_o(objc);
  tsn2_defn(oc, "keys", tsn2_object_keys);
  tsn2_defn(oc, "values", tsn2_object_values);
  tsn2_defn(oc, "entries", tsn2_object_entries);
  tsn2_defn(oc, "assign", tsn2_object_assign);
  tsn2_defn(oc, "fromEntries", tsn2_object_fromentries);
  tsn2_defv(oc, "prototype", tsn2_ov(tsn2_object_proto), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_object_proto, "constructor", objc, TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "Object", objc, TSN2_A_NOENUM);

  TsnV fnc = tsn2_native_ctor("Function", tsn2_function_call, tsn2_function_ctor);
  tsn2_defv(tsn2_function_proto, "constructor", fnc, TSN2_A_NOENUM);
  tsn2_defv(tsn2_o(fnc), "prototype", tsn2_ov(tsn2_function_proto), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_global, "Function", fnc, TSN2_A_NOENUM);

  TsnV arrc = tsn2_native_ctor("Array", tsn2_array_call, tsn2_array_ctor);
  tsn2_defn(tsn2_o(arrc), "isArray", tsn2_array_isarray);
  tsn2_defn(tsn2_o(arrc), "from", tsn2_array_from);
  tsn2_defn(tsn2_o(arrc), "of", tsn2_array_of);
  tsn2_defv(tsn2_o(arrc), "prototype", tsn2_ov(tsn2_array_proto), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_array_proto, "constructor", arrc, TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "Array", arrc, TSN2_A_NOENUM);

  TsnV numc = tsn2_native_ctor("Number", tsn2_number_call, tsn2_wrapper_ctor);
  TsnObj2 *nc = tsn2_o(numc);
  tsn2_defn(nc, "isInteger", tsn2_number_isinteger);
  tsn2_defn(nc, "isSafeInteger", tsn2_number_issafeinteger);
  tsn2_defn(nc, "isFinite", tsn2_number_isfinite);
  tsn2_defn(nc, "isNaN", tsn2_number_isnan);
  tsn2_defv(nc, "MAX_SAFE_INTEGER", tsn2_num(9007199254740991.0), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(nc, "MIN_SAFE_INTEGER", tsn2_num(-9007199254740991.0), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(nc, "EPSILON", tsn2_num(2.220446049250313e-16), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(nc, "MAX_VALUE", tsn2_num(1.7976931348623157e308), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(nc, "MIN_VALUE", tsn2_num(5e-324), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(nc, "POSITIVE_INFINITY", tsn2_num(INFINITY), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(nc, "NEGATIVE_INFINITY", tsn2_num(-INFINITY), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(nc, "NaN", tsn2_num(NAN), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(nc, "prototype", tsn2_ov(tsn2_number_proto), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_number_proto, "constructor", numc, TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "Number", numc, TSN2_A_NOENUM);

  TsnV boolc = tsn2_native_ctor("Boolean", tsn2_boolean_call, tsn2_wrapper_ctor);
  tsn2_defv(tsn2_o(boolc), "prototype", tsn2_ov(tsn2_boolean_proto), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_boolean_proto, "constructor", boolc, TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "Boolean", boolc, TSN2_A_NOENUM);

  TsnV pf = tsn2_closure(tsn2_global_parsefloat, "parseFloat", 0, NULL), pi = tsn2_closure(tsn2_global_parseint, "parseInt", 0, NULL);
  tsn2_defv(nc, "parseFloat", pf, TSN2_A_NOENUM); tsn2_defv(nc, "parseInt", pi, TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "parseFloat", pf, TSN2_A_NOENUM); tsn2_defv(tsn2_global, "parseInt", pi, TSN2_A_NOENUM);
  tsn2_defn(tsn2_global, "eval", tsn2_global_eval);   // a value programs keep in tables (get-intrinsic); calling it stops
  tsn2_defn(tsn2_global, "isNaN", tsn2_global_isnan);
  tsn2_defn(tsn2_global, "isFinite", tsn2_global_isfinite);
  tsn2_defv(tsn2_global, "NaN", tsn2_num(NAN), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_global, "Infinity", tsn2_num(INFINITY), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_global, "undefined", TSN2_UNDEF, TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_global, "globalThis", tsn2_ov(tsn2_global), TSN2_A_NOENUM);

  if (tsn2_grp_math) tsn2_grp_math();

  tsn2_string_ctor_init();
  if (tsn2_grp_json) tsn2_grp_json();
  tsn2_coll_init();
  tsn2_err_init();
  tsn2_proxy_init();
  tsn2_integ_init();
  tsn2_weak_init();
  tsn2_sym_init();
  tsn2_iter_lib_init();
  tsn2_arrsub_init();
  tsn2_args_init();
  tsn2_misc_init();
  if (tsn2_grp_regexp) tsn2_grp_regexp(1);
  if (tsn2_grp_date) tsn2_grp_date();
  tsn2_defv(tsn2_global, "console", tsn2_console_object(), TSN2_A_NOENUM);
  tsn2_lib2_init();
}

// a free name: [[Get]] on the global object; a missing one is a ReferenceError
TSN2_FN bool tsn2_has(TsnV o, TsnV k);
TSN2_FN TsnV tsn2_global_get(TsnStr2 *k, TsnIC2 *ic) {
  TsnV g = tsn2_ov(tsn2_global);
  if (__builtin_expect(ic->hc == tsn2_global->hc, 1)) return *tsn2_ic_slot(tsn2_global, ic);
  int i = tsn2_hc_find(tsn2_global->hc, k);
  if (i < 0) {
    // inherited from Object.prototype (babel output reads the global `toString`, `hasOwnProperty`)
    if (tsn2_global->hc->proto && tsn2_has(g, tsn2_sv(k))) return tsn2_getk(g, k);
    char *ks = tsn2_str_cstr(k); size_t n = strlen(ks) + 32; char *m = (char *)malloc(n);
    snprintf(m, n, "%s is not defined", ks); tsn2_raise(4 /* TSN2_E_REFERENCE */, m); free(m); free(ks);
    return TSN2_UNDEF;
  }
  if (tsn2_hc_attr(tsn2_global->hc, (uint32_t)i) & TSN2_A_ACC) return tsn2_acc_get(*tsn2_slot(tsn2_global, (uint32_t)i), g);   // (never cached)
  tsn2_ic_fill(ic, tsn2_global->hc, (uint32_t)i);
  return *tsn2_slot(tsn2_global, (uint32_t)i);
}
// the prototype for a built-in instance created with newTarget (subclasses pass their own constructor)
TSN2_FN TsnObj2 *tsn2_proto_from_ctor(TsnV nt, TsnObj2 *dflt) {
  if (!tsn2_iscallable(nt)) return dflt;
  TsnV p;
  if (!tsn2_fn_proto_slot(tsn2_o(nt), &p)) p = tsn2_getk(nt, tsn2_k_prototype);
  return tsn2_isobj(p) ? tsn2_o(p) : dflt;
}

#include "tsn2_lib_str.h"
#include "tsn2_strfn.h"
#include "tsn2_json.h"
#include "tsn2_coll.h"
#include "tsn2_collfn.h"
#include "tsn2_err.h"
#include "tsn2_fnlen.h"
#include "tsn2_arrsub.h"
#include "tsn2_ownkeys.h"
#include "tsn2_proxy.h"
#include "tsn2_gwatch.h"
#include "tsn2_closed.h"
#include "tsn2_integ_lib.h"
#include "tsn2_weak.h"
#include "tsn2_sym.h"
#include "tsn2_iter_lib.h"
#include "tsn2_args.h"
#include "tsn2_misc.h"
#ifdef TSN2_HAVE_REGEX
#include "tsn2_regex.h"
#endif
#if __has_include("tsn2_date.h")
#include "tsn2_date.h"
#endif
#endif
