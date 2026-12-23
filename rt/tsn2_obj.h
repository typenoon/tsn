// tsn2_obj.h — the v2 unified object model (docs/design-v2-ir.md §1.2–1.3). Included by tsn2.h.
//
// Every JS object is a TsnObj2: one header word (its hidden class) followed by `hc->cap` inline value slots. The hidden class
// (TsnHC2) holds the own keys in insertion order (interned names: key equality is pointer equality), the inline capacity, and
// the transition tree. Objects of the same capacity that get the same keys in the same order share one hidden class, whether
// they came from a literal (the compiler emits the literal's keys; the allocation goes straight to the final class) or were
// built key by key at run time.
//
// Overflow: when an object needs more keys than its inline capacity, its last inline slot holds a pointer to an overflow array
// and keys from position cap-1 on live there. Which layout applies is a property of the hidden class (nkeys > cap), so an
// inline cache keyed by the hidden class stays exact.
//
// Heap layouts (traced by tsn2_trace_block in tsn2_gc_impl.h): objects are TSN2_GK_OBJ blocks; overflow arrays, element
// buffers and cells are TSN2_GK_VALS blocks (every word a tagged value); slot cap-1 of an object whose class has more keys
// than inline slots, TsnArr2.el and TsnFn2.env[i] are raw block pointers. Hidden classes are malloc'd (tsn2_hc_new) and
// never collected; their proto pointers are roots.
//
// Slice limits (later lanes): no delete/dictionary mode.
#ifndef TSN2_OBJ_H
#define TSN2_OBJ_H

#define TSN2_OBJ 0xFFFCull

typedef struct { TsnStr2 *k; struct TsnHC2 *c; uint8_t a; } TsnHCEdge2;   // a transition: to class c, whose next key is k, with attributes a
// what few classes have
struct TsnEnumCache2;
typedef struct TsnHCRare2 {
  uint32_t nptr, ptrcap, nftr, ftrcap;
  struct TsnHC2 **ptr;          // [[SetPrototypeOf]] transitions: the classes reached (matched by their proto)
  struct TsnHC2 **ftr;          // flag transitions (preventExtensions / seal / freeze): same keys, more flags
  struct TsnHC2 *ektr[5];       // arrays: the same class of each other elements kind (tsn2_arr.h)
  uint8_t *kinds;               // a kinded class: the kind of each slot; unkind: the plain class it copies (tsn2_kind.h)
  struct TsnHC2 *unkind, *kinded;   // kinded: a plain class's kinded copy
  struct TsnEnumCache2 *enumc;  // cached for-in own enumerable string keys + slot offsets (tsn2_syn.h)
} TsnHCRare2;
typedef struct TsnHC2 {
  uint32_t nkeys, cap;          // own keys; inline slots of every object with this class
  uint16_t kind;                // TSN2_K_PLAIN / TSN2_K_FUNC / TSN2_K_ARRAY (an object kind never changes by transitions)
  uint8_t ekind;                // arrays: the elements kind
  uint8_t order;                // 0 not known, 1 the key order is the property order, 2 it is not (tsn2_plain_order); + 4 no enumerable string key, 8 some (tsn2_no_enum)
  uint32_t oflags;              // TSN2_HC_* (tsn2_integ.h); inherited by key transitions
  struct TsnObj2 *proto;        // [[Prototype]] of every object with this class (NULL: Object.prototype, the default)
  TsnStr2 **keys;               // interned key strings, insertion order (tsn2_hckeys.h)
  struct TsnHC2 *parent;        // the class this one was made from (NULL: a root)
  uint32_t ntr, trcap;          // key transitions (tsn2_hctree.h); one alone (trcap 0) is tr1
  union { TsnHCEdge2 *tr; struct TsnHC2 *tr1; };
  uint8_t *attr;                // per key position: TSN2_A_* bits (deviations from a plain data property); NULL = all 0
  TsnHCRare2 *rare;
} TsnHC2;
#define TSN2_HC_NOEXT 1         // not extensible
#define TSN2_HC_SEALED 2        // array elements are non-configurable (named keys carry their own attributes)
#define TSN2_HC_FROZEN 4        // array elements and length are read-only
#define TSN2_HC_PROTO 8         // the unshared class of an object that is a prototype (changes bump tsn2_proto_epoch)
#define TSN2_HC_EATTR 128       // an array with per-element attributes (tsn2_integ.h: Object.defineProperty of an element)
#define TSN2_HC_INTEG (TSN2_HC_NOEXT | TSN2_HC_SEALED | TSN2_HC_FROZEN | TSN2_HC_EATTR)   // (the fast element writes skip all)
#define TSN2_HC_BUILTIN 16      // the class of a built-in prototype (tsn2_closed.h; set on the unshared TSN2_HC_PROTO class)
#define TSN2_HC_DICT 64         // a dictionary-mode object's own class, changed in place (tsn2_dict.h): no cache may hold it
#define TSN2_HC_GBUILTIN 32     // the class of a built-in global object (Math, a constructor; only with ckeys: tsn2_closed.h)
TSN2_FN void tsn2_cw_gwrite(TsnV o, TsnV k);
TSN2_FN void tsn2_cw_hit(TsnV k);
struct TsnObj2; struct TsnStr2;
// a computed-key write / delete / definition on a built-in global object (with ckeys only those carry the flag)
#define TSN2_CW_GCHK(o, k) do { if (__builtin_expect(tsn2_isobj(o) && (tsn2_o(o)->hc->oflags & TSN2_HC_GBUILTIN), 0)) tsn2_cw_gwrite((o), (k)); } while (0)
TSN2_FN void tsn2_mark_builtin(struct TsnObj2 *p);
TSN2_FN void tsn2_mark_proto(struct TsnObj2 *p);
// opt seal (src/predict_seal.rs): the built-in prototypes, constructors and global objects are sealed (tsn2_closed.h)
TSN2_VAR bool tsn2_sealon;
#define TSN2_HC_SEALMASK (TSN2_HC_BUILTIN | TSN2_HC_GBUILTIN)
TSN2_FN void tsn2_seal_write(struct TsnObj2 *p, struct TsnStr2 *k, const char *op);
// a write (op) of key k (NULL: the prototype) to p: on a sealed built-in, allowed or the program stops (only the generic
// write paths and the defining built-ins ask; no inline cache ever holds a sealed object's class)
#define TSN2_SEAL_CHK(p, k, op) do { if (__builtin_expect(((p)->hc->oflags & TSN2_HC_SEALMASK) != 0, 0) && tsn2_sealon) tsn2_seal_write((p), (k), (op)); } while (0)
#define TSN2_SEALED(p) (((p)->hc->oflags & TSN2_HC_SEALMASK) != 0)
// property attributes (0 = writable, enumerable, configurable data property). An accessor's slot holds a TsnAcc2 pair object
// pointer (an ordinary GC pointer: the slot layout does not change).
#define TSN2_A_RO 1
#define TSN2_A_NOENUM 2
#define TSN2_A_NOCONF 4
#define TSN2_A_ACC 8
#define TSN2_A_WATCH 16   // a global the program reads directly (tsn2_gwatch.h)
typedef struct TsnAcc2 { struct TsnHC2 *hc; TsnV get, set; } TsnAcc2;  // an object (kind TSN2_K_ACCPAIR), never JS-visible
static inline uint8_t tsn2_hc_attr(const TsnHC2 *h, uint32_t i) { return h->attr ? h->attr[i] : 0; }
// private names (#x) are interned-like key strings with pad = 2: own entries that no enumeration, inspect or JSON sees
static inline bool tsn2_key_private(const TsnStr2 *k) { return k->pad == 2; }

typedef struct TsnObj2 { TsnHC2 *hc; TsnV s[]; } TsnObj2;
#define TSN2_K_PLAIN 0
#define TSN2_K_FUNC 1
#define TSN2_K_ARRAY 2
#define TSN2_K_ACCPAIR 3
// built-in kinds with internal slots after the header (tsn2_lib.h): Map, Set, Error, primitive wrappers
#define TSN2_K_MAP 4
#define TSN2_K_SET 5
#define TSN2_K_ERROR 6
// ArrayBuffer / views (typed arrays, DataView, Buffer): rt/tsn2_bytes.h; integer keys of a view go to tsn2_bytes_get / set
#define TSN2_K_ABUF 20
#define TSN2_K_BYTES 21
TSN2_FN bool tsn2_bytes_get(struct TsnObj2 *o, int64_t i, TsnV *out);
TSN2_FN int64_t tsn2_bytes_key(struct TsnObj2 *o, TsnStr2 *k);
TSN2_FN bool tsn2_bytes_set(TsnV ov, int64_t i, TsnV v);
TSN2_FN bool tsn2_bytes_elem_get(TsnV o, TsnV k, TsnV *out);
TSN2_FN TsnV tsn2_ta_elem(TsnV o, TsnV k);
TSN2_FN bool tsn2_bytes_elem_set(TsnV o, TsnV k, TsnV v);
TSN2_FN int tsn2_bytes_has(struct TsnObj2 *o, TsnStr2 *k); TSN2_FN int64_t tsn2_bytes_len(struct TsnObj2 *o);   // tsn2_bytes.h
#define TSN2_K_PROXY 8   // tsn2_proxy.h: every slow path dispatches on it first; no IC ever holds its hidden class

// Arrays: an object with one inline slot for named properties, then the elements (packed TsnV in the slice; elements
// kinds — packed f64 / int / object, holes — are a later lane).
typedef struct TsnArr2 { struct TsnHC2 *hc; TsnV s0; uint32_t len, cap; TsnV *el; } TsnArr2;

// Function objects: an object with one inline slot (its own properties overflow from there), then the code and the
// captured cells. Code is the [[Call]] entry; `name` is the function's name property (NamedEvaluation done at compile time).
struct TsnFn2;
typedef TsnV (*TsnCode2)(struct TsnFn2 *self, TsnV this_, int argc, const TsnV *argv);
// construct: the [[Construct]] entry (NULL: not a constructor); inst_cap / inst_hc: inline capacity of the instances it
// creates and the cached root class whose [[Prototype]] is the current F.prototype (checked on every construct).
typedef TsnV (*TsnCtor2)(struct TsnFn2 *self, int argc, const TsnV *argv, TsnV new_target);
typedef struct TsnFn2 { TsnHC2 *hc; TsnV s0; TsnCode2 code; const char *name; TsnCtor2 construct; uint32_t flags, inst_cap; TsnHC2 *inst_hc; uint32_t nenv, vmask; TsnV env[]; } TsnFn2;   // vmask: env slots holding values (tsn2_fn_vmask)
#define TSN2_FN_CLASS 1      // a class constructor ([[Call]] throws; inspect prints [class X])
#define TSN2_FN_DERIVED 2    // a derived class constructor
#define TSN2_FN_VALENV 4     // env holds values (native closures: tsn2_closure_cv), not cell pointers (traced as such)
#define TSN2_FN_BUILTIN 8    // a built-in written in TS (lib/js, rt/tsn2_js.h): toString shows [native code]
#define TSN2_FN_USER 16      // made by generated code (tsn2_closure_u): toString needs its source text; any other function object
                             // without TSN2_FN_USER is the runtime's own (C): toString shows [native code]
#define TSN2_FN_SLOPPY 32    // an ordinary function of sloppy code: own `arguments` / `caller` (tsn2_ownkeys.h)
#define TSN2_FN_GEN 64       // a generator function
#define TSN2_FN_AGEN 128     // (with TSN2_FN_GEN) an async generator function
#define TSN2_FN_ASYNC 256    // an async function (not a generator)

static inline bool tsn2_isobj(TsnV v) { return TSN2_TOP(v) == TSN2_OBJ; }
static inline TsnObj2 *tsn2_o(TsnV v) { return (TsnObj2 *)(uintptr_t)(v & 0x0000FFFFFFFFFFFFull); }
static inline TsnV tsn2_ov(TsnObj2 *o) { return (TSN2_OBJ << 48) | (uint64_t)(uintptr_t)o; }

// property keys: interned strings (tsn2_str.h); ToPropertyKey of a value
TSN2_FN TsnStr2 *tsn2_key(TsnV k);

// ---- hidden classes ----
#include "tsn2_hckeys.h"
#include "tsn2_hctree.h"   // making classes; transitions
TSN2_VAR TsnHC2 *tsn2_hcroots[33];  // root (empty) class per inline capacity 0..32
TSN2_VAR TsnObj2 *tsn2_object_proto; TSN2_VAR TsnObj2 *tsn2_function_proto; TSN2_VAR TsnObj2 *tsn2_array_proto;
TSN2_VAR TsnV tsn2_empty_ro;   // shared immutable empty plain object for read-only default `{}` (src/mir_emptyobj.rs)
TSN2_FN TsnHC2 *tsn2_hc_root(uint32_t cap) {
  if (cap > 32) cap = 32;
  if (!tsn2_hcroots[cap]) { TsnHC2 *h = tsn2_hc_new(); h->cap = cap; h->proto = tsn2_object_proto; tsn2_hcroots[cap] = h; tsn2_mark_proto(h->proto); }
  return tsn2_hcroots[cap];
}
// a new root class (no keys) with its own [[Prototype]] / kind (built-in objects: Map, Set, Error, ...; instances of a constructor)
TSN2_FN TsnHC2 *tsn2_hc_newroot(uint32_t cap, uint32_t kind, TsnObj2 *proto) {
  TsnHC2 *h = tsn2_hc_new(); h->cap = cap; h->kind = kind; h->proto = proto;
  tsn2_mark_proto(proto);
  return h;
}
TSN2_FN TsnHC2 *tsn2_hc_proot(uint32_t cap, uint32_t kind, TsnObj2 *proto);   // the same, one for all who ask (tsn2_integ.h)
TSN2_VAR TsnHC2 *tsn2_null_root;
static inline TsnHC2 *tsn2_hc_nullroot(void) {
  if (__builtin_expect(!tsn2_null_root, 0)) tsn2_null_root = tsn2_hc_proot(4, TSN2_K_PLAIN, NULL);
  return tsn2_null_root;
}
TSN2_VAR TsnHC2 *tsn2_fn_root; TSN2_VAR TsnHC2 *tsn2_arr_root;
TSN2_FN TsnHC2 *tsn2_hc_fnroot(void) {
  if (!tsn2_fn_root) { tsn2_fn_root = tsn2_hc_new(); tsn2_fn_root->cap = 1; tsn2_fn_root->kind = TSN2_K_FUNC; tsn2_fn_root->proto = tsn2_function_proto; tsn2_mark_proto(tsn2_function_proto); }
  return tsn2_fn_root;
}
TSN2_FN TsnHC2 *tsn2_hc_arrroot(void) {
  if (!tsn2_arr_root) { tsn2_arr_root = tsn2_hc_new(); tsn2_arr_root->cap = 1; tsn2_arr_root->kind = TSN2_K_ARRAY; tsn2_arr_root->proto = tsn2_array_proto; tsn2_mark_proto(tsn2_array_proto); }
  return tsn2_arr_root;
}
TSN2_FN int tsn2_dict_find(const TsnHC2 *h, const TsnStr2 *k);   // tsn2_dict.h
#include "tsn2_hcfind.h"   // the key lookup cache
static inline int tsn2_hc_find(const TsnHC2 *h, const TsnStr2 *k) {
  if (h->nkeys > 6) return tsn2_hc_find_big(h, k);   // tsn2_hcfind.h
  for (uint32_t i = 0; i < h->nkeys; i++) if (h->keys[i] == k) return (int)i;
  return -1;
}
// address of the value of key position i in o (inline or overflow, by o's class)
static inline TsnV *tsn2_slot(TsnObj2 *o, uint32_t i) {
  TsnHC2 *h = o->hc;
  if (h->nkeys <= h->cap || i < h->cap - 1) return &o->s[i];
  return &((TsnV *)(uintptr_t)o->s[h->cap - 1])[i - (h->cap - 1)];
}

// a new object of class h (zeroed slots). May collect.
TSN2_FN TsnObj2 *tsn2_obj_alloc(TsnHC2 *h) {
  TsnObj2 *o = (TsnObj2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnObj2) + sizeof(TsnV) * h->cap);
  o->hc = h;
  return o;
}
// ---- literal slack (REPORT-v2mega, round 2) ----
// An object literal's class has as many inline slots as the literal has keys (tsn2_lit_hc, the compiler's NewLit shapes),
// so an object that gains a key afterwards (`{ value }` then `.typed`, `.issues`; a schema literal then `['~standard']`)
// moves into the overflow layout: an 8-word array, every later read of it out of the inline caches' fast paths. When the
// first object of such a class L enters the overflow layout, the class variables of L's shape (the generated code's
// `vhcl_*`, registered by tsn2p_shape_hcv; tsn2_new_obj's site caches follow on their next use) switch to G: the same keys,
// TSN2_LIT_SLACK more inline slots (at most 32). Objects made before keep L (the code's class tests then miss them: the
// generic path); slot positions are those of L. G may grow again the same way. Only plain literal classes (no
// attributes, Object.prototype) grow. tsn2_lith: L -> G and G -> the original L (open addressing on the class pointer).
#ifndef TSN2_LIT_SLACK
#define TSN2_LIT_SLACK 2
#endif
typedef struct { TsnHC2 *h, *grown, *orig; uint8_t reg; } TsnLitE2;
TSN2_VAR struct { TsnLitE2 *e; uint32_t n, mask, ngrown; TsnHC2 ***vars; uint32_t nvars, varcap; } tsn2_lith;
TSN2_FN TsnLitE2 *tsn2_lit_find(const TsnHC2 *h, bool add) {
  if (!tsn2_lith.e) {
    if (!add) return NULL;
    tsn2_lith.mask = 255; tsn2_lith.e = (TsnLitE2 *)calloc(256, sizeof(TsnLitE2));
    if (!tsn2_lith.e) tsn2_oom();
  }
  uint32_t i = (uint32_t)(((uintptr_t)h >> 4) * 0x9E3779B1u) & tsn2_lith.mask;
  for (;; i = (i + 1) & tsn2_lith.mask) {
    TsnLitE2 *e = &tsn2_lith.e[i];
    if (e->h == h) return e;
    if (!e->h) break;
  }
  if (!add) return NULL;
  if ((tsn2_lith.n + 1) * 2 > tsn2_lith.mask) {   // grow the table
    TsnLitE2 *old = tsn2_lith.e; uint32_t om = tsn2_lith.mask;
    tsn2_lith.mask = om * 2 + 1; tsn2_lith.e = (TsnLitE2 *)calloc(tsn2_lith.mask + 1, sizeof(TsnLitE2));
    if (!tsn2_lith.e) tsn2_oom();
    tsn2_lith.n = 0;
    for (uint32_t j = 0; j <= om; j++) if (old[j].h) { TsnLitE2 *e = tsn2_lit_find(old[j].h, true); *e = old[j]; }
    free(old);
    return tsn2_lit_find(h, true);
  }
  tsn2_lith.n++;
  i = (uint32_t)(((uintptr_t)h >> 4) * 0x9E3779B1u) & tsn2_lith.mask;
  for (;; i = (i + 1) & tsn2_lith.mask) if (!tsn2_lith.e[i].h) { tsn2_lith.e[i].h = (TsnHC2 *)h; return &tsn2_lith.e[i]; }
}
// a site cache of tsn2_new_obj holds literal class *var (filled once): a growth of that class updates it too (it does not
// make the class eligible to grow: only the generated code's shape variables do, tsn2_lit_reg)
TSN2_FN void tsn2_lit_track(TsnHC2 **var) {
  if (tsn2_lith.nvars == tsn2_lith.varcap) {
    tsn2_lith.varcap = tsn2_lith.varcap ? tsn2_lith.varcap * 2 : 64;
    tsn2_lith.vars = (TsnHC2 ***)realloc(tsn2_lith.vars, sizeof(TsnHC2 **) * tsn2_lith.varcap);
    if (!tsn2_lith.vars) tsn2_oom();
  }
  tsn2_lith.vars[tsn2_lith.nvars++] = var;
}
// a class variable of the generated code holds literal class *var (the shape's class, made on first use)
TSN2_FN void tsn2_lit_reg(TsnHC2 **var) {
  TsnLitE2 *e = tsn2_lit_find(*var, true);
  e->reg = 1;
  (*var)->order |= 64;   // bit 64: class is registered for literal slack growth
  tsn2_lit_track(var);   // (each variable once: its maker runs while it is NULL)
}
// an object of class h (nkeys == cap) is about to enter the overflow layout
TSN2_FN __attribute__((noinline)) void tsn2_lit_grow(TsnHC2 *h) {
  h->order &= (uint8_t)~64;
  TsnLitE2 *e = tsn2_lit_find(h, false);
  if (!e || !e->reg || e->grown) return;
  uint32_t n = h->nkeys, cap = n + TSN2_LIT_SLACK;
  if (cap > 32) cap = 32;
  if (cap <= h->cap || h->attr || h->oflags || h->kind != TSN2_K_PLAIN || (h->proto && h->proto != tsn2_object_proto) || h->rare) return;
  TsnHC2 *orig = e->orig ? e->orig : h;
  TsnHC2 *g = tsn2_hc_lit(tsn2_hc_root(cap), (int)n, h->keys);
  if (g->nkeys != n || g->cap != cap) return;
  e = tsn2_lit_find(h, true);   // (the table may have moved)
  e->grown = g;
  TsnLitE2 *ge = tsn2_lit_find(g, true);
  ge->reg = 1; if (!ge->orig) ge->orig = orig;
  g->order |= 64;
  tsn2_lith.ngrown++;
  for (uint32_t i = 0; i < tsn2_lith.nvars; i++) if (*tsn2_lith.vars[i] == h) *tsn2_lith.vars[i] = g;
}
// the class a literal site should use now (tsn2_new_obj's site caches: h was cached before a growth)
TSN2_FN __attribute__((noinline)) TsnHC2 *tsn2_lit_now(TsnHC2 *h) {
  for (int i = 0; i < 32; i++) { TsnLitE2 *e = tsn2_lit_find(h, false); if (!e || !e->grown) break; h = e->grown; }
  return h;
}
// the class literal class h grew from (h itself when it did not): for objects whose size is fixed (on the C stack)
TSN2_FN TsnHC2 *tsn2_lit_orig(TsnHC2 *h) { TsnLitE2 *e = tsn2_lit_find(h, false); return e && e->orig ? e->orig : h; }
// add a key that the object ov does not have (CreateDataProperty of a new key; attributes a). May collect.
TSN2_FN void tsn2_throw_noext(TsnStr2 *k, bool define);
TSN2_FN bool tsn2_is_global(TsnObj2 *o);   // tsn2_gwatch.h
TSN2_VAR uint64_t tsn2_proto_epoch;
#include "tsn2_dict.h"     // dictionary-mode objects
// add a key into the overflow array when the target hidden class c (c->nkeys > c->cap) is already known from a cache
// (tsn2_setc_hit / tsn2p_set_elem_kc: skips the transition lookup and NOEXT / PROTO / DICT checks). May collect.
TSN2_FN __attribute__((noinline)) void tsn2_obj_add_ovf(TsnV ov, TsnHC2 *c, TsnV v) {
  TsnObj2 *o = tsn2_o(ov);
  TsnHC2 *h = o->hc;
  uint32_t cap = c->cap, novf = c->nkeys - (cap - 1);
  TsnV *ovf;
  if (h->nkeys <= h->cap) {
    if (__builtin_expect((h->order & 64) != 0, 0)) tsn2_lit_grow(h);
    ovf = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * 8);
    o = tsn2_o(ov);
    if (c->oflags & TSN2_HC_PROTO) tsn2_gc_pin(ovf);
    ovf[0] = o->s[cap - 1];
    o->s[cap - 1] = (TsnV)(uintptr_t)ovf; tsn2_wb(&o->s[cap - 1]);
  } else {
    ovf = (TsnV *)(uintptr_t)o->s[cap - 1];
    uint32_t used = novf - 1, have = TSN2_HDR(ovf)->words;
    if (__builtin_expect(used >= have, 0)) {
      TsnV *n = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * have * 2);
      o = tsn2_o(ov);
      if (c->oflags & TSN2_HC_PROTO) tsn2_gc_pin(n);
      ovf = (TsnV *)(uintptr_t)o->s[cap - 1];
      memcpy(n, ovf, sizeof(TsnV) * used);
      ovf = n;
      o->s[cap - 1] = (TsnV)(uintptr_t)ovf; tsn2_wb(&o->s[cap - 1]);
    }
  }
  ovf[novf - 1] = v; tsn2_wb(&ovf[novf - 1]);
  o->hc = c;
}
TSN2_FN void tsn2_obj_addkey_a(TsnV ov, TsnStr2 *k, TsnV v, uint8_t a) {
  TSN2_ACCN(6);
  TsnObj2 *o = tsn2_o(ov);
  if (o->hc->oflags & (TSN2_HC_NOEXT | TSN2_HC_PROTO) && !tsn2_key_private(k)) {
    if (o->hc->oflags & TSN2_HC_NOEXT) { tsn2_throw_noext(k, false); return; }
    TSN2_SEAL_CHK(o, k, "add");
    tsn2_proto_epoch++;
  }
#if defined(TSN2_DICT_STRESS) && TSN2_DICT_STRESS > 1   // (testing: a plain object goes to dictionary mode when it gets a third key)
  if (o->hc->nkeys >= 2 && tsn2_dict_can(o)) { tsn2_dict_make(ov); o = tsn2_o(ov); }
#endif
  if (__builtin_expect(o->hc->oflags & TSN2_HC_DICT, 0)) { tsn2_dict_add(ov, k, v, a); return; }
  TsnHC2 *h = o->hc, *c = tsn2_hc_add_a(h, k, a);
  uint32_t i = h->nkeys;
  if (c->nkeys <= c->cap) { o->s[i] = v; tsn2_wb(&o->s[i]); o->hc = c; return; }
  if (c->cap == 0) { fputs("tsn: object with no inline slot cannot grow\n", stderr); exit(134); }
  tsn2_obj_add_ovf(ov, c, v);
}
TSN2_FN void tsn2_obj_addkey(TsnV ov, TsnStr2 *k, TsnV v) { tsn2_obj_addkey_a(ov, k, v, 0); }
// the same on an object pointer (v2lib runtime code)
#define tsn2_obj_addkey_ap(o, k, v, a) tsn2_obj_addkey_a(tsn2_ov((TsnObj2 *)(o)), k, v, a)
#define tsn2_obj_addkey_p(o, k, v) tsn2_obj_addkey_a(tsn2_ov((TsnObj2 *)(o)), k, v, 0)
#define tsn2_arr_setlen_p(a, n) tsn2_arr_setlen(tsn2_ov((TsnObj2 *)(a)), n)
#define tsn2_def_own_p(o, k, v, a) tsn2_def_own(tsn2_ov((TsnObj2 *)(o)), k, v, a)

#include "tsn2_arr.h"   // element storage: the only code that touches TsnArr2.el

// ---- [[Get]] / [[Set]] with a per-site inline cache ----
typedef struct TsnIC2 { TsnHC2 *hc; uint32_t i, off; } TsnIC2;   // off: where in the object key position i is (0: in the overflow array)
static inline void tsn2_ic_fill(TsnIC2 *ic, TsnHC2 *h, uint32_t i) { if (__builtin_expect(h->oflags & TSN2_HC_DICT, 0)) return; ic->hc = h; ic->i = i; ic->off = h->nkeys <= h->cap || i < h->cap - 1 ? (uint32_t)(offsetof(TsnObj2, s) + sizeof(TsnV) * i) : 0; }
TSN2_FN __attribute__((noinline)) TsnV *tsn2_slot_ovf(TsnObj2 *o, uint32_t i) { return tsn2_slot(o, i); }
// A store site whose objects gain the key there (`dataset.typed = true` on `{ value }`; REPORT-v2mega round 3): the site's
// cache holds the class c the key leads to, tagged (bit 0: no object's class is equal to it, every fast path misses), and the
// prototype epoch in i / off (no setter or read-only key on the chain since). An object of c's parent class (c adds the
// site's key to it; the global set cache's rules, tsn2_setcache.h: plain, not a dictionary, inline) gets the key in its
// next inline slot without the global cache's lookup. A site whose cache holds a store's class keeps it (an add does not
// replace it: a site that both stores and adds would otherwise trade its fast path for this one). -DTSN2_SET_ADDIC=0: none.
#ifndef TSN2_SET_ADDIC
#define TSN2_SET_ADDIC 1
#endif
static inline void tsn2_ic_add_fill(TsnIC2 *ic, const TsnHC2 *h, TsnHC2 *c) {
  if (h->kind != TSN2_K_PLAIN || (h->oflags & (TSN2_HC_SEALMASK | TSN2_HC_NOEXT | TSN2_HC_PROTO | TSN2_HC_DICT)) || (c->oflags & TSN2_HC_DICT) || c->parent != h || c->nkeys > c->cap) return;
  ic->hc = (TsnHC2 *)((uintptr_t)c | 1); ic->i = (uint32_t)tsn2_proto_epoch; ic->off = (uint32_t)(tsn2_proto_epoch >> 32);
}
// the slot of an object of the cache's class
static inline TsnV *tsn2_ic_slot(TsnObj2 *o, const TsnIC2 *ic) { return __builtin_expect(ic->off != 0, 1) ? (TsnV *)(void *)((char *)o + ic->off) : tsn2_slot_ovf(o, ic->i); }

// runtime errors are thrown as Error objects through the pending-exception flag (tsn2_exc.h): callers return at once
TSN2_FN void tsn2_raise(int kind, const char *msg);
TSN2_FN void tsn2_not_callable(TsnV f, const char *suffix);
TSN2_FN void tsn2_bad_cb(TsnV f);
TSN2_FN void tsn2_raise_callee(const char *what, const char *suffix);
// a TypeError where the caller does not return at once: ends the program (the uncaught report of the runtime library)
TSN2_FN void tsn2_throw_type(const char *fmt, const char *a) {
  tsn2_flush();
  fprintf(stderr, "TypeError: "); fprintf(stderr, fmt, a); fputc('\n', stderr);
  exit(1);
}
// a TypeError thrown through the pending-exception flag (tsn2_exc.h): the caller returns at once
#ifndef TSN2_MULTI
// Keep the 512-byte buffer off the normal path. Multi-unit builds use C99 inline linkage.
__attribute__((noinline))
#endif
TSN2_FN void tsn2_throw_type_r(const char *fmt, const char *a) {
  char m[512]; snprintf(m, sizeof m, fmt, a);
  tsn2_raise(1, m);
}
TSN2_FN TsnStr2 *tsn2_sym_text(TsnStr2 *k);   // tsn2_sym.h
TSN2_FN TSN2_RCOLD char *tsn2_key_text(TsnStr2 *k) {
  return tsn2_str_cstr(tsn2_key_symbol(k) ? tsn2_sym_text(k) : k);
}
TSN2_FN TSN2_RCOLD void tsn2_key_error(TsnStr2 *k, const char *message) {
  char *key = tsn2_key_text(k);
  tsn2_throw_type_r(message, key);
  free(key);
}
TSN2_FN void tsn2_throw_type2(const char *fmt, const char *a, const char *b) {
  size_t n = strlen(fmt) + strlen(a) + strlen(b) + 1; char *m = (char *)malloc(n);
  snprintf(m, n, fmt, a, b); tsn2_raise(1, m); free(m);
}
// A numeric string starts with a digit, minus, NaN or Infinity. Leave
// non-flat and wide strings to the full check. No conversion on cache fill.
static inline bool tsn2_maybe_numkey(const TsnStr2 *k) {
  if (!k->len || tsn2_key_symbol(k)) return false;
  if (k->kind != TSN2_S1) return true;
  uint8_t c = k->b[0];
  return (c >= '0' && c <= '9') || c == '-' || c == 'N' || c == 'I';
}
// canonical array index ("0", "17"; not "01", "-1", "1.0"): its value, else -1
TSN2_FN int64_t tsn2_index_key(TsnStr2 *k0) {
  if (k0->len > 10 || tsn2_key_symbol(k0)) return -1;
  TsnStr2 *k = tsn2_flat(k0);
  if (!k->len || k->len > 10 || k->kind != TSN2_S1 || (k->len > 1 && k->b[0] == '0')) return -1;
  int64_t v = 0;
  for (uint32_t i = 0; i < k->len; i++) { if (k->b[i] < '0' || k->b[i] > '9') return -1; v = v * 10 + (k->b[i] - '0'); }
  return v < 4294967295LL ? v : -1;
}
TSN2_VAR TsnStr2 *tsn2_k_prototype; TSN2_VAR TsnStr2 *tsn2_k_constructor; TSN2_VAR TsnStr2 *tsn2_k_name; TSN2_VAR TsnStr2 *tsn2_k_length; TSN2_VAR TsnStr2 *tsn2_k_message; TSN2_VAR TsnStr2 *tsn2_k_stack; TSN2_VAR TsnStr2 *tsn2_k_cause; TSN2_VAR TsnStr2 *tsn2_k_arguments; TSN2_VAR TsnStr2 *tsn2_k_caller;  // interned at start
TSN2_VAR TsnObj2 *tsn2_string_proto; TSN2_VAR TsnObj2 *tsn2_number_proto; TSN2_VAR TsnObj2 *tsn2_boolean_proto;
TSN2_FN TsnV tsn2_sym_get(TsnV sym, TsnStr2 *k);   // tsn2_sym.h: [[Get]] on a symbol primitive
TSN2_VAR TsnObj2 *tsn2_bigint_proto;   // tsn2_lib2.h
TSN2_FN TsnV tsn2_str_at(TsnStr2 *s, int64_t i) { return tsn2_sv(tsn2_str_unit(tsn2_cua(s, (uint32_t)i))); }
TSN2_FN bool tsn2_kind_get(TsnObj2 *o, TsnStr2 *k, TsnV *out);  // tsn2_lib.h
TSN2_FN TsnV tsn2_call(TsnV f, TsnV this_, int argc, const TsnV *argv);
TSN2_FN void tsn2_fn_lazy(TsnV f);  // tsn2_class.h: an ordinary function's `prototype` object, made on first use (may collect)
// tsn2_proxy.h: the proxy internal methods
TSN2_FN TsnV tsn2_proxy_get(TsnObj2 *p, TsnStr2 *k, TsnV recv);
TSN2_FN void tsn2_proxy_set_strict(TsnObj2 *p, TsnStr2 *k, TsnV v, TsnV recv);
TSN2_FN bool tsn2_proxy_has(TsnObj2 *p, TsnStr2 *k);
TSN2_FN TsnV tsn2_proxy_call(TsnObj2 *p, TsnV this_, int argc, const TsnV *argv);
TSN2_FN TsnV tsn2_proxy_construct(TsnObj2 *p, int argc, const TsnV *argv, TsnV nt);
TSN2_FN TsnV tsn2_proxy_getproto(TsnObj2 *p);
TSN2_FN void tsn2_proxy_delete_strict(TsnObj2 *p, TsnStr2 *k);
typedef enum { TSN2_KEYS_STRINGS, TSN2_KEYS_ALL, TSN2_KEYS_REFLECT } TsnOwnKeys2;
// the proxy internal methods as the rest of the runtime reaches them: set by tsn2_proxy_grp (tsn2_proxy.h), which the
// program's main calls only when it may make a proxy (src/emit_c.rs group_inits), so no proxy exists while they are unset
typedef struct {
  TsnV (*get)(TsnObj2 *p, TsnStr2 *k, TsnV recv);
  bool (*set)(TsnObj2 *p, TsnStr2 *k, TsnV v, TsnV recv);
  void (*set_strict)(TsnObj2 *p, TsnStr2 *k, TsnV v, TsnV recv);
  bool (*has)(TsnObj2 *p, TsnStr2 *k);
  TsnV (*call)(TsnObj2 *p, TsnV this_, int argc, const TsnV *argv);
  TsnV (*construct)(TsnObj2 *p, int argc, const TsnV *argv, TsnV nt);
  TsnV (*getproto)(TsnObj2 *p);
  bool (*del)(TsnObj2 *p, TsnStr2 *k);
  void (*delete_strict)(TsnObj2 *p, TsnStr2 *k);
  TsnV (*own_keys_x)(TsnObj2 *p, TsnOwnKeys2 mode);
  int (*own_prop_enum)(TsnObj2 *p, TsnStr2 *k);
  TsnV (*enum_own)(TsnV v, int kind);
  bool (*isext)(TsnObj2 *p);
  bool (*setproto)(TsnObj2 *p, TsnV proto);
  bool (*prevent_ext)(TsnObj2 *p);
  TsnV (*test_integ)(TsnV o, int level);
  TsnV (*integ_target)(TsnV v, bool test);
} TsnPxHooks2;
TSN2_VAR TsnPxHooks2 tsn2_pxh;
TSN2_FN bool tsn2_iscallable(TsnV v);
// one [[GetPrototypeOf]] step for chain walks that must see proxies (instanceof)
TSN2_FN TsnObj2 *tsn2_proto_step(TsnObj2 *q) {
  if (q->hc->kind != TSN2_K_PROXY) return q->hc->proto;
  TsnV r = tsn2_pxh.getproto(q);
  return r == TSN2_NULL ? NULL : tsn2_o(r);
}
static inline TsnAcc2 *tsn2_acc(TsnV slot) { return (TsnAcc2 *)tsn2_o(slot); }
// An object literal the solve passed to read-only parameters without escaping it (src/predict.rs ro_params / ro_mark:
// the functions only read its own data properties, so it was not taken as escaped). Under TSN2_VERIFY it is marked in its
// block header's aux, and an accessor running with it as the receiver (a getter or setter could keep it) stops the program.
// Nothing in an ordinary build. (aux is the origin census's in TSN2_ORG builds: no mark there.)
#if defined(TSN2_VERIFY) && !defined(TSN2_ORG)
#define TSN2V_RO_BIT 0x4000
static inline TsnV tsn2v_ro_mark(TsnV o) { if (tsn2_isobj(o)) TSN2_HDR(tsn2_o(o))->aux |= TSN2V_RO_BIT; return TSN2_UNDEF; }
TSN2_FN __attribute__((cold, noinline)) void tsn2v_ro_stop(void) {
  fprintf(stderr, "tsn2 VERIFY: an accessor ran on an object literal the compiler took as only read by its parameters "
                  "(src/predict.rs ro_params): the build relies on it; TSN_V2_OPT=-roparam builds without it\n");
  abort();
}
#define TSN2V_RO_CHK(recv) do { if (tsn2_isobj(recv) && (TSN2_HDR(tsn2_o(recv))->aux & TSN2V_RO_BIT)) tsn2v_ro_stop(); } while (0)
#else
#define tsn2v_ro_mark(o) TSN2_UNDEF
#define TSN2V_RO_CHK(recv) ((void)0)
#endif
// accessors run JS: they may collect
TSN2_FN TsnV tsn2_acc_get(TsnV slot, TsnV recv) { TSN2V_RO_CHK(recv); TsnAcc2 *a = tsn2_acc(slot); return a->get == TSN2_UNDEF ? TSN2_UNDEF : tsn2_call(a->get, recv, 0, NULL); }
TSN2_FN void tsn2_throw_getter_only(TsnStr2 *k, TsnV recv);
TSN2_FN void tsn2_acc_set(TsnV slot, TsnV recv, TsnStr2 *k, TsnV v) {
  TSN2V_RO_CHK(recv);
  TsnAcc2 *a = tsn2_acc(slot);
  if (a->set == TSN2_UNDEF) { tsn2_throw_getter_only(k, recv); return; }   // tsn2_class.h
  tsn2_call(a->set, recv, 1, &v);
}
#include "tsn2_modns.h"   // module namespace objects: the slow paths below dispatch on TSN2_K_MODNS first
// [[Get]] on the prototype chain from q, with the original receiver (getters see it as this). May collect.
TSN2_FN TsnV tsn2_get_proto(TsnObj2 *q, TsnStr2 *k, TsnV recv) {
  for (; q; q = q->hc->proto) {
    if (q->hc->kind == TSN2_K_PROXY) return tsn2_pxh.get(q, k, recv);
    if (q->hc->kind == TSN2_K_BYTES) { TsnV r; int64_t i = tsn2_bytes_key(q, k); if (i >= 0 && tsn2_bytes_get(q, i, &r)) return r; }
    if (q->hc->kind == TSN2_K_FUNC && k == tsn2_k_prototype) { TsnV qv = tsn2_ov(q); tsn2_fn_lazy(qv); q = tsn2_o(qv); }
    if (q->hc->kind == TSN2_K_ARRAY) {   // an array as a prototype: its elements and length are inherited
      TsnArr2 *a = (TsnArr2 *)q;
      if (k == tsn2_k_length) return tsn2_num(a->len);
      if (a->len) { int64_t i = tsn2_index_key(k); if (i >= 0 && i < a->len && tsn2_arr_get(a, i) != TSN2_HOLE) return tsn2_arr_get(a, i); }
    }
    int j = tsn2_hc_find(q->hc, k);
    if (j >= 0) {
      TsnV v = *tsn2_slot(q, (uint32_t)j);
      return tsn2_hc_attr(q->hc, (uint32_t)j) & TSN2_A_ACC ? tsn2_acc_get(v, recv) : v;
    }
  }
  return TSN2_UNDEF;
}
// [[Get]] along a prototype chain starting at q with q itself as the receiver
TSN2_FN TsnV tsn2_get_from(TsnObj2 *q, TsnStr2 *k) { return q ? tsn2_get_proto(q, k, tsn2_ov(q)) : TSN2_UNDEF; }
#include "tsn2_getcache.h"
TSN2_FN TsnV tsn2_get_uncached(TsnV o, TsnStr2 *k, TsnIC2 *ic);
TSN2_FN TsnV tsn2_get_slow(TsnV o, TsnStr2 *k, TsnIC2 *ic) {
  TSN2_ACCN(9);
  if (tsn2_isobj(o) && (tsn2_o(o)->hc->oflags & TSN2_HC_DICT)) return tsn2_dict_get(o, k);
  TsnGetE2 *e = tsn2_getc_find(o, k);
  if (!e) return tsn2_get_uncached(o, k, ic);
  if (e->what == TSN2_GC_OWN) tsn2_ic_fill(ic, (TsnHC2 *)e->h, e->j);
  return tsn2_getc_val(e, o);
}
TSN2_FN TsnV tsn2_get_uncached(TsnV o, TsnStr2 *k, TsnIC2 *ic) {
  TSN2_ACCN(4);
  if (tsn2_isobj(o)) {
    TsnObj2 *p = tsn2_o(o);
    if (p->hc->kind == TSN2_K_MODNS) return tsn2_modns_get(o, k);
    if (p->hc->kind == TSN2_K_PROXY) return tsn2_pxh.get(p, k, o);
    if (p->hc->kind == TSN2_K_BYTES) { TsnV r; int64_t i = tsn2_bytes_key(p, k); if (i >= 0 && tsn2_bytes_get(p, i, &r)) return r; }
    if (p->hc->kind == TSN2_K_ARRAY) {
      TsnArr2 *a = (TsnArr2 *)p;
      int64_t i = tsn2_index_key(k);
      if (i >= 0) return i < a->len && tsn2_arr_get(a, i) != TSN2_HOLE ? tsn2_arr_get(a, i) : tsn2_get_proto(p->hc->proto, k, o);
      if (k == tsn2_k_length) return tsn2_num(a->len);
    } else if (p->hc->kind == TSN2_K_FUNC && k == tsn2_k_prototype) { tsn2_fn_lazy(o); p = tsn2_o(o); }
    int i = tsn2_hc_find(p->hc, k);
    if (i >= 0) {
      TsnV v = *tsn2_slot(p, (uint32_t)i);
      if (tsn2_hc_attr(p->hc, (uint32_t)i) & TSN2_A_ACC) return tsn2_acc_get(v, o);
      tsn2_ic_fill(ic, p->hc, (uint32_t)i);
      return v;
    }
    if (p->hc->kind >= TSN2_K_MAP) { TsnV r; if (tsn2_kind_get(p, k, &r)) return r; }  // internal-slot getters (Map/Set size, Error stack)
    // a function's own `name` (SetFunctionName at creation; an own key of that name, e.g. a static method, wins)
    if (p->hc->kind == TSN2_K_FUNC && k == tsn2_k_name) { const char *nm = ((TsnFn2 *)p)->name; return tsn2_sv(tsn2_str_utf8(nm ? nm : "", nm ? strlen(nm) : 0)); }
    if (p->hc->kind == TSN2_K_FUNC && k == tsn2_k_length) return tsn2_num(((TsnFn2 *)p)->flags >> 16);   // tsn2_fnlen.h
    if ((k == tsn2_k_arguments || k == tsn2_k_caller) && p->hc->kind == TSN2_K_FUNC && (((TsnFn2 *)p)->flags & TSN2_FN_SLOPPY)) return TSN2_NULL;   // tsn2_ownkeys.h
    return tsn2_get_proto(p->hc->proto, k, o);
  }
  if (tsn2_isstr(o)) {
    TsnStr2 *s = tsn2_s(o);
    if (k == tsn2_k_length) return tsn2_num(s->len);
    int64_t i = tsn2_index_key(k);
    if (i >= 0 && i < s->len) return tsn2_str_at(s, i);
    return tsn2_get_proto(tsn2_string_proto, k, o);
  }
  if (tsn2_isnum(o)) return tsn2_get_proto(tsn2_number_proto, k, o);
  if (tsn2_isbig(o)) return tsn2_get_proto(tsn2_bigint_proto, k, o);
  if (tsn2_issym(o)) return tsn2_sym_get(o, k);
  if (o == TSN2_TRUE || o == TSN2_FALSE) return tsn2_get_proto(tsn2_boolean_proto, k, o);
  if (o == TSN2_UNDEF || o == TSN2_NULL) {
    char *ks = tsn2_str_cstr(k);
    tsn2_throw_type2("Cannot read properties of %s (reading '%s')", o == TSN2_UNDEF ? "undefined" : "null", ks);
    free(ks);
  }
  return TSN2_UNDEF;
}
static inline TsnV tsn2_get(TsnV o, TsnStr2 *k, TsnIC2 *ic) {
  if (tsn2_isobj(o) && tsn2_o(o)->hc == ic->hc) return *tsn2_ic_slot(tsn2_o(o), ic);
  return tsn2_get_slow(o, k, ic);
}
// [[Get]] by the runtime itself: the program's cache
TSN2_FN TsnV tsn2_getk(TsnV o, TsnStr2 *k) {
  TSN2_ACCN(0);
  if (tsn2_isobj(o) && (tsn2_o(o)->hc->oflags & TSN2_HC_DICT)) return tsn2_dict_get(o, k);
  TsnGetE2 *e = tsn2_getc_find(o, k);
  if (__builtin_expect(e != NULL, 1)) return tsn2_getc_val(e, o);
  TsnIC2 ic = {0};
  return tsn2_get_uncached(o, k, &ic);
}
// tsn2_integ.h: integrity levels
TSN2_FN void tsn2_throw_ro_o(TsnStr2 *k, TsnObj2 *o);
TSN2_FN int tsn2_arr_elem_set_fails(TsnArr2 *a, uint32_t i);
TSN2_FN int tsn2_arr_len_set_fails(TsnArr2 *a, uint32_t n, uint32_t *at);
TSN2_FN bool tsn2_arr_fail(int what, uint32_t i);
static inline bool tsn2_arr_wcheck(TsnArr2 *a, char op, uint32_t x, uint32_t y, uint32_t argc);
TSN2_FN TsnHC2 *tsn2_hc_relayed(TsnHC2 *old, const uint8_t *attrs);
TSN2_FN TsnHC2 *tsn2_hc_flagged(TsnHC2 *h, uint32_t f);
TSN2_FN void tsn2_throw_nodelete(TsnStr2 *k, TsnObj2 *o);
TSN2_FN void tsn2_throw_ro(TsnStr2 *k) { tsn2_throw_type_r("Cannot assign to read only property '%s' of object", tsn2_str_cstr(k)); }
TSN2_FN void tsn2_prim_set(TsnV o, TsnStr2 *k, TsnV v);
#include "tsn2_kind.h"
#include "tsn2_setcache.h"
TSN2_FN void tsn2_set_slow(TsnV o, TsnStr2 *k, TsnV v, TsnIC2 *ic) {
  TSN2_ACCN(5);
  if (!tsn2_isobj(o)) {
    if (tsn2_nullish(o)) { char *ks = tsn2_str_cstr(k); tsn2_throw_type2("Cannot set properties of %s (setting '%s')", o == TSN2_UNDEF ? "undefined" : "null", ks); free(ks); return; }
    tsn2_prim_set(o, k, v); return;   // tsn2_primw.h
  }
  TsnObj2 *p = tsn2_o(o);
#if TSN2_SET_ADDIC
  if ((uintptr_t)ic->hc & 1) {   // (tsn2_ic_add_fill)
    TsnHC2 *c = (TsnHC2 *)((uintptr_t)ic->hc - 1), *h = p->hc;
    if (c->parent == h && ((uint64_t)ic->off << 32 | ic->i) == tsn2_proto_epoch && !(h->oflags & (TSN2_HC_SEALMASK | TSN2_HC_NOEXT | TSN2_HC_PROTO | TSN2_HC_DICT))) { TSN2_ACCN(5); TsnV *s = &p->s[h->nkeys]; *s = v; if (tsn2_isheapv(v)) tsn2_wb(s); p->hc = c; return; }
  }
#endif
  // (a sealed built-in: asked here for a key it has, by tsn2_obj_addkey_a for a new one; never cached)
  bool sealed = TSN2_SEALED(p);
  if (p->hc->oflags & TSN2_HC_DICT) {   // an own writable data property of a dictionary: a store (else the general way below)
    int j = tsn2_dict_find(p->hc, k);
    if (!sealed && j >= 0 && !tsn2_hc_attr(p->hc, (uint32_t)j)) { TsnV *s = tsn2_dict_slot(p, p->hc->cap, (uint32_t)j); *s = v; tsn2_wb(s); return; }
  } else if (!sealed && tsn2_setc_hit(o, k, v, ic)) return;
  if (p->hc->kind == TSN2_K_MODNS) { tsn2_modns_set(o, k); return; }
  if (p->hc->kind == TSN2_K_PROXY) { tsn2_pxh.set_strict(p, k, v, o); return; }
  if (p->hc->kind == TSN2_K_BYTES) { int64_t i = tsn2_bytes_key(p, k); if (i >= 0 && tsn2_bytes_set(o, i, v)) return; }
  if (p->hc->kind == TSN2_K_ARRAY) {
    int64_t i = tsn2_index_key(k);
    if (i >= 0) {
      if (p->hc->oflags & TSN2_HC_INTEG) { int r = tsn2_arr_elem_set_fails((TsnArr2 *)p, (uint32_t)i); if (r) { tsn2_arr_fail(r, (uint32_t)i); return; } }
      if (i >= ((TsnArr2 *)p)->len) { tsn2_arr_setlen(o, (uint32_t)i + 1); }
      TsnArr2 *a = (TsnArr2 *)tsn2_o(o);
      tsn2_arr_put(a, i, v);
      return;
    }
    if (k == tsn2_k_length) {
      uint32_t n = (uint32_t)tsn2_tonum(v), at = 0;
      if (p->hc->oflags & TSN2_HC_INTEG) { int r = tsn2_arr_len_set_fails((TsnArr2 *)p, n, &at); if (r) { tsn2_arr_fail(r, at); return; } }
      tsn2_arr_setlen(o, n);
      return;
    }
  } else if (p->hc->kind == TSN2_K_FUNC && k == tsn2_k_prototype) { tsn2_fn_lazy(o); p = tsn2_o(o); }
  else if (p->hc->kind == TSN2_K_FUNC && (k == tsn2_k_name || k == tsn2_k_length) && tsn2_hc_find(p->hc, k) < 0) { tsn2_throw_ro_o(k, p); return; }   // read-only (tsn2_fnlen.h)
  int i = tsn2_hc_find(p->hc, k);
  if (i >= 0) {
    uint8_t at = tsn2_hc_attr(p->hc, (uint32_t)i);
    if (at & TSN2_A_ACC) { tsn2_acc_set(*tsn2_slot(p, (uint32_t)i), o, k, v); return; }
    if (at & TSN2_A_RO) { if ((at & TSN2_A_WATCH) && tsn2_samevaluezero(*tsn2_slot(p, (uint32_t)i), v)) return; tsn2_throw_ro_o(k, p); return; }   // (a pinned property written with what it holds: no change, goog.exportProperty)
    if (sealed) { if (tsn2_sealon) tsn2_seal_write(p, k, "set"); TsnV *s = tsn2_slot(p, (uint32_t)i); *s = v; tsn2_wb(s); return; }
    if (__builtin_expect(tsn2_kind_slot(p->hc, (uint32_t)i), 0)) {   // (no cache: every store of a kinded slot tests, tsn2_kind.h)
      tsn2_setc_put(p->hc, k, NULL, (uint32_t)i);   // (tsn2_setc_hit tests the kind again)
      tsn2_kind_w(p, (uint32_t)i, v);
      TsnV *s = tsn2_slot(p, (uint32_t)i);
      *s = v; tsn2_wb(s);
      return;
    }
    tsn2_ic_fill(ic, p->hc, (uint32_t)i);
    TsnV *s = tsn2_slot(p, (uint32_t)i);
    *s = v; if (tsn2_isheapv(v)) tsn2_wb(s);
    tsn2_setc_put(p->hc, k, NULL, (uint32_t)i);
    return;
  }
  // inherited setters and read-only properties (OrdinarySet)
  TsnHC2 *h = p->hc;
  bool fixed = !(h->oflags & (TSN2_HC_NOEXT | TSN2_HC_PROTO)) && !tsn2_key_private(k);   // (tsn2_setcache.h)
  for (TsnObj2 *q = p->hc->proto; q; q = q->hc->proto) {
    fixed &= (q->hc->oflags & TSN2_HC_PROTO) != 0;
    if (q->hc->kind == TSN2_K_PROXY) { tsn2_pxh.set_strict(q, k, v, o); return; }
    if (q->hc->kind == TSN2_K_BYTES) {
      // Match Node 24: an invalid numeric index still converts the value
      // even with a distinct receiver. Valid elements allow shadowing.
      int index = tsn2_bytes_has(q, k);
      if (index == 0) { tsn2_bytes_set(tsn2_ov(q), INT64_MAX, v); return; }
      if (index == 1) { fixed = false; break; }
    }
    if (q->hc->kind == TSN2_K_FUNC && k == tsn2_k_prototype) { TsnV qv = tsn2_ov(q); tsn2_fn_lazy(qv); q = tsn2_o(qv); }
    int j = tsn2_hc_find(q->hc, k);
    if (j < 0) continue;
    uint8_t at = tsn2_hc_attr(q->hc, (uint32_t)j);
    if (at & TSN2_A_ACC) { tsn2_acc_set(*tsn2_slot(q, (uint32_t)j), o, k, v); return; }
    // (a pinned built-in's property, tsn2_gwatch.h: read-only for its own object only)
    if ((at & TSN2_A_RO) && (!(at & TSN2_A_WATCH) || tsn2_is_global(q))) { tsn2_throw_ro_o(k, tsn2_o(o)); return; }
    fixed = false;   // (the prototypes further up were not looked at)
    break;
  }
  tsn2_obj_addkey(o, k, v);
  if (fixed) {
    TsnHC2 *c = tsn2_o(o)->hc;
    tsn2_setc_put(h, k, c, 0);
#if TSN2_SET_ADDIC
    if (!ic->hc || ((uintptr_t)ic->hc & 1)) tsn2_ic_add_fill(ic, h, c);
#endif
  }
}
// [[Set]] of a value that is not a heap pointer (number, boolean, undefined, null, interned string): no barrier
TSN2_FN __attribute__((noinline)) void tsn2_set_add(TsnV o, TsnStr2 *k, TsnV v, TsnIC2 *ic) {
#if TSN2_SET_ADDIC
  TsnHC2 *ih = ic->hc;
  if (((uintptr_t)ih & 1) && __builtin_expect(tsn2_isobj(o), 1)) {
    TsnObj2 *p = tsn2_o(o); TsnHC2 *c = (TsnHC2 *)((uintptr_t)ih - 1);
    if (__builtin_expect(c->parent == p->hc && ((uint64_t)ic->off << 32 | ic->i) == tsn2_proto_epoch, 1)) {
      p->s[p->hc->nkeys] = v; p->hc = c; return;
    }
  }
#endif
  tsn2_set_slow(o, k, v, ic);
}
static inline void tsn2_set(TsnV o, TsnStr2 *k, TsnV v, TsnIC2 *ic) {
  if (tsn2_isobj(o) && tsn2_o(o)->hc == ic->hc) { *tsn2_ic_slot(tsn2_o(o), ic) = v; return; }
  tsn2_set_add(o, k, v, ic);
}
// [[Set]] of a value that is a number at every execution of the site (a boxed double): the site's inline cache may hold a
// slot of kind number of a kinded class (tsn2_kind.h: the kind stays true), which tsn2_set's never does
TSN2_FN __attribute__((noinline)) void tsn2_set_slow_n(TsnV o, TsnStr2 *k, TsnV v, TsnIC2 *ic) {
  if (tsn2_isobj(o)) {
    TsnObj2 *p = tsn2_o(o); TsnHC2 *h = p->hc;
    if (h->kind == TSN2_K_PLAIN && tsn2_hc_kinded(h)) {
      int i = tsn2_hc_find(h, k);
      if (i >= 0 && h->rare->kinds[i] == TSN2_SK_NUM && !(tsn2_hc_attr(h, (uint32_t)i) & (TSN2_A_ACC | TSN2_A_RO))) {
        TSN2_ACCN(5);
        tsn2_ic_fill(ic, h, (uint32_t)i);
        *tsn2_slot(p, (uint32_t)i) = v;
        return;
      }
    }
  }
  tsn2_set_slow(o, k, v, ic);
}
static inline void tsn2_setn(TsnV o, TsnStr2 *k, TsnV v, TsnIC2 *ic) {
  if (tsn2_isobj(o) && tsn2_o(o)->hc == ic->hc) { *tsn2_ic_slot(tsn2_o(o), ic) = v; return; }
  tsn2_set_slow_n(o, k, v, ic);
}
// [[Set]] of any value: the store is followed by the card barrier
TSN2_FN __attribute__((noinline)) void tsn2_set_wb_add(TsnV o, TsnStr2 *k, TsnV v, TsnIC2 *ic) {
#if TSN2_SET_ADDIC
  TsnHC2 *ih = ic->hc;
  if (((uintptr_t)ih & 1) && __builtin_expect(tsn2_isobj(o), 1)) {
    TsnObj2 *p = tsn2_o(o); TsnHC2 *c = (TsnHC2 *)((uintptr_t)ih - 1);
    if (__builtin_expect(c->parent == p->hc && ((uint64_t)ic->off << 32 | ic->i) == tsn2_proto_epoch, 1)) {
      TsnV *s = &p->s[p->hc->nkeys]; *s = v; if (tsn2_isheapv(v)) tsn2_wb(s); p->hc = c; return;
    }
  }
#endif
  tsn2_set_slow(o, k, v, ic);
}
static inline void tsn2_set_wb(TsnV o, TsnStr2 *k, TsnV v, TsnIC2 *ic) {
  if (tsn2_isobj(o) && tsn2_o(o)->hc == ic->hc) { TsnV *s = tsn2_ic_slot(tsn2_o(o), ic); *s = v; tsn2_wb(s); return; }
  tsn2_set_wb_add(o, k, v, ic);
}

// ---- closures and calls ----
// a cell holding v. May collect.
TSN2_FN TsnV *tsn2_cell(TsnV v) { TsnV *c = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV)); *c = v; return c; }
// a function object: [[Call]] entry, [[Construct]] entry (NULL: not a constructor), its instances' capacity hint, closing
// over the cells cells[0..n) (a rooted array: the caller's frame). May collect.
TSN2_FN TsnV tsn2_closure_c(TsnCode2 code, TsnCtor2 ctor, uint32_t inst_cap, const char *name, uint32_t n, TsnV *const *cells) {
  TsnFn2 *f = (TsnFn2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnFn2) + sizeof(TsnV) * n);
  f->hc = tsn2_hc_fnroot(); f->code = code; f->name = name; f->nenv = n;
  f->construct = ctor; f->flags = 0; f->inst_cap = inst_cap; f->inst_hc = NULL;
  for (uint32_t i = 0; i < n; i++) f->env[i] = (TsnV)(uintptr_t)cells[i];
  return tsn2_ov((TsnObj2 *)f);
}
static inline TsnV tsn2_fn_vmask(TsnV f, uint32_t m) { ((TsnFn2 *)tsn2_o(f))->vmask = m; return f; }   // env slots captured by value (src/mir_capval.rs)
TSN2_FN TsnV tsn2_closure(TsnCode2 code, const char *name, uint32_t n, TsnV *const *cells) { return tsn2_closure_c(code, NULL, 0, name, n, cells); }
// a native closure whose env holds the values vals[0..n) themselves (not cells): built-ins read self_->env[i] as a value
// (bound functions, Proxy.revocable's revoke). GC: a tracer must treat such an env as values (REPORT-v2lib "GC").
TSN2_FN TsnV tsn2_closure_cv(TsnCode2 code, TsnCtor2 ctor, const char *name, uint32_t n, const TsnV *vals) {
  TsnFn2 *f = (TsnFn2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnFn2) + sizeof(TsnV) * n);
  f->hc = tsn2_hc_fnroot(); f->code = code; f->name = name; f->nenv = n;
  f->construct = ctor; f->flags = TSN2_FN_VALENV; f->inst_cap = 0; f->inst_hc = NULL;
  for (uint32_t i = 0; i < n; i++) f->env[i] = vals[i];
  return tsn2_ov((TsnObj2 *)f);
}
TSN2_FN TsnV tsn2_closure_v(TsnCode2 code, const char *name, uint32_t n, const TsnV *vals) { return tsn2_closure_cv(code, NULL, name, n, vals); }
// a function object of generated code. w, TSN2_FNWORD(capacity hint, ln): ln has the length (tsn2_fnlen.h), bit 16: sloppy, bit 17: a
// generator, bit 25: an async function (hir_args.rs fn_word). An async / generator / async generator function's [[Prototype]]
// is %AsyncFunction.prototype% / %GeneratorFunction.prototype% / %AsyncGeneratorFunction.prototype% (tsn2_fnkind_hc). May collect.
TSN2_FN TsnHC2 *tsn2_fnkind_hc(uint32_t flags);   // tsn2_iter_lib.h
#define TSN2_FNWORD(cap, ln) ((uint32_t)((cap) > 64 ? 64 : (cap)) << 18 | (uint32_t)(ln))
TSN2_FN TsnV tsn2_closure_u(TsnCode2 code, TsnCtor2 ctor, uint32_t w, const char *name, uint32_t n, TsnV *const *cells) {
  TsnV f = tsn2_closure_c(code, ctor, w >> 18 & 127, name, n, cells);
  // bits 16-17 of w: 1 an ordinary function of sloppy code, 2 a generator, 3 an async generator (src/hir_args.rs fn_word)
  static const uint8_t kinds[4] = { 0, TSN2_FN_SLOPPY, TSN2_FN_GEN, TSN2_FN_GEN | TSN2_FN_AGEN };
  TsnFn2 *fn = (TsnFn2 *)tsn2_o(f);
  fn->flags = TSN2_FN_USER | kinds[w >> 16 & 3] | (w >> 25 & 1 ? TSN2_FN_ASYNC : 0) | w << 16;
  if (fn->flags & (TSN2_FN_GEN | TSN2_FN_ASYNC)) fn->hc = tsn2_fnkind_hc(fn->flags);
  return f;
}
// the function object of a function without captures, cached in *slot (a registered root)
TSN2_FN TsnV tsn2_funcobj(TsnFn2 **slot, TsnCode2 code, TsnCtor2 ctor, uint32_t w, const char *name) {
  if (!*slot) *slot = (TsnFn2 *)tsn2_o(tsn2_closure_u(code, ctor, w, name, 0, NULL));
  return tsn2_ov((TsnObj2 *)*slot);
}
static inline bool tsn2_isfn(TsnV v) {
  if (!tsn2_isobj(v)) return false;
  TsnHC2 *h = tsn2_o(v)->hc;
  return __builtin_expect(h == tsn2_fn_root, 1) || h->kind == TSN2_K_FUNC;
}
TSN2_FN void tsn2_not_fn(TsnV f) { char *s = tsn2_str_cstr(tsn2_s(tsn2_isobj(f) ? tsn2_cs("object") : tsn2_tostr(f))); tsn2_throw_type("%s is not a function", s); }
// tsn2_call's path for a value that is no function object (a Proxy, or not callable: TypeError) is out of line and cold: inlined, gcc
// gave the fast path a full frame (4 saved registers, 48 B of stack) before its tail jump; now it is a check and the jump (mitt calls
// every handler through here: tsn2_call was 11% of it; REPORT-v2v1 2.7)
TSN2_FN __attribute__((noinline, cold)) TsnV tsn2_call_nf(TsnV f, TsnV this_, int argc, const TsnV *argv) {
  if (tsn2_isobj(f) && tsn2_o(f)->hc->kind == TSN2_K_PROXY) return tsn2_pxh.call(tsn2_o(f), this_, argc, argv);
  tsn2_not_callable(f, " is not a function"); return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_call(TsnV f, TsnV this_, int argc, const TsnV *argv) {
  if (__builtin_expect(!tsn2_isfn(f), 0)) return tsn2_call_nf(f, this_, argc, argv);
  TsnFn2 *fn = (TsnFn2 *)tsn2_o(f);
  return fn->code(fn, this_, argc, argv);
}

// computed keys: an integer number on an array is an element; otherwise ToPropertyKey (symbols come later) and the generic path
static inline bool tsn2_isarr(TsnV v) {
  if (!tsn2_isobj(v)) return false;
  TsnHC2 *h = tsn2_o(v)->hc;
  return __builtin_expect(h == tsn2_arr_root, 1) || h->kind == TSN2_K_ARRAY;
}
// Has no key of class h the form of an array index ("0", "17")? Cached in h->order (16: none, 32: some; a class's keys are
// fixed) except for a dictionary, whose keys change.
TSN2_FN bool tsn2_hc_noindex(TsnHC2 *h) {
  if (h->order & 48) return (h->order & 16) != 0;
  bool some = false;
  for (uint32_t i = 0; !some && i < h->nkeys; i++) { const TsnStr2 *k = h->keys[i]; some = k->kind == TSN2_S1 && k->len && (uint8_t)(k->b[0] - '0') <= 9 && !tsn2_key_symbol(k); }
  if (!(h->oflags & TSN2_HC_DICT)) h->order |= some ? 32 : 16;
  return !some;
}
// An index that is no element of its array or string (a hole, an index past the end) is read from the prototypes. Does no
// object of the chain from q have an element or an index key (the usual case: the read gives undefined)? Without this the
// read made the index's key string and looked it up on every prototype (`new Array(n)` read before it is filled, `a[i]`
// with i running to a.length, `s[i]` past the end of a string).
TSN2_FN __attribute__((noinline)) bool tsn2_chain_noindex(TsnObj2 *q) {
  for (; q; q = q->hc->proto) {
    TsnHC2 *h = q->hc;
    if (h->kind == TSN2_K_ARRAY ? ((TsnArr2 *)q)->len != 0 : h->kind != TSN2_K_PLAIN && q != tsn2_string_proto) return false;
    if (!tsn2_hc_noindex(h)) return false;
  }
  return true;
}
// The same answer for the usual chain, an array's: Array.prototype (a plain object here) and Object.prototype, remembered by their classes
// (a class's keys are fixed, its prototype is part of it; a dictionary's keys are not: not remembered). A hole read is then
// three comparisons (mnemonist's FibonacciHeap reads a `new Array(size)` on every pop: 47 % of its time was the walk).
TSN2_VAR TsnObj2 *tsn2_noindex_p; TSN2_VAR TsnHC2 *tsn2_noindex_h1, *tsn2_noindex_h2;
TSN2_FN __attribute__((noinline)) bool tsn2_chain_noindex_fill(TsnObj2 *q) {
  if (!tsn2_chain_noindex(q)) return false;
  TsnObj2 *r = q ? q->hc->proto : NULL;
  if (r && q->hc->kind == TSN2_K_PLAIN && !r->hc->proto && !((q->hc->oflags | r->hc->oflags) & TSN2_HC_DICT)) { tsn2_noindex_p = q; tsn2_noindex_h1 = q->hc; tsn2_noindex_h2 = r->hc; }
  return true;
}
static inline __attribute__((always_inline)) bool tsn2_chain_noindex_c(TsnObj2 *q) {
  if (__builtin_expect(q == tsn2_noindex_p && q && q->hc == tsn2_noindex_h1 && q->hc->proto->hc == tsn2_noindex_h2, 1)) return true;
  return tsn2_chain_noindex_fill(q);
}
// Epoch-guarded String.prototype -> Object.prototype noindex check for past-the-end string element reads (REPORT-v2v1 2.10).
TSN2_VAR uint64_t tsn2_str_noindex_ep TSN2_I(= ~(uint64_t)0);
TSN2_FN __attribute__((noinline)) bool tsn2_str_chain_noindex_slow(void) {
  TsnObj2 *sp = tsn2_string_proto;
  if (!sp || !tsn2_chain_noindex(sp)) return false;
  bool cache = true;
  for (TsnObj2 *q = sp; q; q = q->hc->proto) {
    if (q->hc->kind != TSN2_K_PLAIN || !(q->hc->oflags & TSN2_HC_PROTO) || (q->hc->oflags & TSN2_HC_DICT)) { cache = false; break; }
  }
  if (cache) tsn2_str_noindex_ep = tsn2_proto_epoch;
  return true;
}
static inline bool tsn2_str_chain_noindex(void) {
  if (__builtin_expect(tsn2_str_noindex_ep == tsn2_proto_epoch, 1)) return true;
  return tsn2_str_chain_noindex_slow();
}
// The interned key of index i ("0", "17") through a small table: a number as the key of an object that is not an array
// (jsbn keeps a big number's digits in `this[i]`; a plain object as a table of ids) costs no number formatting and no
// interning (47 % of jsbn's time, REPORT-v2slow §2). The table is static data, which the collector scans: its strings
// stay (the intern table alone is weak). May collect.
typedef struct { TsnStr2 *k; uint64_t i1; } TsnIxKey2;   // i1: the index + 1 (0: empty)
TSN2_VAR TsnIxKey2 tsn2_ixkeys[1024];
TSN2_FN __attribute__((noinline)) TsnStr2 *tsn2_index_str_fill(uint32_t i0) {
  uint32_t i = i0;
  char b[12]; int n = 0; { char t[12]; do { t[n++] = (char)('0' + i % 10); i /= 10; } while (i); for (int j = 0; j < n; j++) b[j] = t[n - 1 - j]; }   // (not snprintf: a table of more than 1024 ids missed on every key)
  TsnStr2 *k = tsn2_intern_str(tsn2_str1(b, (size_t)n));
  TsnIxKey2 *e = &tsn2_ixkeys[i0 & 1023]; e->k = k; e->i1 = (uint64_t)i0 + 1;
  return k;
}
static inline TsnStr2 *tsn2_index_str(uint32_t i) { const TsnIxKey2 *e = &tsn2_ixkeys[i & 1023]; return e->i1 == (uint64_t)i + 1 ? e->k : tsn2_index_str_fill(i); }
// The interned key of a small *signed* integer, [-4096, 4095] ("-1", "-17"): the table above holds indices only, so such a key
// formatted the number, made a string and interned it on every access (a diff's Myers diagonals `d[-k]`: ~40 % of its time).
// Directly indexed (no hashing, no collisions) and filled once per number; outside the range the general path is unchanged.
// The table is malloc'd and its strings are permanent interned strings (tsn2_intern: outside the heap, or pinned), so nothing
// in it is a heap reference: no collection may look at it, and no barrier or invalidation is needed.
#define TSN2_SKEY_MIN (-4096)
#define TSN2_SKEY_MAX 4095
#define TSN2_SKEY_N (TSN2_SKEY_MAX - TSN2_SKEY_MIN + 1)
TSN2_VAR TsnStr2 **tsn2_skeys;
TSN2_FN __attribute__((cold, noinline)) TsnStr2 *tsn2_skey_fill(int64_t j) {
  if (!tsn2_skeys && !(tsn2_skeys = (TsnStr2 **)calloc(TSN2_SKEY_N, sizeof *tsn2_skeys))) tsn2_oom();
  char b[24]; size_t n = tsn2_numfmt((double)j, b);
  return tsn2_skeys[j - TSN2_SKEY_MIN] = tsn2_intern(b, n);
}
static inline TsnStr2 *tsn2_skey(int64_t j) {
  TsnStr2 **t = tsn2_skeys, *s = t ? t[j - TSN2_SKEY_MIN] : NULL;
  return __builtin_expect(s != NULL, 1) ? s : tsn2_skey_fill(j);
}
TSN2_FN TsnStr2 *tsn2_key(TsnV k) {
  if (__builtin_expect(tsn2_isstr(k), 1)) { TsnStr2 *s = tsn2_s(k), *r = tsn2_intern_cached(s); return r ? r : tsn2_intern_str(s); }
  if (tsn2_issym(k)) return tsn2_sym(k);
  if (tsn2_isnum(k)) {
    double d = tsn2_d(k);
    if (d >= 0 && d <= 4294967295.0 && d == (uint32_t)d) return tsn2_index_str((uint32_t)d);
    if (d >= (double)TSN2_SKEY_MIN && d <= (double)TSN2_SKEY_MAX && d == (int64_t)d) return tsn2_skey((int64_t)d);   // (a negative integer: -0 takes 0's key above)
  }
  // ToPropertyKey preserves a Symbol returned by ToPrimitive with the string hint.
  if (tsn2_isobj(k)) {
    k = tsn2_toprim(k, 2);
    if (tsn2_issym(k)) return tsn2_sym(k);
  }
  return tsn2_intern_str(tsn2_s(tsn2_tostr(k)));
}
// o[i], o a plain object, i an index: an ordinary key of its class (or dictionary)
TSN2_FN __attribute__((noinline)) TsnV tsn2_plain_index_get(TsnV o, uint32_t i) {
  TsnStr2 *key = tsn2_index_str(i);   // may collect (o stays: the caller's stack)
  TsnObj2 *p = tsn2_o(o);
  if (p->hc->oflags & TSN2_HC_DICT) return tsn2_dict_get(o, key);
  int j = tsn2_hc_find(p->hc, key);
  if (j >= 0) { if (__builtin_expect(!(tsn2_hc_attr(p->hc, (uint32_t)j) & TSN2_A_ACC), 1)) return *tsn2_slot(p, (uint32_t)j); }
  else if (tsn2_chain_noindex_c(p->hc->proto)) return TSN2_UNDEF;
  TsnIC2 ic = {0}; return tsn2_get_uncached(o, key, &ic);
}
// Last (key, class) -> slot resolved by a for-in step (TSN2_IT_OWNKEYS, tsn2_syn.h) or a keyed `in` check (tsn2p_has_kc,
// tsn2_elem.h), recorded only for an own plain data property of a non-dictionary class (not an accessor, not kinded):
// `o[key]` of an object of that class reads the slot directly without probing the program-wide get cache (V8's enum-cache
// fast path and `if (key in o) o[key]`). A non-dictionary class's keys and attributes never change, so (key, class) fixes
// the slot.
typedef struct { const TsnStr2 *k; const TsnHC2 *h; uint32_t off, j; } TsnKeySlot2;
TSN2_VAR TsnKeySlot2 tsn2_forin_last;
TSN2_VAR TsnKeySlot2 tsn2_has_last;
TSN2_FN TsnV tsn2_get_elem(TsnV o, TsnV k) {
  TSN2_ACCN(10);
  if (__builtin_expect(tsn2_isstr(k) && tsn2_isobj(o), 1)) {   // o[name] (tsn2p_get_elemv handles array[num] inline first)
    TsnStr2 *s = tsn2_s(k);
    TsnObj2 *p = tsn2_o(o);
    const TsnHC2 *h = p->hc;
    if (s == tsn2_forin_last.k && h == tsn2_forin_last.h) {
      return __builtin_expect(tsn2_forin_last.off != 0, 1)
        ? *(TsnV *)(void *)((char *)p + tsn2_forin_last.off)
        : *tsn2_slot(p, tsn2_forin_last.j);
    }
    if (s == tsn2_has_last.k && h == tsn2_has_last.h) {
      return __builtin_expect(tsn2_has_last.off != 0, 1)
        ? *(TsnV *)(void *)((char *)p + tsn2_has_last.off)
        : *tsn2_slot(p, tsn2_has_last.j);
    }
    TsnStr2 *key;
    if (__builtin_expect(s->interned != 0, 1)) key = s;
    else {
      key = tsn2_intern_cached(s);
      if (!key) key = tsn2_intern_str(s);
      if (key == tsn2_has_last.k && h == tsn2_has_last.h) {
        return __builtin_expect(tsn2_has_last.off != 0, 1)
          ? *(TsnV *)(void *)((char *)p + tsn2_has_last.off)
          : *tsn2_slot(p, tsn2_has_last.j);
      }
    }
    if (h->oflags & TSN2_HC_DICT) return tsn2_dict_get(o, key);
    TsnGetE2 *e = tsn2_getc_find(o, key);
    if (__builtin_expect(e != NULL, 1)) return tsn2_getc_val(e, o);
    TsnIC2 ic = {0}; return tsn2_get_slow(o, key, &ic);
  } else if (tsn2_isnum(k)) {
    double d = tsn2_d(k);
    if (__builtin_expect(tsn2_isobj(o), 1)) {
      if (__builtin_expect(tsn2_o(o)->hc->kind == TSN2_K_ARRAY, 1)) {
        TsnArr2 *a = (TsnArr2 *)tsn2_o(o);
        if (__builtin_expect(d >= 0 && d < a->len, 1)) { uint32_t i = (uint32_t)d; if (d == i) { TsnV v = tsn2_arr_get(a, i); if (__builtin_expect(v != TSN2_HOLE, 1)) return v; } }
        if (d >= 0 && d < 4294967295.0 && d == (uint32_t)d && tsn2_chain_noindex_c(a->hc->proto)) return TSN2_UNDEF;   // a hole, past the end
      } else if (tsn2_o(o)->hc->kind == TSN2_K_BYTES) return tsn2_ta_elem(o, k);
      else if (tsn2_o(o)->hc->kind == TSN2_K_PLAIN && d >= 0 && d < 4294967295.0 && d == (uint32_t)d) return tsn2_plain_index_get(o, (uint32_t)d);
    } else if (tsn2_isstr(o)) {
      TsnStr2 *s = tsn2_s(o);
      if (d >= 0 && d < s->len && d == (uint32_t)d) {
        uint32_t off = 0;
        if (s->kind == TSN2_SROPE) {
          if (!tsn2_ropep(s)[1]) s = tsn2_ropep(s)[0];
          else if (s->pad == TSN2_SLICE) { off = s->pad2; s = tsn2_ropep(s)[0]; }
        }
        if (s->kind == TSN2_S1) { TsnStr2 *u = tsn2_unit_cache[tsn2_s1p(s)[off + (uint32_t)d]]; if (u) return tsn2_sv(u); }
        return tsn2_str_at(tsn2_s(o), (int64_t)d);
      }
      if (d >= s->len && d < 4294967295.0 && d == (uint32_t)d && tsn2_str_chain_noindex()) return TSN2_UNDEF;   // past the end
    }
  } else if (tsn2_issym(k) && tsn2_isobj(o)) {   // o[symbol] (yaml's node[NODE_TYPE] tests: 6 % of it uncached, REPORT-v2mega)
    TsnStr2 *key = tsn2_sym(k);
    TsnGetE2 *e = tsn2_getc_find(o, key);
    if (__builtin_expect(e != NULL, 1)) return tsn2_getc_val(e, o);
    TsnIC2 ic = {0}; return tsn2_get(o, key, &ic);
  }
  TsnStr2 *key = tsn2_key(k);   // may collect
  if (tsn2_pend) return TSN2_UNDEF;
  TsnIC2 ic = {0}; return tsn2_get(o, key, &ic);
}
// Fast string-index path for numeric o[d] (tsn2p_get_elemn): handles 1-byte flat/slice/flattened-rope strings via
// tsn2_unit_cache and O(1) epoch-guarded past-the-end reads framelessly, tail-calling tsn2_get_elem otherwise.
// Marked noinline so single-file builds do not inline it into hundreds of tsn2p_get_elema sites and eat gcc's unit inline budget (REPORT-v2v1 2.10).
TSN2_FN __attribute__((noinline)) TsnV tsn2_get_elem_num(TsnV o, double d) {
  if (__builtin_expect(tsn2_isstr(o), 1)) {
    TsnStr2 *s = tsn2_s(o);
    if (__builtin_expect(d >= 0 && d < 4294967295.0, 1)) {
      uint32_t i = (uint32_t)d;
      if (__builtin_expect((double)i == d, 1)) {
        if (__builtin_expect(i < s->len, 1)) {
          uint32_t off = 0;
          if (__builtin_expect(s->kind == TSN2_SROPE, 0)) {
            TsnStr2 *r = tsn2_ropep(s)[1];
            if (!r) s = tsn2_ropep(s)[0];
            else if (s->pad == TSN2_SLICE) { off = s->pad2; s = tsn2_ropep(s)[0]; }
          }
          if (__builtin_expect(s->kind == TSN2_S1, 1)) {
            TsnStr2 *u = tsn2_unit_cache[tsn2_s1p(s)[off + i]];
            if (__builtin_expect(u != NULL, 1)) { TSN2_ACCN(10); return tsn2_sv(u); }
          }
        } else if (__builtin_expect(tsn2_str_noindex_ep == tsn2_proto_epoch, 1)) {
          TSN2_ACCN(10);
          return TSN2_UNDEF;
        }
      }
    }
  }
  return tsn2_get_elem(o, tsn2_num(d));
}
// a[i] = v, i an index at or past the end (an array filled by index: rrule's repeat): what tsn2_set_slow does for the
// index's string, without making the string (number to text, interning, and parsing it back were 60 % of rrule's time)
TSN2_FN __attribute__((noinline)) void tsn2_arr_set_past(TsnV o, uint32_t i, TsnV v) {
  TsnArr2 *a = (TsnArr2 *)tsn2_o(o);
  if (a->hc->oflags & TSN2_HC_INTEG) { int r = tsn2_arr_elem_set_fails(a, i); if (r) { tsn2_arr_fail(r, i); return; } }
  if (i == a->len) { tsn2_arr_reserve(o, i + 1); tsn2_arr_append((TsnArr2 *)tsn2_o(o), v); return; }   // as push: no hole made
  if (i > a->len) { tsn2_arr_setlen(o, i + 1); a = (TsnArr2 *)tsn2_o(o); }
  tsn2_arr_put(a, i, v);
}
// element store of a value that is not a heap pointer (no barrier)
TSN2_FN void tsn2_set_elem(TsnV o, TsnV k, TsnV v) {
  TSN2_ACCN(11);
  if (__builtin_expect(tsn2_isstr(k) && tsn2_isobj(o), 1)) {
    TsnObj2 *p = tsn2_o(o); TsnHC2 *h = p->hc;
    if (__builtin_expect(h->kind == TSN2_K_PLAIN && !(h->oflags & TSN2_HC_GBUILTIN), 1)) {
      TsnStr2 *s = tsn2_s(k);
      TsnStr2 *key = __builtin_expect(s->interned != 0, 1) ? s : tsn2_intern_cached(s);
      if (__builtin_expect(!key, 0)) key = tsn2_intern_str(s);
      if (__builtin_expect(!(h->oflags & (TSN2_HC_DICT | TSN2_HC_SEALMASK)) && tsn2_setc_hit(o, key, v, NULL), 1)) return;
      TsnIC2 ic = {0}; tsn2_set_slow(o, key, v, &ic); return;
    }
  }
  if (tsn2_isnum(k) && tsn2_isarr(o)) {
    double d = tsn2_d(k); TsnArr2 *a = (TsnArr2 *)tsn2_o(o);
    if (d >= 0 && d < a->len && d == (uint32_t)d && !(a->hc->oflags & TSN2_HC_INTEG)) { tsn2_arr_put(a, (uint32_t)d, v); return; }
    if (d >= 0 && d < 4294967295.0 && d == (uint32_t)d) { tsn2_arr_set_past(o, (uint32_t)d, v); return; }
  }
  if (tsn2_bytes_elem_set(o, k, v)) return;
  if (tsn2_isnum(k) && tsn2_isobj(o) && tsn2_o(o)->hc->kind == TSN2_K_PLAIN) {   // an index as a plain object's key: the key from the table
    double d = tsn2_d(k);
    if (d >= 0 && d < 4294967295.0 && d == (uint32_t)d) { TsnIC2 ic = {0}; tsn2_set_slow(o, tsn2_index_str((uint32_t)d), v, &ic); return; }
  }
  if (!tsn2_isnum(k)) TSN2_CW_GCHK(o, k);
  TsnStr2 *key = tsn2_key(k);   // may collect
  if (tsn2_pend) return;
  TsnIC2 ic = {0}; tsn2_set_slow(o, key, v, &ic);
}
// element store of any value: tsn2_set_elem already handles card barriers for heap values and array puts
TSN2_FN void tsn2_set_elem_wb(TsnV o, TsnV k, TsnV v) {
  tsn2_set_elem(o, k, v);
}
// o.k(...) when o.k is f, not a function object: a callable proxy, else a TypeError (the call site names the expression)
TSN2_FN __attribute__((noinline, cold)) TsnV tsn2_call_nonfn(TsnV f, TsnV o, TsnStr2 *k, int argc, const TsnV *argv) {
  if (tsn2_iscallable(f)) return tsn2_call(f, o, argc, argv);
  char *ks = tsn2_str_cstr(k); tsn2_raise_callee(ks, " is not a function"); free(ks); return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_call_method(TsnV o, TsnStr2 *k, TsnIC2 *ic, int argc, const TsnV *argv) {
  TsnV f = tsn2_get(o, k, ic);   // may run a getter
  if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_isfn(f)) return tsn2_call_nonfn(f, o, k, argc, argv);
  return tsn2_call(f, o, argc, argv);
}
// a method call whose result is not used (src/emit_c.rs unused_variant: splice, map): the built-in found skips the
// result it would make (tsn2_call_unused, tsn2_js.h); any other function is called as by tsn2_call_method
TSN2_FN TsnV tsn2_call_unused(TsnV f, TsnV o, int argc, const TsnV *argv);
TSN2_FN TsnV tsn2_call_method_u(TsnV o, TsnStr2 *k, TsnIC2 *ic, int argc, const TsnV *argv) {
  TsnV f = tsn2_get(o, k, ic);   // may run a getter
  if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_isfn(f)) return tsn2_call_nonfn(f, o, k, argc, argv);
  return tsn2_call_unused(f, o, argc, argv);
}
TSN2_FN TsnV tsn2_call_method_elem(TsnV o, TsnV k, int argc, const TsnV *argv) {
  TsnV f = tsn2_get_elem(o, k);
  if (tsn2_pend) return TSN2_UNDEF;
  // (ckeys: a defining built-in read by a computed key, rt/tsn2_closed.h)
  if (__builtin_expect(tsn2_isobj(f) && (tsn2_o(f)->hc->oflags & TSN2_HC_BUILTIN), 0) && !tsn2_isnum(k)) tsn2_cw_hit(k);
  return tsn2_call(f, o, argc, argv);
}

// ---- Array.prototype (natives; the rest of the library is a lane) ----
// Natives receive argv in a rooted area; they root `t` and their other values across calls and allocations, and re-derive
// the array pointer after them (rules in tsn2_gc.h).
TSN2_FN TsnArr2 *tsn2_this_arr_ro(TsnV t);  // tsn2_args.h
TSN2_FN TsnArr2 *tsn2_this_arr(TsnV t) { if (!tsn2_isarr(t)) { tsn2_throw_type_r("%s", "Array.prototype method called on a non-array"); return NULL; } return (TsnArr2 *)tsn2_o(t); }
#define TSN2_ARR(t) ((TsnArr2 *)tsn2_o(t))
TSN2_FN TsnV tsn2_arr_generic(int which, TsnV t, int argc, const TsnV *argv);   // tsn2_lib.h: a Proxy, an array-like
// the receivers of the mutating Array.prototype methods that take the generic steps: not an array, or an array with
// per-element attributes (tsn2_integ.h)
#define TSN2_ARR_GENERIC(t) (!tsn2_isarr(t) || (tsn2_o(t)->hc->oflags & TSN2_HC_EATTR))
TSN2_FN TsnV tsn2_arr_push(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f;
  if (__builtin_expect(argc == 1 && tsn2_isobj(t), 1)) {
    TsnArr2 *a = (TsnArr2 *)tsn2_o(t);
    if (__builtin_expect(a->hc == tsn2_arr_root && a->len < a->cap, 1)) {
      tsn2_arr_append(a, argv[0]);
      return tsn2_num(a->len);
    }
  }
  if (__builtin_expect(TSN2_ARR_GENERIC(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('p', t, argc, argv);
  if (!tsn2_this_arr(t)) return TSN2_UNDEF; uint32_t n = TSN2_ARR(t)->len;
  if (tsn2_arr_wcheck(TSN2_ARR(t), 'p', 0, 0, (uint32_t)argc)) return TSN2_UNDEF;
  tsn2_arr_reserve(t, n + (uint32_t)argc);
  TsnArr2 *a = TSN2_ARR(t);
  for (int i = 0; i < argc; i++) tsn2_arr_append(a, argv[i]);
  return tsn2_num(a->len);
}
TSN2_FN TsnV tsn2_arr_pop(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; (void)argc; (void)argv;
  if (__builtin_expect(tsn2_isobj(t), 1)) {
    TsnArr2 *a = (TsnArr2 *)tsn2_o(t);
    if (__builtin_expect(a->hc == tsn2_arr_root, 1)) {
      if (!a->len) return TSN2_UNDEF;
      TsnV v = tsn2_arr_get(a, --a->len);
      return __builtin_expect(v != TSN2_HOLE, 1) ? v : TSN2_UNDEF;
    }
  }
  if (__builtin_expect(TSN2_ARR_GENERIC(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('o', t, argc, argv);
  TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF;
  if (tsn2_arr_wcheck(a, 'o', 0, 0, 0)) return TSN2_UNDEF;
  if (!a->len) return TSN2_UNDEF;
  TsnV v = tsn2_arr_get(a, --a->len);
  return v == TSN2_HOLE ? TSN2_UNDEF : v;  // slice: a hole's inherited value (Array.prototype has no index keys)
}
TSN2_FN TsnV tsn2_arr_join(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  if (__builtin_expect(!tsn2_isarr(t), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind == TSN2_K_PROXY) return tsn2_arr_generic('j', t, argc, argv);
  (void)f; TsnArr2 *a = tsn2_this_arr_ro(t); if (!a) return TSN2_UNDEF;
  uint32_t len = a->len;
  TsnStr2 *sep = NULL;
  if (argc > 0 && argv[0] != TSN2_UNDEF) { sep = tsn2_s(tsn2_tostr(argv[0])); if (tsn2_pend) return TSN2_UNDEF; }
  if (!len) return tsn2_sv(tsn2_str_empty());
  bool proto_ok = !tsn2_isarr(t) || tsn2_chain_noindex_c(a->hc->proto);
  if (len == 1) {
    TsnV v = a->len ? tsn2_arr_get(a, 0) : TSN2_HOLE;
    if (tsn2_isstr(v)) return v;
    if (tsn2_nullish(v) || (v == TSN2_HOLE && proto_ok)) return tsn2_sv(tsn2_str_empty());
  }
  // 2-pass direct 1-byte fast path when every element is a 1-byte string, nullish, or hole (with no prototype index):
  // single GC allocation, zero malloc/realloc/free, zero 16-bit TsnSB2 expansion.
  if (!sep || !tsn2_str_wide(sep)) {
    const char *sp = ","; uint32_t slen = 1;
    if (sep) {
      uint32_t so; TsnStr2 *su = tsn2_flat_at(sep, &so);
      sp = su->b + so; slen = sep->len;
    }
    size_t total = 0; bool fast = true;
    if (slen && (size_t)(len - 1) > ((1u << 29) - 24) / slen) fast = false;
    else total = (size_t)(len - 1) * slen;
    for (uint32_t i = 0; fast && i < len; i++) {
      TsnV v = i < a->len ? tsn2_arr_get(a, i) : TSN2_HOLE;
      if (tsn2_isstr(v)) {
        TsnStr2 *s = tsn2_s(v);
        if (tsn2_str_wide(s)) { fast = false; break; }
        total += s->len;
      } else if (!(tsn2_nullish(v) || (v == TSN2_HOLE && proto_ok))) {
        fast = false; break;
      }
    }
    if (fast) {
      if (!total) return tsn2_sv(tsn2_str_empty());
      TsnStr2 *r = tsn2_salloc1(total);
      char *d = r->b;
      for (uint32_t i = 0; i < len; i++) {
        if (i && slen) { if (slen == 1) *d++ = sp[0]; else { tsn2_cat_cpy(d, sp, slen); d += slen; } }
        TsnV v = i < a->len ? tsn2_arr_get(a, i) : TSN2_HOLE;
        if (tsn2_isstr(v)) {
          TsnStr2 *s = tsn2_s(v);
          if (__builtin_expect(s->kind == TSN2_S1, 1)) tsn2_cat_cpy(d, s->b, s->len);
          else tsn2_str_write(s, d, false);
          d += s->len;
        }
      }
      return tsn2_sv(r);
    }
  }
  TsnSB2 b = {0};
  for (uint32_t i = 0; i < len; i++) {
    if (i) { if (sep) tsn2_sb_str(&b, sep); else tsn2_sb_unit(&b, ','); }
    TsnV ev = i < a->len ? tsn2_arr_get(a, i) : TSN2_HOLE;
    if (ev == TSN2_HOLE && !proto_ok) { ev = tsn2_get_proto(a->hc->proto, tsn2_index_str(i), t); if (tsn2_pend) { free(b.u); return TSN2_UNDEF; } }
    if (!tsn2_nullish(ev) && ev != TSN2_HOLE) {
      TsnV x = tsn2_tostr(ev);
      if (tsn2_pend) { free(b.u); return TSN2_UNDEF; }
      tsn2_sb_str(&b, tsn2_s(x));
    }
  }
  return tsn2_sv(tsn2_sb_done(&b));
}
TSN2_FN TsnV tsn2_arr_indexof(struct TsnFn2 *f, TsnV t, int argc, const TsnV *argv) {
  (void)f; TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF; TsnV x = argc ? argv[0] : TSN2_UNDEF;
  for (uint32_t i = 0; i < a->len; i++) if (tsn2_arr_get(a, i) != TSN2_HOLE && tsn2_stricteq(tsn2_arr_get(a, i), x)) return tsn2_num(i);
  return tsn2_num(-1);
}
TSN2_FN TsnV tsn2_arr_species(TsnV t, TsnV r, uint32_t len, bool set_len);   // tsn2_arrsub.h
TSN2_FN TsnV tsn2_arr_species_pre(TsnV t);   // tsn2_arrsub.h
TSN2_FN TsnV tsn2_arr_species_make(TsnV C, TsnV r, uint32_t len, bool set_len);
// a built-in method: a non-enumerable data property holding a native function object
TSN2_FN void tsn2_defn(TsnObj2 *o, const char *name, TsnCode2 code) {
  tsn2_obj_addkey_ap(o, tsn2_iname(name), tsn2_closure(code, name, 0, NULL), TSN2_A_NOENUM);
}
// Per-method stripping: the runtime names a built-in method's native only through tsn2_mp_<native> (one per line of
// tsn2_mtab.h, tools/v2-mtab.py), which the program's main sets when the program may use the method (src/emit_c.rs
// method_inits); one left unset is neither installed nor linked. tsn2_defn / tsn2_defn_over below take the native's name.
#define TSN2_MT(f, n) TSN2_VAR TsnCode2 tsn2_mp_##f;
#define TSN2_MK(n)
#include "tsn2_mtab.h"
#undef TSN2_MT
#undef TSN2_MK
TSN2_FN void tsn2_defn_over(TsnObj2 *o, const char *name, TsnCode2 code);   // tsn2_integ_lib.h
#define tsn2_defn(o, n, f) do { if (tsn2_mp_##f) (tsn2_defn)(o, n, tsn2_mp_##f); } while (0)
#define tsn2_defn_over(o, n, f) do { if (tsn2_mp_##f) (tsn2_defn_over)(o, n, tsn2_mp_##f); } while (0)
// an array of Array.prototype with no own named key (src/predict_natives.rs arr_direct_maybe: Array.prototype's C methods
// called as the natives when they are pinned; frozen / sealed arrays too: the natives check)
static inline bool tsn2_isarr0(TsnV v) {
  if (!tsn2_isobj(v)) return false;
  const TsnHC2 *h = tsn2_o(v)->hc;
  return __builtin_expect(h == tsn2_arr_root, 1) || (h->kind == TSN2_K_ARRAY && h->proto == tsn2_array_proto && h->nkeys == 0);
}
TSN2_FN void tsn2_init_array_proto(void) {
  tsn2_defn(tsn2_array_proto, "push", tsn2_arr_push);
  tsn2_defn(tsn2_array_proto, "pop", tsn2_arr_pop);
  tsn2_defn(tsn2_array_proto, "join", tsn2_arr_join);
  tsn2_defn(tsn2_array_proto, "indexOf", tsn2_arr_indexof);
}

// object literal: the compiler passes the final class (built once per site from the literal's keys) and the values in order.
// Duplicate keys in a literal keep the first position and the last value (CreateDataProperty semantics).
TSN2_FN TsnHC2 *tsn2_lit_hc(int n, TsnStr2 *const *keys) {
  TsnHC2 *h = tsn2_hc_root(n ? (uint32_t)n : 4);
  return tsn2_hc_lit(h, n, keys);
}
// a literal site's first object: its class (grown already when it did), tracked (tsn2_lit_track)
TSN2_FN __attribute__((noinline, cold)) void tsn2_new_obj_site(TsnHC2 **site, int n, TsnStr2 *const *keys) {
  TsnHC2 *h0 = tsn2_lit_hc(n, keys);
  *site = tsn2_lith.ngrown ? tsn2_lit_now(h0) : h0;
  tsn2_lit_track(site);
}
// an empty object literal `{}`: its root class starts at cap 4 (grown when literal slack raised it)
static inline TsnV tsn2_new_obj0(TsnHC2 **site) {
  TsnHC2 *h = *site;
  if (__builtin_expect(!h, 0)) { tsn2_new_obj_site(site, 0, NULL); h = *site; }
  if (__builtin_expect(h->cap == 4, 1)) { TsnObj2 *o = (TsnObj2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnObj2) + sizeof(TsnV) * 4); o->hc = h; return tsn2_ov(o); }
  return tsn2_ov(tsn2_obj_alloc(h));
}
// vals: a rooted array. May collect.
static inline TsnV tsn2_new_obj(TsnHC2 **site, int n, TsnStr2 *const *keys, const TsnV *vals) {
  if (__builtin_expect(!*site, 0)) tsn2_new_obj_site(site, n, keys);
  TsnHC2 *h = *site;
  if (h->nkeys > h->cap) {                // more keys than the largest inline capacity: build it key by key
    TsnV ov = tsn2_ov(tsn2_obj_alloc(tsn2_hc_root(32)));
    for (int i = 0; i < n; i++) {
      TsnObj2 *o = tsn2_o(ov);
      int j = tsn2_hc_find(o->hc, keys[i]);
      if (j < 0) tsn2_obj_addkey(ov, keys[i], vals[i]); else { TsnV *s = tsn2_slot(o, (uint32_t)j); *s = vals[i]; tsn2_wb(s); }
    }
    return ov;
  }
  TsnObj2 *o = tsn2_obj_alloc(h);
  if ((int)h->nkeys == n) memcpy(o->s, vals, sizeof(TsnV) * (size_t)n);
  else for (int i = 0; i < n; i++) *tsn2_slot(o, (uint32_t)tsn2_hc_find(h, keys[i])) = vals[i];
  return tsn2_ov(o);
}

#include "tsn2_class.h"
#include "tsn2_primw.h"   // primitive wrapper objects (new Number / String / Boolean, Object(primitive))
#include "tsn2_ctrnote.h"  // TSN_V2_CONTRACT counts
#include "tsn2_integ.h"
#include "tsn2_syn.h"
#include "tsn2_big.h"
#endif
