// Function source text: Function.prototype.toString (docs/design-v2-ir.md §1.6). The program carries, per unit, one
// entry per function (TSN2_FNSRC, section tsn2_src: its [[Call]] entry, its module's text blob and its span) and each
// module's text once, compressed (tsn2_srcpos.h) (src/emit_c_fnsrc.rs). toString finds the entry by the function's code pointer and slices; nothing
// is cached (toString is rare). TypeScript blobs are already stripped like Node's strip-types (src/hir_src.rs).
#ifndef TSN2_FNSRC_H
#define TSN2_FNSRC_H

typedef struct TsnFnSrc2 { TsnCode2 code; const TsnLz2 *blob; uint32_t start, end, kind; } TsnFnSrc2;
enum { TSN2_SRC_SLICE = 0, TSN2_SRC_NATIVE = 1 /* kinds >= 2: refused, naming tsn2_src_refused[kind] */ };
#ifdef __APPLE__
#define TSN2_FNSRC(h, blob, s, e, k) \
  static const TsnFnSrc2 fsrc_##h __attribute__((section("__DATA,tsn2_src"), used, aligned(8))) = { e_##h, blob, s, e, k };
#else
#define TSN2_FNSRC(h, blob, s, e, k) \
  static const TsnFnSrc2 fsrc_##h __attribute__((section("tsn2_src"), used, aligned(8))) = { e_##h, blob, s, e, k };
#endif
TSN2_SEC_BOUNDS(const TsnFnSrc2, tsn2_src);
// defined (weak) by every unit of a program built with TSN_V2_FN_SOURCE=none
extern const char tsn2_fnsrc_none TSN2_WEAK_REF;

TSN2_FN TsnV tsn2_fnsrc_native(const char *nm) {
  if (!nm || !strncmp(nm, "bound ", 6)) nm = "";
  char b[192]; int n = snprintf(b, sizeof b, "function %s() { [native code] }", nm);
  return tsn2_sv(tsn2_str_utf8(b, (size_t)(n < (int)sizeof b ? n : (int)sizeof b - 1)));
}

// ---- library classes that are callable, as Node's functions of the same name are ----
// a class whose [[Call]] constructs (lib/node/buffer.ts: Node's Buffer is callable without `new`)
TSN2_FN TsnV tsn2_class_call_new(TsnFn2 *self, TsnV this_, int argc, const TsnV *argv) { (void)this_; return self->construct(self, argc, argv, tsn2_ov((TsnObj2 *)self)); }
// (its source text was found by the code it had: tsn2_fnproto_tostring shows [native code] for this code)
TSN2_FN TsnV __tsn2_class_callable(TsnV c) { TsnFn2 *f = (TsnFn2 *)tsn2_o(c); f->code = tsn2_class_call_new; return TSN2_UNDEF; }
// a class whose [[Call]] runs a function on the caller's `this` (lib/node/events.ts: `EventEmitter.call(this)` in a
// constructor function that inherits with util.inherits — Node's EventEmitter is a function)
TSN2_VAR TsnV tsn2_class_calls[8][2]; TSN2_VAR uint32_t tsn2_class_ncalls;
// Some Node constructors also act as factories on a plain call. Let their
// library handler choose whether to initialize this or return a new object.
TSN2_VAR uint8_t tsn2_class_factories;
TSN2_FN TsnV tsn2_class_call_this(TsnFn2 *self, TsnV this_, int argc, const TsnV *argv) {
  for (uint32_t i = 0; i < tsn2_class_ncalls; i++)
    if (tsn2_o(tsn2_class_calls[i][0]) == (TsnObj2 *)self) {
      if (tsn2_class_factories & (1u << i)) return tsn2_call(tsn2_class_calls[i][1], this_, argc, argv);
      if (tsn2_isobj(this_)) { tsn2_call(tsn2_class_calls[i][1], this_, argc, argv); return TSN2_UNDEF; }
      break;
    }
  tsn2_throw_type_r("Class constructor %s cannot be invoked without 'new'", self->name);
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_class_call(TsnV c, TsnV f) {
  if (tsn2_class_ncalls == 8) tsn2_unsupported("more than 8 callable library classes");
  tsn2_class_calls[tsn2_class_ncalls][0] = c; tsn2_class_calls[tsn2_class_ncalls++][1] = f;
  TsnFn2 *fn = (TsnFn2 *)tsn2_o(c); fn->code = tsn2_class_call_this;
  return TSN2_UNDEF;
}
TSN2_FN TsnV __tsn2_class_call_factory(TsnV c, TsnV f) {
  __tsn2_class_call(c, f);
  tsn2_class_factories |= 1u << (tsn2_class_ncalls - 1);
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_fnsrc_tostring(TsnV t) {
  static const char *const refused[] = { "", "", "a TypeScript enum", "a TypeScript namespace", "a parameter property", "a decorator", "a `<T>x` type assertion" };
  if (!tsn2_isfn(t)) {
    // a callable proxy: the native form (NativeFunction source text, spec 20.2.3.5 step 3)
    if (tsn2_isobj(t) && tsn2_o(t)->hc->kind == TSN2_K_PROXY && tsn2_iscallable(t)) return tsn2_fnsrc_native("");
    tsn2_throw_type_r("%s", "Function.prototype.toString requires that 'this' be a Function");
    return TSN2_UNDEF;
  }
  TsnFn2 *f = (TsnFn2 *)tsn2_o(t);
  if ((f->flags & TSN2_FN_BUILTIN) || !(f->flags & TSN2_FN_USER)) return tsn2_fnsrc_native(f->name);
  if (f->code == tsn2_class_call_new || f->code == tsn2_class_call_this) return tsn2_fnsrc_native(f->name);   // a callable library class (tsn2_bytes.h)
  if (&tsn2_fnsrc_none) {
    tsn2_throw_type_r("%s", "Function.prototype.toString: this program was built without function source text (TSN_V2_FN_SOURCE=none)");
    return TSN2_UNDEF;
  }
  tsn2_unpack(__start_tsn2_src);   // tsn2_pack.h
  if (__start_tsn2_src)
    for (const TsnFnSrc2 *e = __start_tsn2_src; e < __stop_tsn2_src; e++) {
      if (e->code != f->code) continue;
      if (e->kind == TSN2_SRC_NATIVE) return tsn2_fnsrc_native(f->name);
      if (e->kind != TSN2_SRC_SLICE || !e->blob) {
        char m[160];
        snprintf(m, sizeof m, "Function.prototype.toString of a function containing %s (TypeScript syntax that is not erasable)", e->kind < sizeof refused / sizeof *refused ? refused[e->kind] : "TypeScript syntax");
        return tsn2_unsup(m);
        return TSN2_UNDEF;
      }
      const char *t = tsn2_unz(e->blob);
      if (!t || e->end > e->blob->n || e->start > e->end) break;
      return tsn2_sv(tsn2_str_utf8(t + e->start, e->end - e->start));
    }
  return tsn2_unsup("Function.prototype.toString of a function without source text");
  return TSN2_UNDEF;
}
#endif
