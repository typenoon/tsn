// tsn2_regex.h — RegExp (ECMA-262 22.2) and the regex paths of String.prototype (match, matchAll, replace, replaceAll,
// split, search). Included by tsn2_lib.h (needs only its helpers above tsn2_lib_str.h and tsn2_class.h's accessors).
//
// The engine is QuickJS's libregexp (rt/third_party/libregexp, see its README.md). Its three .c files are included here,
// so the generated program still compiles with one gcc command. v2 strings map directly onto the engine's subject modes:
// a flat one-byte string (Latin-1) is matched as 8-bit characters (cbuf_type 0, also with the u / v flags: Latin-1 has no
// surrogates), a two-byte string as UTF-16 code units (cbuf_type 1; the engine reads code points itself under u / v).
// Capture pointers become code-unit indices by dividing by the unit size. Patterns are given to the engine as UTF-8: without
// u / v every code unit is encoded on its own (surrogates as 3-byte CESU-8 forms, which is how the engine sees units);
// with u / v a surrogate pair becomes one 4-byte character and a lone surrogate stays a 3-byte form.
//
// A RegExp object is an object whose first own property is `lastIndex` (writable, non-enumerable, non-configurable; reads
// and writes from compiled code take the ordinary inline-cache path) followed by its compiled code. Compiled code is
// shared per (pattern, flags); a literal site caches it (TsnRegLit2) and makes a new object per evaluation.
// Every operation follows the spec's steps for a built-in RegExp (lastIndex reads / writes in the same order); the
// A RegExp that is not as made (a subclass's instance, own keys: !tsn2_re_std) takes the spec's steps where they can differ:
// a user `exec` through RegExpExec (replace / match / search, *_spec), and @@split / @@matchAll through the species
// constructor; String.prototype.split / matchAll call a user [Symbol.split] / [Symbol.matchAll]. Symbol.match / replace /
// search are not consulted.
#ifndef TSN2_REGEX_H
#define TSN2_REGEX_H

#ifndef TSN2_LIBREGEXP
#define TSN2_LIBREGEXP
#if !TSN2_RT_UNIT
// a program unit of a multi-unit program: the engine is compiled once, in the runtime's unit (tsn2_linkage.h)
#include "third_party/libregexp/cutils.h"
#include "third_party/libregexp/libunicode.h"
#include "third_party/libregexp/libregexp.h"
int tsn2_lre_start(const uint8_t *bc_buf, LREFirstSet *fs);
int tsn2_lre_prefix(const uint8_t *bc_buf, uint16_t *pre, uint32_t *ic, int max);
void tsn2_lre_skip(const uint8_t *bc_buf, int max, bool anch, LRESkip *sk);
#else
#include "third_party/libregexp/cutils.c"
#include "third_party/libregexp/libunicode.c"
// libunicode.c and libregexp.c each have a static struct of the same name; rename the latter (as rt/tsn_regex.h does)
#define TSN_RE_NO_TIMEOUT 1   // lre_check_timeout below always says no: the engine skips its per-step counter
#define LRE_NO_WTF8 1         // subjects are one-byte or UTF-16 (cbuf_type 0..2): the WTF-8 copies of the interpreter are not compiled
#define char_range_s tsn_lre_char_range_s
#include "third_party/libregexp/libregexp.c"
#undef char_range_s
#include "tsn2_restart.h"
// the three functions libregexp requires: stack-depth check, timeout check (neither limits), allocation
int lre_check_stack_overflow(void *opaque, size_t alloca_size) { (void)opaque; (void)alloca_size; return 0; }
int lre_check_timeout(void *opaque) { (void)opaque; return 0; }
void *lre_realloc(void *opaque, void *ptr, size_t size) { (void)opaque; if (size == 0) { free(ptr); return NULL; } return realloc(ptr, size); }
#endif
#endif

#include "tsn2_rx.h"

#define TSN2_K_REGEXP 14

// tsn2_coll.h (included later): matchAll's iterator is a Set iterator over the eagerly collected matches
struct TsnColl2;
TSN2_FN struct TsnColl2 *tsn2_coll_new(bool map, TsnObj2 *proto);
TSN2_FN void tsn2_coll_add(struct TsnColl2 *c, TsnV k, TsnV v);
TSN2_FN TsnV tsn2_coll_reiter(struct TsnColl2 *c);   // tsn2_coll.h: a RegExp String Iterator over the Set
TSN2_VAR TsnObj2 *tsn2_set_proto;

#define TSN2_RE_PRE 12
// the positions a match can start at: before a character c with ok[c] (c >= 256: ok[255]); one: the only such character,
// or -1; at_end: also at the end of the input
typedef struct TsnReScan2 { uint8_t ok[256]; bool at_end; bool anch; int one; } TsnReScan2;   // anch: only position 0 (a `^` pattern)
// compiled code: one per (pattern, flags)
typedef struct TsnReCode2 {
  TsnStr2 *pattern;   // interned pattern text (cache key)
  TsnStr2 *source;    // EscapeRegExpPattern(pattern)
  int flags;          // LRE_FLAG_* (LRE_FLAG_INDICES records d)
  const TsnRx2 *rx;   // the program's compiled matcher, or NULL
  // set by tsn2_re_force, at the first match (creating a RegExp only checks its syntax):
  int ncap;           // captures including 0
  int nalloc;         // capture + register slots the engine needs
  uint8_t *bc;        // NULL: not compiled yet (tsn2_re_bc; a pattern with a matcher seldom needs it)
  TsnStr2 **names;    // per capture: interned group name or NULL (NULL array: no named groups)
  TsnHC2 *groot;      // root class of the null-prototype groups objects
  TsnHC2 *ghc;        // the class a groups object of this code ends with (distinct names, all slots inline), once one was made
  LREFilters *filt;   // what the engine's split / range / lookahead steps may skip (malloc'd; NULL: nothing)
  TsnReScan2 *scan;   // not NULL: bc only tries the position it is given, which must be one of these (anch: and 0) (malloc'd)
  // bc only tries the position it is given (anchored, sticky or scan): every match there starts with pre[0 .. pre_n)
  // (pre_ic bit i: compared by canonical form), checked before the engine runs (tsn2_re_pre_ok)
  uint8_t pre_n; uint8_t anch; uint32_t pre_ic; uint16_t pre[TSN2_RE_PRE];   // anch: a `^` pattern (scan, if any, is its start set)
  // one-byte subjects: unit u is pre[i] (by canonical form where pre_ic says so) iff (u | pre8_m[i]) == pre8[i] (pre8_ok: for
  // every i); skip: the straight run bc starts with (n > 0: the engine starts behind it once the prefix was found there)
  uint8_t pre8_ok; uint8_t pre8[TSN2_RE_PRE], pre8_m[TSN2_RE_PRE]; LRESkip skip;
} TsnReCode2;
typedef struct TsnRegExp2 { struct TsnHC2 *hc; TsnV s0; TsnReCode2 *code; } TsnRegExp2;
// a regular expression literal site (one static per site, emitted by the compiler)
// obj: the site's one object when the compiler proved no code can see it (tsn2_regexp_lit1)
typedef struct TsnRegLit2 { TsnReCode2 *code; TsnV obj; } TsnRegLit2;

TSN2_VAR TsnObj2 *tsn2_regexp_proto;
TSN2_VAR TsnHC2 *tsn2_regexp_hc;   // RegExp.prototype instances with their lastIndex key
TSN2_VAR TsnHC2 *tsn2_regexp_hc_sh;   // the same layout, for the objects literal sites share (tsn2_regexp_lit1; tsn2_re_unshare)
TSN2_VAR TsnV tsn2_regexp_ctor_v;
TSN2_VAR TsnStr2 *tsn2_k_lastindex; TSN2_VAR TsnStr2 *tsn2_k_index; TSN2_VAR TsnStr2 *tsn2_k_input; TSN2_VAR TsnStr2 *tsn2_k_groups; TSN2_VAR TsnStr2 *tsn2_k_indices;

TSN2_FN bool tsn2_isregexp(TsnV v) { return tsn2_isobj(v) && tsn2_o(v)->hc->kind == TSN2_K_REGEXP; }
static inline TsnRegExp2 *tsn2_re(TsnV v) { return (TsnRegExp2 *)tsn2_o(v); }

// ---- flags ----
TSN2_FN int tsn2_re_flag_bit(uint16_t c) {
  switch (c) {
    case 'd': return LRE_FLAG_INDICES;
    case 'g': return LRE_FLAG_GLOBAL;
    case 'i': return LRE_FLAG_IGNORECASE;
    case 'm': return LRE_FLAG_MULTILINE;
    case 's': return LRE_FLAG_DOTALL;
    case 'u': return LRE_FLAG_UNICODE;
    case 'v': return LRE_FLAG_UNICODE_SETS;
    case 'y': return LRE_FLAG_STICKY;
    default: return 0;
  }
}
// flags text → bits; -1 when invalid (unknown or repeated letter, u with v)
TSN2_FN int tsn2_re_parse_flags(TsnStr2 *f) {
  f = tsn2_flat(f); int fl = 0;
  for (uint32_t i = 0; i < f->len; i++) {
    int b = tsn2_re_flag_bit(tsn2_cu(f, i));
    if (!b || (fl & b)) return -1;
    fl |= b;
  }
  if ((fl & LRE_FLAG_UNICODE) && (fl & LRE_FLAG_UNICODE_SETS)) return -1;
  return fl;
}
// the flags string in the spec's order (dgimsuvy)
TSN2_FN TsnStr2 *tsn2_re_flags_str(int fl) {
  char b[9]; int n = 0;
  if (fl & LRE_FLAG_INDICES) b[n++] = 'd';
  if (fl & LRE_FLAG_GLOBAL) b[n++] = 'g';
  if (fl & LRE_FLAG_IGNORECASE) b[n++] = 'i';
  if (fl & LRE_FLAG_MULTILINE) b[n++] = 'm';
  if (fl & LRE_FLAG_DOTALL) b[n++] = 's';
  if (fl & LRE_FLAG_UNICODE) b[n++] = 'u';
  if (fl & LRE_FLAG_UNICODE_SETS) b[n++] = 'v';
  if (fl & LRE_FLAG_STICKY) b[n++] = 'y';
  return tsn2_intern(b, (size_t)n);
}
static inline bool tsn2_re_unicode(int fl) { return (fl & (LRE_FLAG_UNICODE | LRE_FLAG_UNICODE_SETS)) != 0; }

// RegExp.escape embeds *text* in a pattern. Escaping the source of an
// already parsed pattern below has different rules (notably for backslashes).
// https://tc39.es/ecma262/#sec-regexp.escape
TSN2_NATIVE(tsn2_regexp_escape) {
  TSN2_UNUSED;
  TsnV input = TSN2_ARG(0);
  if (!tsn2_isstr(input)) {
    tsn2_throw_type_r("%s", "input argument must be a string");
    return TSN2_UNDEF;
  }
  TsnStr2 *s = tsn2_flat(tsn2_s(input));
  TsnSB2 b = {0};
  for (uint32_t i = 0; i < s->len; i++) {
    uint16_t c = tsn2_cu(s, i);
    if (c >= 0xd800 && c <= 0xdbff && i + 1 < s->len) {
      uint16_t lo = tsn2_cu(s, i + 1);
      if (lo >= 0xdc00 && lo <= 0xdfff) {
        tsn2_sb_unit(&b, c); tsn2_sb_unit(&b, lo); i++;
        continue;
      }
    }
    // Guard NUL separately: strchr also matches a string's terminator.
    if (c && c < 128 && strchr("^$\\.*+?()[]{}|/", c)) {
      tsn2_sb_ch(&b, '\\'); tsn2_sb_ch(&b, (char)c);
    } else if (c >= 9 && c <= 13) {
      tsn2_sb_ch(&b, '\\'); tsn2_sb_ch(&b, "tnvfr"[c - 9]);
    } else if ((!i && ((c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'))) ||
               (c && c < 128 && strchr(",-=<>#&!%:;@~'`\"", c)) || tsn2_is_jsws(c) || (c >= 0xd800 && c <= 0xdfff)) {
      // The leading ASCII letter/digit cannot extend a preceding escape.
      tsn2_sb_ch(&b, '\\'); tsn2_sb_ch(&b, c <= 0xff ? 'x' : 'u');
      for (int shift = c <= 0xff ? 4 : 12; shift >= 0; shift -= 4)
        tsn2_sb_ch(&b, "0123456789abcdef"[(c >> shift) & 15]);
    } else {
      tsn2_sb_unit(&b, c);
    }
  }
  return tsn2_sv(tsn2_sb_done(&b));
}

// ---- source text (EscapeRegExpPattern, V8's EscapeRegExpSource) ----
TSN2_FN bool tsn2_re_lineterm(uint16_t c) { return c == '\n' || c == '\r' || c == 0x2028 || c == 0x2029; }
TSN2_FN TsnStr2 *tsn2_re_escape_source(TsnStr2 *p) {
  p = tsn2_flat(p);
  if (!p->len) return tsn2_iname("(?:)");
  TsnSB2 b = {0}; bool cls = false; bool changed = false;
  for (uint32_t i = 0; i < p->len; i++) {
    uint16_t c = tsn2_cu(p, i);
    if (c == '\\') {
      if (i + 1 < p->len && tsn2_re_lineterm(tsn2_cu(p, i + 1))) { changed = true; continue; }   // the terminator is escaped below
      tsn2_sb_unit(&b, c);
      if (i + 1 < p->len) tsn2_sb_unit(&b, tsn2_cu(p, ++i));
      continue;
    }
    if (c == '/' && !cls) { tsn2_sb_cs(&b, "\\/"); changed = true; continue; }
    if (c == '[') cls = true;
    else if (c == ']') cls = false;
    else if (c == '\n') { tsn2_sb_cs(&b, "\\n"); changed = true; continue; }
    else if (c == '\r') { tsn2_sb_cs(&b, "\\r"); changed = true; continue; }
    else if (c == 0x2028) { tsn2_sb_cs(&b, "\\u2028"); changed = true; continue; }
    else if (c == 0x2029) { tsn2_sb_cs(&b, "\\u2029"); changed = true; continue; }
    tsn2_sb_unit(&b, c);
  }
  if (!changed) { free(b.u); return p; }
  return tsn2_sb_done(&b);
}

// ---- compilation ----
// the pattern as the engine's UTF-8 input (see the header comment); NUL-terminated, caller frees
TSN2_FN char *tsn2_re_pattern_utf8(TsnStr2 *p, bool unicode, size_t *n_out) {
  p = tsn2_flat(p);
  char *o = (char *)malloc((size_t)p->len * 4 + 1); size_t n = 0;
  for (uint32_t i = 0; i < p->len; i++) {
    uint32_t c = tsn2_cu(p, i);
    if (unicode && c >= 0xD800 && c <= 0xDBFF && i + 1 < p->len) {
      uint32_t d = tsn2_cu(p, i + 1);
      if (d >= 0xDC00 && d <= 0xDFFF) { c = 0x10000 + ((c - 0xD800) << 10) + (d - 0xDC00); i++; }
    }
    if (c < 0x80) o[n++] = (char)c;
    else if (c < 0x800) { o[n++] = (char)(0xC0 | (c >> 6)); o[n++] = (char)(0x80 | (c & 0x3F)); }
    else if (c < 0x10000) { o[n++] = (char)(0xE0 | (c >> 12)); o[n++] = (char)(0x80 | ((c >> 6) & 0x3F)); o[n++] = (char)(0x80 | (c & 0x3F)); }
    else { o[n++] = (char)(0xF0 | (c >> 18)); o[n++] = (char)(0x80 | ((c >> 12) & 0x3F)); o[n++] = (char)(0x80 | ((c >> 6) & 0x3F)); o[n++] = (char)(0x80 | (c & 0x3F)); }
  }
  o[n] = 0; *n_out = n;
  return o;
}
// libregexp's error text → V8's wording (NULL: no known equivalent)
TSN2_FNS const char *tsn2_re_v8_error(const char *e, TsnStr2 *p) {
  static const char *map[][2] = {
    { "expecting ')'", "Unterminated group" },
    { "nothing to repeat", "Nothing to repeat" },
    { "extraneous characters at the end", "Unmatched ')'" },
    { "invalid group", "Invalid group" },
    { "invalid group name", "Invalid capture group name" },
    { "expecting group name", "Invalid capture group name" },
    { "duplicate group name", "Duplicate capture group name" },
    { "group name not defined", "Invalid named capture referenced" },
    { "invalid class range", "Range out of order in character class" },
    { "invalid class range of a class escape", "Invalid character class" },
    { "invalid repetition count", "numbers out of order in {} quantifier" },
    { "invalid escape sequence in regular expression", "Invalid escape" },
    { "unknown unicode property name", "Invalid property name" },
    { "unknown unicode property value", "Invalid property name" },
    { "unknown unicode script", "Invalid property name" },
    { "unknown unicode general category", "Invalid property name" },
    { "unknown unicode property name in class", "Invalid property name in character class" },
    { "unknown unicode property value in class", "Invalid property name in character class" },
    { "unknown unicode script in class", "Invalid property name in character class" },
    { "unknown unicode general category in class", "Invalid property name in character class" },
    { "too many captures", "Too many captures" },
    { "syntax error", "Lone quantifier brackets" },
  };
  for (size_t i = 0; i < sizeof map / sizeof map[0]; i++) if (!strcmp(e, map[i][0])) return map[i][1];
  if (!strcmp(e, "unexpected end")) {
    // a pattern ending in an odd number of backslashes, else an unterminated class
    p = tsn2_flat(p); uint32_t k = 0;
    while (k < p->len && tsn2_cu(p, p->len - 1 - k) == '\\') k++;
    return k & 1 ? "\\ at end of pattern" : "Unterminated character class";
  }
  return NULL;
}
TSN2_FN void tsn2_re_syntax(TsnStr2 *p, int fl, const char *err) {   // raises SyntaxError (callers return)
  const char *v8 = tsn2_re_v8_error(err, p);
  if (!v8) { char m[200]; snprintf(m, sizeof m, "RegExp syntax error with this engine message (\"%s\"; no V8 wording mapped)", err); tsn2_unsup(m); return; }
  char *ps = tsn2_str_cstr(p), *fs = tsn2_str_cstr(tsn2_re_flags_str(fl));
  size_t n = strlen(ps) + strlen(fs) + strlen(v8) + 64; char *m = (char *)malloc(n);
  snprintf(m, n, "Invalid regular expression: /%s/%s: %s", ps, fs, v8);
  tsn2_raise(3 /* TSN2_E_SYNTAX */, m); free(m); free(ps); free(fs);
}
// the code cache: (interned pattern, flags) → code; weak (tsn2_re_sweep)
TSN2_VAR TsnReCode2 **tsn2_re_tab; TSN2_VAR uint32_t tsn2_re_cap; TSN2_VAR uint32_t tsn2_re_n;
static inline uint32_t tsn2_re_hash(TsnStr2 *p, int fl) { uint64_t x = (uint64_t)(uintptr_t)p * 0x9E3779B97F4A7C15ull ^ (uint64_t)fl; return (uint32_t)(x >> 29); }
// (tsn2_re_compile's front: codes by a hash of the pattern's bytes; emptied by every collection — tsn2_re_sweep)
TSN2_VAR TsnReCode2 *tsn2_re_front[64];
TSN2_FN bool tsn2_gc_alive_p(const void *p);
TSN2_FN void tsn2_re_sweep(void) {
  memset(tsn2_re_front, 0, sizeof tsn2_re_front);
  uint32_t dead = 0;
  for (uint32_t i = 0; i < tsn2_re_cap; i++) if (tsn2_re_tab[i] && !tsn2_gc_alive_p(tsn2_re_tab[i])) {
    TsnReCode2 *c = tsn2_re_tab[i];
    if (c->filt) { free(c->filt->sets); free((void *)c->filt->at); free(c->filt->skips); free(c->filt); }
    free(c->scan);
    tsn2_re_tab[i] = NULL; dead++;
  }
  if (!dead) return;
  tsn2_re_n -= dead;
  TsnReCode2 **nt = (TsnReCode2 **)calloc(tsn2_re_cap, sizeof *nt);
  if (!nt) tsn2_oom();
  for (uint32_t i = 0; i < tsn2_re_cap; i++) if (tsn2_re_tab[i]) {
    uint32_t j = tsn2_re_hash(tsn2_re_tab[i]->pattern, tsn2_re_tab[i]->flags) & (tsn2_re_cap - 1);
    while (nt[j]) j = (j + 1) & (tsn2_re_cap - 1);
    nt[j] = tsn2_re_tab[i];
  }
  free(tsn2_re_tab); tsn2_re_tab = nt;
}
TSN2_FNS void tsn2_re_names(TsnReCode2 *c, const char *gn, int trailer) {
  int ncap = c->ncap;
  TsnStr2 **names = (TsnStr2 **)tsn2_alloc(TSN2_GK_CONS, (size_t)ncap * sizeof(TsnStr2 *));
  for (int i = 1; i < ncap; i++) { if (*gn) { TsnStr2 *k = tsn2_intern_str(tsn2_str_utf8(gn, strlen(gn))); names[i] = k; tsn2_wb(&names[i]); } gn += strlen(gn) + (size_t)trailer; }
  c->names = names; tsn2_wb(&c->names);
  // one null-prototype root class per capacity, shared by every code (hidden classes are never freed)
  static TsnHC2 *groots[33]; uint32_t cap = (uint32_t)(ncap < 32 ? ncap : 32);
  if (!groots[cap]) groots[cap] = tsn2_hc_newroot(cap, TSN2_K_PLAIN, NULL);
  c->groot = groots[cap];
}
// the code's bytecode. May collect (c is held by the caller's frame).
TSN2_FNS __attribute__((noinline, cold)) void tsn2_re_bc(TsnReCode2 *c) {
  size_t n; char *u = tsn2_re_pattern_utf8(c->pattern, tsn2_re_unicode(c->flags), &n);
  char err[128]; int len = 0;
  // as if sticky first: that bytecode is the pattern alone. It serves when the places where a match can start are known
  // (tsn2_restart.h); otherwise the engine's own search is compiled in.
  uint8_t *bc = lre_compile(&len, err, sizeof err, u, n, c->flags | LRE_FLAG_STICKY, NULL);
  TsnReScan2 *scan = NULL; bool alone = bc && (c->flags & LRE_FLAG_STICKY);   // bc is the pattern alone
  if (bc && !(c->flags & LRE_FLAG_STICKY)) {
    LREFirstSet fs;
    int k = tsn2_lre_start(bc, &fs);
    alone = k != 0;
    if (k >= 2 && (scan = (TsnReScan2 *)malloc(sizeof *scan))) {
      int cnt = 0, last = -1;
      for (int i = 0; i < 256; i++) { scan->ok[i] = i < 128 ? (fs.bits[i >> 6] >> (i & 63)) & 1 : fs.hi != 0; if (scan->ok[i]) { cnt++; last = i; } }
      scan->one = cnt == 1 ? last : -1; scan->at_end = fs.at_end != 0; scan->anch = k == 3;
    } else if (k == 0 || k == 2) { alone = false; lre_realloc(NULL, bc, 0); bc = lre_compile(&len, err, sizeof err, u, n, c->flags, NULL); }
    c->anch = k == 1 || k == 3;
  }
  free(u);
  if (!bc) { char m[200]; snprintf(m, sizeof m, "a regular expression the engine cannot compile (%s)", err); tsn2_unsupported(m); }   // (its syntax was checked)
  // GC: the code, its bytecode and its names array are GC blocks (a dead code leaves the weak cache: tsn2_re_sweep)
  uint8_t *gbc = (uint8_t *)tsn2_alloc(TSN2_GK_RAW, (size_t)len);
  memcpy(gbc, bc, (size_t)len); free(bc);
  int ncap = lre_get_capture_count(gbc);
  const char *gn = lre_get_groupnames(gbc);
  c->ncap = ncap;
  if (gn && !c->names) tsn2_re_names(c, gn, LRE_GROUP_NAME_TRAILER_LEN);
  c->nalloc = lre_get_alloc_count(gbc);
  c->filt = lre_make_filters(gbc); c->scan = scan;
  lre_make_loops(gbc, c->filt);
  c->pre_n = alone ? (uint8_t)tsn2_lre_prefix(gbc, c->pre, &c->pre_ic, TSN2_RE_PRE) : 0;
  c->pre8_ok = 1;
  for (int i = 0; i < c->pre_n; i++) {
    uint32_t v = c->pre[i]; bool ic = (c->pre_ic >> i) & 1;
    // (no unit of 128 .. 255 has an ASCII canonical form, with or without u; an ASCII letter's is its own letter)
    if (v > 255 || (ic && v >= 128)) { c->pre8_ok = 0; break; }
    bool letter = ic && (unsigned)((v | 32) - 'a') <= 25;
    c->pre8_m[i] = letter ? 32 : 0; c->pre8[i] = (uint8_t)(letter ? v | 32 : v);
  }
  if (c->pre_n && c->pre8_ok) tsn2_lre_skip(gbc, c->pre_n, c->anch, &c->skip); else memset(&c->skip, 0, sizeof c->skip);
  c->bc = gbc; tsn2_wb(&c->bc);
}
// what matching needs, made by the first match. May collect.
TSN2_FNS __attribute__((noinline, cold)) void tsn2_re_force_slow(TsnReCode2 *c) {
  if (!c->rx) { tsn2_re_bc(c); return; }
  c->ncap = c->rx->ncap;
  if (c->rx->names) tsn2_re_names(c, c->rx->names, 1);
}
static inline TsnReCode2 *tsn2_re_force(TsnReCode2 *c) { if (__builtin_expect(!c->ncap, 0)) tsn2_re_force_slow(c); return c; }
// (the front's hash)
static inline uint64_t tsn2_re_fhash(const uint8_t *u, uint32_t n, int fl) {   // n >= 8
  uint64_t h = ((uint64_t)n << 8 ^ (uint64_t)fl) * 0x9E3779B97F4A7C15ull, w;
  for (uint32_t i = 0; i + 8 <= n; i += 8) { memcpy(&w, u + i, 8); h = (h ^ w) * 0xff51afd7ed558ccdull; h ^= h >> 32; }
  memcpy(&w, u + n - 8, 8); h = (h ^ w) * 0xff51afd7ed558ccdull;
  return h ^ h >> 31;
}
// the code for (pattern, flags): its syntax is checked here, it is compiled at its first match (tsn2_re_force)
TSN2_FNS TsnReCode2 *tsn2_re_compile(TsnStr2 *pat, int fl) {
  // A program that builds the same pattern text again and again (marked's lexer: one per list item) would intern the new
  // string each time: a hash over every unit, then the table. In front of that, the last codes by content (one-byte
  // patterns): a hash by words and one memcmp.
  uint32_t fo; TsnStr2 *ff = pat->interned ? NULL : tsn2_flat_at(pat, &fo); uint32_t fslot = 0; bool fkey = false;
  if (ff && ff->kind == TSN2_S1 && pat->len >= 8) {
    const uint8_t *u = tsn2_s1p(ff) + fo; uint32_t n = pat->len;
    fslot = (uint32_t)(tsn2_re_fhash(u, n, fl) >> 58); fkey = true;
    TsnReCode2 *c = tsn2_re_front[fslot];
    if (c && c->flags == fl && c->pattern->len == n && c->pattern->kind == TSN2_S1 && !memcmp(tsn2_s1p(c->pattern), u, n)) return c;
  }
  TsnStr2 *p = tsn2_intern_str(pat);
  if (tsn2_re_cap) {
    for (uint32_t j = tsn2_re_hash(p, fl) & (tsn2_re_cap - 1); tsn2_re_tab[j]; j = (j + 1) & (tsn2_re_cap - 1))
      if (tsn2_re_tab[j]->pattern == p && tsn2_re_tab[j]->flags == fl) { if (fkey) tsn2_re_front[fslot] = tsn2_re_tab[j]; return tsn2_re_tab[j]; }
  }
  const TsnRx2 *rx = tsn2_rx_find(p, fl);
  if (!rx) {   // (a pattern with a matcher is well-formed)
    size_t n; char *u = tsn2_re_pattern_utf8(p, tsn2_re_unicode(fl), &n);
    char err[128];
    int bad = lre_check_syntax(err, sizeof err, u, n, fl, NULL);
    free(u);
    if (bad) { tsn2_re_syntax(p, fl, err); return NULL; }   // NULL: SyntaxError raised
  }
  TsnStr2 *source = tsn2_re_escape_source(p);
  TsnReCode2 *c = (TsnReCode2 *)tsn2_alloc(TSN2_GK_CONS, sizeof *c);   // (zeroed: bc NULL)
  c->pattern = p; c->source = source; c->flags = fl; c->rx = rx;
  if (!tsn2_re_cap) tsn2_gc_after_mark(tsn2_re_sweep);
  if (2 * (tsn2_re_n + 1) > tsn2_re_cap) {
    uint32_t nc = tsn2_re_cap ? tsn2_re_cap * 2 : 64; TsnReCode2 **nt = (TsnReCode2 **)calloc(nc, sizeof *nt);
    for (uint32_t i = 0; i < tsn2_re_cap; i++) if (tsn2_re_tab[i]) {
      uint32_t j = tsn2_re_hash(tsn2_re_tab[i]->pattern, tsn2_re_tab[i]->flags) & (nc - 1);
      while (nt[j]) j = (j + 1) & (nc - 1);
      nt[j] = tsn2_re_tab[i];
    }
    free(tsn2_re_tab); tsn2_re_tab = nt; tsn2_re_cap = nc;
  }
  uint32_t j = tsn2_re_hash(p, fl) & (tsn2_re_cap - 1);
  while (tsn2_re_tab[j]) j = (j + 1) & (tsn2_re_cap - 1);
  tsn2_re_tab[j] = c; tsn2_re_n++;
  if (fkey) tsn2_re_front[fslot] = c;
  return c;
}

// ---- objects ----
TSN2_FN TsnV tsn2_re_alloc(TsnObj2 *proto, TsnReCode2 *c) {
  TsnRegExp2 *r = (TsnRegExp2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof *r);
  if (!r) tsn2_oom();
  r->hc = proto == tsn2_regexp_proto ? tsn2_regexp_hc : tsn2_hc_add_a(tsn2_hc_proot(1, TSN2_K_REGEXP, proto), tsn2_k_lastindex, TSN2_A_NOENUM | TSN2_A_NOCONF);
  r->s0 = tsn2_num(0);   // RegExpInitialize: Set(obj, "lastIndex", 0)
  r->code = c;
  return tsn2_ov((TsnObj2 *)r);
}
// lastIndex: position 0 unless the object was reshaped (defineProperty etc.), then the generic path
static inline TsnV tsn2_re_get_li(TsnV rv) {
  TsnObj2 *o = tsn2_o(rv);
  if (o->hc->nkeys && o->hc->keys[0] == tsn2_k_lastindex && !(tsn2_hc_attr(o->hc, 0) & TSN2_A_ACC)) return *tsn2_slot(o, 0);
  return tsn2_getk(rv, tsn2_k_lastindex);
}
// (Set(R, "lastIndex", d, true): a read-only lastIndex throws, else a global match / replace would never end)
static inline void tsn2_re_set_li(TsnV rv, double d) {
  TsnObj2 *o = tsn2_o(rv);
  if (o->hc->nkeys && o->hc->keys[0] == tsn2_k_lastindex && !(tsn2_hc_attr(o->hc, 0) & (TSN2_A_ACC | TSN2_A_RO))) { *tsn2_slot(o, 0) = tsn2_num(d); return; }
  if (o->hc->nkeys && o->hc->keys[0] == tsn2_k_lastindex && (tsn2_hc_attr(o->hc, 0) & (TSN2_A_ACC | TSN2_A_RO)) == TSN2_A_RO) { tsn2_throw_ro_o(tsn2_k_lastindex, o); return; }
  tsn2_setk(rv, tsn2_k_lastindex, tsn2_num(d));
}
TSN2_FN double tsn2_re_tolength(TsnV v) {
  double d = tsn2_toint(v);
  if (d <= 0) return 0;
  return d > 9007199254740991.0 ? 9007199254740991.0 : d;
}
// AdvanceStringIndex
TSN2_FN uint32_t tsn2_re_advance(TsnStr2 *f, double idx, bool unicode) {
  if (idx + 1 >= (double)f->len || !unicode) return (uint32_t)(idx + 1 > 4294967295.0 ? 4294967295.0 : idx + 1);
  uint32_t i = (uint32_t)idx; uint16_t c = tsn2_cu(f, i);
  if (c >= 0xD800 && c <= 0xDBFF) { uint16_t d = tsn2_cu(f, i + 1); if (d >= 0xDC00 && d <= 0xDFFF) return i + 2; }
  return i + 1;
}

// ---- matching ----
// the units of buf (type 0 one-byte, 1 two-byte) from p on can start a match of c (its prefix; true: not known)
static inline bool tsn2_re_pre_ok(const TsnReCode2 *c, const uint8_t *buf, int type, uint32_t p, uint32_t n) {
  if (p + c->pre_n > n) return false;
  if (!type && c->pre8_ok) {
    for (uint32_t i = 0; i < c->pre_n; i++) if ((buf[p + i] | c->pre8_m[i]) != c->pre8[i]) return false;
    return true;
  }
  for (uint32_t i = 0; i < c->pre_n; i++) {
    uint32_t u = type ? ((const uint16_t *)(const void *)buf)[p + i] : buf[p + i], v = c->pre[i];
    if (!((c->pre_ic >> i) & 1)) { if (u != v) return false; continue; }
    if (u == v) continue;   // (v is canonical: its own canonical form)
    if (u >= 0xD800 && u <= 0xDFFF) return true;
    if (u < 128 && v < 128) {   // ASCII: only letters fold, to the canonical form v of the same letter
      if ((u | 32) != (v | 32) || (unsigned)((u | 32) - 'a') > 25) return false;
      continue;
    }
    if ((uint32_t)lre_canonicalize(u, tsn2_re_unicode(c->flags)) != v) return false;
  }
  return true;
}
#ifdef TSN2_RE_PROF
// -DTSN2_RE_PROF: per pattern, the engine's calls, hits, subject units and cycles (rdtsc), printed at exit by cycles
#if defined(__x86_64__)
#include <x86intrin.h>
static inline uint64_t tsn2_re_tsc(void) { return __rdtsc(); }
#elif defined(__aarch64__)
static inline uint64_t tsn2_re_tsc(void) { uint64_t v; __asm__ volatile("mrs %0, cntvct_el0" : "=r"(v)); return v; }
#else
static inline uint64_t tsn2_re_tsc(void) { return tsn2_gc_ns(); }
#endif
typedef struct { TsnReCode2 *c; uint64_t n, hit, units, cyc, pre; } TsnReProf2;
TSN2_VAR TsnReProf2 tsn2_re_prof[4096]; TSN2_VAR int tsn2_re_prof_n;
TSN2_FN int tsn2_re_prof_cmp(const void *a, const void *b) { uint64_t x = ((const TsnReProf2 *)a)->cyc, y = ((const TsnReProf2 *)b)->cyc; return x < y ? 1 : x > y ? -1 : 0; }
TSN2_FN void tsn2_re_prof_dump(void) {
  uint64_t tot = 0; for (int i = 0; i < tsn2_re_prof_n; i++) tot += tsn2_re_prof[i].cyc;
  qsort(tsn2_re_prof, (size_t)tsn2_re_prof_n, sizeof tsn2_re_prof[0], tsn2_re_prof_cmp);
  fprintf(stderr, "re-prof: %d patterns, %.1f Mcycles in the engine\n", tsn2_re_prof_n, (double)tot / 1e6);
  for (int i = 0; i < tsn2_re_prof_n && i < 40; i++) { TsnReProf2 *e = &tsn2_re_prof[i]; char *t = tsn2_str_cstr(e->c->pattern);
    fprintf(stderr, "re-prof %5.1f%% %8llu calls hit %3.0f%% units %5.0f cyc/call %6.0f fl %d pre %d skip %d anch %d scan %d  %.300s\n", 100.0 * (double)e->cyc / (double)tot, (unsigned long long)e->n,
            100.0 * (double)e->hit / (double)e->n, (double)e->units / (double)e->n, (double)e->cyc / (double)e->n, e->c->flags, e->c->pre_n, e->c->skip.n, e->c->anch, e->c->scan != NULL, t); free(t); }
}
TSN2_FN bool tsn2_re_engine_(TsnReCode2 *c, TsnStr2 *f, uint32_t at, int *caps);
TSN2_FN bool tsn2_re_engine(TsnReCode2 *c, TsnStr2 *f, uint32_t at, int *caps) {
  int i = 0; while (i < tsn2_re_prof_n && tsn2_re_prof[i].c != c) i++;
  if (i == tsn2_re_prof_n) { if (i == 4096) return tsn2_re_engine_(c, f, at, caps); if (!i) atexit(tsn2_re_prof_dump); tsn2_re_prof[tsn2_re_prof_n++].c = c; tsn2_gc_root((TsnV *)(void *)&tsn2_re_prof[i].c); }
  uint64_t t0 = tsn2_re_tsc(); bool r = tsn2_re_engine_(c, f, at, caps); TsnReProf2 *e = &tsn2_re_prof[i];
  e->cyc += tsn2_re_tsc() - t0; e->n++; e->hit += r; e->units += f->len - (at < f->len ? at : f->len);
  return r;
}
#define tsn2_re_engine tsn2_re_engine_
#endif
// run the engine on f (tsn2_flat_or_part) from code unit `at`; caps[2i], caps[2i+1] = start / end of capture i (-1: did not participate)
TSN2_FN bool tsn2_re_engine(TsnReCode2 *c, TsnStr2 *f, uint32_t at, int *caps) {
  if (__builtin_expect(!c->bc, 0)) tsn2_re_bc(c);
  uint8_t *sb[64]; uint8_t **cap = c->nalloc <= 64 ? sb : (uint8_t **)malloc(sizeof(uint8_t *) * (size_t)c->nalloc);
  uint32_t off; TsnStr2 *u = tsn2_flat_at(f, &off);
  int type = u->kind == TSN2_S1 ? 0 : 1;
  const uint8_t *buf = (const uint8_t *)u->b + ((size_t)off << type);
  int r = 0;
  // (the prefix is checked before every engine run below: on a one-byte subject the run starts behind it)
  const LRESkip *sk = !type && c->skip.n ? &c->skip : NULL;
  if (c->anch) {   // `^`: a match only at 0; its prefix (inline in c), else the start set, checked first
    const TsnReScan2 *sc;
    // (u: a start inside the surrogate pair at 0 is a start at 0, as the engine does)
    if (at == 1 && type && tsn2_re_unicode(c->flags) && f->len > 1 && (((const uint16_t *)(const void *)buf)[0] & 0xFC00) == 0xD800 &&
        (((const uint16_t *)(const void *)buf)[1] & 0xFC00) == 0xDC00) at = 0;
    if (at || (c->pre_n ? !tsn2_re_pre_ok(c, buf, type, 0, f->len) :
               (sc = c->scan) && !(f->len ? sc->ok[type ? ((const uint16_t *)(const void *)buf)[0] < 256 ? ((const uint16_t *)(const void *)buf)[0] : 255 : buf[0]] : sc->at_end))) r = 0;
    else r = lre_exec_f2(cap, c->bc, buf, 0, (int)f->len, type, NULL, c->filt, sk);
  } else if (!c->scan) r = c->pre_n && !tsn2_re_pre_ok(c, buf, type, at, f->len) ? 0 : lre_exec_f2(cap, c->bc, buf, (int)at, (int)f->len, type, NULL, c->filt, sk);
  else {
    const TsnReScan2 *sc = c->scan; uint32_t n = f->len, p = at;
    bool uni = type && tsn2_re_unicode(c->flags);   // not between the halves of a surrogate pair
    for (;; p++) {
      if (!type) {
        if (sc->one >= 0) { const uint8_t *q = p < n ? (const uint8_t *)memchr(buf + p, sc->one, n - p) : NULL; p = q ? (uint32_t)(q - buf) : n; }
        else while (p < n && !sc->ok[buf[p]]) p++;
      } else {
        const uint16_t *w = (const uint16_t *)(const void *)buf;
        while (p < n && (!sc->ok[w[p] < 256 ? w[p] : 255] || (uni && p > at && (w[p] & 0xFC00) == 0xDC00 && (w[p - 1] & 0xFC00) == 0xD800))) p++;
      }
      if (p >= n && !sc->at_end) break;
      if (c->pre_n && !tsn2_re_pre_ok(c, buf, type, p, n)) { if (p >= n) break; continue; }
      r = lre_exec_f2(cap, c->bc, buf, (int)p, (int)n, type, NULL, c->filt, sk);
      if (r != 0 || p >= n) break;
    }
  }
  if (r < 0) { if (cap != sb) free(cap); tsn2_fatal("RangeError: Maximum call stack size exceeded"); }
  if (r == 1) for (int i = 0; i < 2 * c->ncap; i++) caps[i] = cap[i] ? (int)((cap[i] - buf) >> type) : -1;
  if (cap != sb) free(cap);
  return r == 1;
}
#ifdef TSN2_RE_PROF
#undef tsn2_re_engine
#endif
// RegExp.$1 … $9, lastMatch, leftContext, rightContext, lastParen, input (the legacy static properties): the subject and
// offsets of the last match of any RegExp. Kept only in a program that reads one (TSN2_RELEGACY: src/hir_creq_value.rs
// regexp_legacy lowers such a read to __tsn2_relegacy_get, lir_opt.rs's link set defines it for the whole program), so
// other programs' matches store nothing.
TSN2_VAR TsnStr2 *tsn2_rel_f; TSN2_VAR int tsn2_rel_caps[22]; TSN2_VAR int tsn2_rel_n;   // (captures 0..9, then the last one's offsets)
TSN2_FN void tsn2_rel_save(TsnStr2 *f, const int *caps, int ncap) {
  if (!tsn2_rel_n) tsn2_gc_root((TsnV *)(void *)&tsn2_rel_f);
  tsn2_rel_f = f; tsn2_rel_n = ncap < 10 ? ncap : 10;
  memcpy(tsn2_rel_caps, caps, sizeof(int) * 2 * (size_t)tsn2_rel_n);
  tsn2_rel_caps[20] = ncap > 1 ? caps[2 * ncap - 2] : -1; tsn2_rel_caps[21] = ncap > 1 ? caps[2 * ncap - 1] : -1;
}
// which: 1..9 a capture, 0 lastMatch, 10 leftContext, 11 rightContext, 12 lastParen, 13 input
TSN2_FN TsnV __tsn2_relegacy_get(TsnV which) {
  int w = (int)tsn2_d(which); TsnStr2 *f = tsn2_rel_f; const int *cp = tsn2_rel_caps;
  if (!tsn2_rel_n) return tsn2_sv(tsn2_str_utf8("", 0));
  if (w == 13) return tsn2_sv(f);
  if (w == 10) return tsn2_sv(tsn2_str_part(f, 0, (uint32_t)cp[0]));
  if (w == 11) return tsn2_sv(tsn2_str_part(f, (uint32_t)cp[1], f->len));
  if (w == 12) w = 10;
  else if (w >= tsn2_rel_n) return tsn2_sv(tsn2_str_utf8("", 0));
  if (cp[2 * w] < 0) return tsn2_sv(tsn2_str_utf8("", 0));
  return tsn2_sv(tsn2_str_part(f, (uint32_t)cp[2 * w], (uint32_t)cp[2 * w + 1]));
}
#ifdef TSN2_RELEGACY
#define TSN2_REL_SAVE(ok, f, caps, ncap) do { if (ok) tsn2_rel_save(f, caps, ncap); } while (0)
#else
#define TSN2_REL_SAVE(ok, f, caps, ncap) ((void)0)
#endif
// the compiled matcher when there is one for this subject's encoding, else the engine
TSN2_FN bool tsn2_re_run(TsnReCode2 *c, TsnStr2 *f, uint32_t at, int *caps) {
  const TsnRx2 *x = c->rx; uint32_t off; TsnStr2 *u;
  if (!x || ((u = tsn2_flat_at(f, &off))->kind != TSN2_S1 && !x->f16)) {
    // a `^` pattern on a one-byte subject: its prefix or start set at 0 fails most calls before the engine is entered
    if (c->anch && c->bc && (u = tsn2_flat_at(f, &off))->kind == TSN2_S1) {
      const uint8_t *b = (const uint8_t *)u->b + off; const TsnReScan2 *sc;
      if (at || (c->pre_n ? !tsn2_re_pre_ok(c, b, 0, 0, f->len) : (sc = c->scan) && !(f->len ? sc->ok[b[0]] : sc->at_end))) return false;
    }
    bool ok = tsn2_re_engine(c, f, at, caps);
    TSN2_REL_SAVE(ok, f, caps, c->ncap);
    return ok;
  }
  int r = u->kind == TSN2_S1 ? x->f8((const uint8_t *)u->b + off, (int)at, (int)f->len, caps) : x->f16((const uint16_t *)(const void *)u->b + off, (int)at, (int)f->len, caps);
#ifdef TSN2_VERIFY
  int *e = (int *)malloc(sizeof(int) * 2 * (size_t)c->ncap); bool q = tsn2_re_engine(c, f, at, e);
  if (q != (r != 0) || (q && memcmp(e, caps, sizeof(int) * 2 * (size_t)c->ncap))) {
    tsn2_flush(); fprintf(stderr, "v2: regexp matcher differs from the engine: /%s/ flags %d at %u of \"%s\": %d vs %d", tsn2_str_cstr(c->pattern), c->flags, at, tsn2_str_cstr(f), r, q);
    for (int i = 0; i < 2 * c->ncap; i++) fprintf(stderr, " %d/%d", r ? caps[i] : -2, q ? e[i] : -2);
    fputc('\n', stderr); abort();
  }
  free(e);
#endif
  TSN2_REL_SAVE(r, f, caps, x->ncap);   // (c->ncap is 0 until tsn2_re_force)
  return r != 0;
}
#ifdef TSN2_VERIFY
// (tsn2p_rxd_run: the matcher called directly on f (tsn2_flat_or_part, one-byte) from 0, its answer r and offsets)
TSN2_FN void tsn2_rxd_check(TsnV re, TsnStr2 *f, int r, const int *caps) {
  TsnReCode2 *c = tsn2_re_force(tsn2_re(re)->code);
  int *e = (int *)malloc(sizeof(int) * 2 * (size_t)c->ncap); bool q = tsn2_re_engine(c, f, 0, e);
  if (q != (r != 0) || (q && memcmp(e, caps, sizeof(int) * 2 * (size_t)c->ncap))) {
    tsn2_flush(); fprintf(stderr, "v2: regexp matcher (direct) differs from the engine: /%s/ flags %d of \"%s\": %d vs %d\n", tsn2_str_cstr(c->pattern), c->flags, tsn2_str_cstr(f), r, q); abort();
  }
  free(e);
}
#endif
// RegExpBuiltinExec up to the match: lastIndex read / written per spec; true with caps filled on a match
TSN2_FN bool tsn2_re_exec_raw(TsnV rv, TsnStr2 *f, int *caps) {
  TsnReCode2 *c = tsn2_re_force(tsn2_re(rv)->code);
  TsnV lv = tsn2_re_get_li(rv);
  bool gs = (c->flags & (LRE_FLAG_GLOBAL | LRE_FLAG_STICKY)) != 0;
  double li = !gs && tsn2_isnum(lv) ? 0 : tsn2_re_tolength(lv);   // (ToLength of a number has no effect to see)
  if (!gs) li = 0;
  if (li > f->len || !tsn2_re_run(c, f, (uint32_t)li, caps)) { if (gs) tsn2_re_set_li(rv, 0); return false; }
  if (gs) { tsn2_re_set_li(rv, caps[1]); if (tsn2_pend) return false; }
  return true;
}
// The loops of a global match / replace over one string, where no code runs between the matches: when lastIndex is rx's own
// writable data property (as made), its values in between cannot be seen, so the position stays in a local and lastIndex is
// written once at the end (0: the failing RegExpBuiltinExec's write). Otherwise every step reads and writes it (exec_raw).
static inline bool tsn2_re_li_plain(TsnV rx) {
  TsnObj2 *o = tsn2_o(rx);
  return o->hc->nkeys && o->hc->keys[0] == tsn2_k_lastindex && !(tsn2_hc_attr(o->hc, 0) & (TSN2_A_ACC | TSN2_A_RO));
}
// a RegExp as RegExp.prototype's instances are made (tsn2_re_alloc; a literal site's shared one): lastIndex in slot 0 as
// its own writable data property, no other own key, RegExp.prototype above
static inline bool tsn2_re_std(TsnV rx) { TsnHC2 *h = tsn2_o(rx)->hc; return h == tsn2_regexp_hc || h == tsn2_regexp_hc_sh; }
// the next match from *li (a global RegExp, plain lastIndex); *li moves past it as RegExpBuiltinExec + AdvanceStringIndex would
static inline bool tsn2_re_next_local(TsnReCode2 *c, TsnStr2 *f, uint32_t *li, int *caps, bool full) {
  if (*li > f->len || !tsn2_re_run(c, f, *li, caps)) return false;
  *li = caps[0] == caps[1] ? tsn2_re_advance(f, (double)caps[1], full) : (uint32_t)caps[1];
  return true;
}
static inline TsnV tsn2_re_capv(TsnStr2 *f, const int *caps, int i) { return caps[2 * i] < 0 ? TSN2_UNDEF : tsn2_sv(tsn2_str_part(f, (uint32_t)caps[2 * i], (uint32_t)caps[2 * i + 1])); }
// the groups object of a match (undefined without named groups); pairs: the indices variant ([start, end] arrays); vals: NULL or
// the captures' values already made (vals[i]: capture i, as tsn2_re_capv)
TSN2_FN TsnV tsn2_re_groups(TsnReCode2 *c, TsnStr2 *f, const int *caps, bool pairs, const TsnV *vals) {
  if (!c->names) return TSN2_UNDEF;
  if (!pairs && c->ghc) {   // the names in order into the slots of the class they make
    TsnObj2 *g = tsn2_obj_alloc(c->ghc); uint32_t j = 0;
    for (uint32_t q = 0; q < c->ghc->nkeys; q++) g->s[q] = TSN2_UNDEF;
    for (int i = 1; i < c->ncap; i++) if (c->names[i]) { TsnV v = vals ? vals[i] : tsn2_re_capv(f, caps, i); g->s[j] = v; tsn2_wb(&g->s[j]); j++; }
    return tsn2_ov(g);
  }
  TsnObj2 *g = tsn2_obj_alloc(c->groot); bool dup = false; uint32_t nn = 0;
  for (int i = 1; i < c->ncap; i++) {
    TsnStr2 *k = c->names[i];
    if (!k) continue;
    TsnV v = caps[2 * i] < 0 ? TSN2_UNDEF : pairs ? tsn2_new_arr(2, (TsnV[]){ tsn2_num(caps[2 * i]), tsn2_num(caps[2 * i + 1]) }) : vals ? vals[i] : tsn2_re_capv(f, caps, i);
    int j = tsn2_hc_find(g->hc, k); nn++;
    if (j < 0) tsn2_obj_addkey_p(g, k, v);
    else { dup = true; if (v != TSN2_UNDEF) { *tsn2_slot(g, (uint32_t)j) = v; tsn2_wb(tsn2_slot(g, (uint32_t)j)); } }   // duplicate names: the participating group wins
  }
  if (!pairs && !dup && g->hc->nkeys == nn && nn <= g->hc->cap && !(g->hc->oflags & (TSN2_HC_NOEXT | TSN2_HC_PROTO))) c->ghc = g->hc;   // (classes are never freed, like groot)
  return tsn2_ov(g);
}
// the match result array (RegExpBuiltinExec steps 20–34); the class of a new array and of one with index, input and groups
TSN2_VAR TsnHC2 *tsn2_re_res_from; TSN2_VAR TsnHC2 *tsn2_re_res_hc;
TSN2_FN TsnV tsn2_re_result(TsnReCode2 *c, TsnStr2 *f, const int *caps) {
  TsnV sv[16]; TsnV *v = c->ncap <= 16 ? sv : (TsnV *)malloc(sizeof(TsnV) * (size_t)c->ncap);
  for (int i = 0; i < c->ncap; i++) v[i] = TSN2_UNDEF;
  TSN2_TMP_ROOTS(v, (size_t)c->ncap);   // the captured strings made so far, while the next ones are allocated
  for (int i = 0; i < c->ncap; i++) v[i] = tsn2_re_capv(f, caps, i);
  TsnV a = tsn2_new_arr((uint32_t)c->ncap, v);
  TsnV gr = tsn2_re_groups(c, f, caps, false, v);   // (the array's strings: no second substring per named group)
  if (v != sv) free(v);
  TsnObj2 *o = tsn2_o(a);
  if (__builtin_expect(tsn2_re_res_hc && o->hc == tsn2_re_res_from, 1)) {   // what the three below make
    TsnV *ovf = (TsnV *)tsn2_alloc(TSN2_GK_VALS, sizeof(TsnV) * 4);   // index, input, groups and one more (more: tsn2_obj_addkey doubles it)
    ovf[0] = tsn2_num(caps[0]); ovf[1] = tsn2_sv(f); ovf[2] = gr;
    o->s[0] = (TsnV)(uintptr_t)ovf; tsn2_wb(&o->s[0]); o->hc = tsn2_re_res_hc;
  } else {
    TsnHC2 *from = o->hc;
    tsn2_obj_addkey_p(o, tsn2_k_index, tsn2_num(caps[0]));
    tsn2_obj_addkey_p(o, tsn2_k_input, tsn2_sv(f));
    tsn2_obj_addkey_p(o, tsn2_k_groups, gr);
    if (from->cap == 1 && from->nkeys == 0) { tsn2_re_res_from = from; tsn2_re_res_hc = o->hc; }
  }
  if (c->flags & LRE_FLAG_INDICES) {
    TsnV ind = tsn2_new_arr(0, NULL);
    for (int i = 0; i < c->ncap; i++) tsn2_arr_push1(ind, caps[2 * i] < 0 ? TSN2_UNDEF : tsn2_new_arr(2, (TsnV[]){ tsn2_num(caps[2 * i]), tsn2_num(caps[2 * i + 1]) }));
    tsn2_obj_addkey_p(tsn2_o(ind), tsn2_k_groups, tsn2_re_groups(c, f, caps, true, NULL));
    tsn2_obj_addkey_p(o, tsn2_k_indices, ind);
  }
  return a;
}
TSN2_FN int *tsn2_re_caps(TsnReCode2 *c, int *sb, int nsb) { return 2 * c->ncap <= nsb ? sb : (int *)malloc(sizeof(int) * 2 * (size_t)c->ncap); }
// RegExpBuiltinExec: the result array or null
TSN2_FN TsnV tsn2_re_exec(TsnV rv, TsnStr2 *f) {
  TsnReCode2 *c = tsn2_re_force(tsn2_re(rv)->code); int sb[32]; int *caps = tsn2_re_caps(c, sb, 32);
  TsnV r = tsn2_re_exec_raw(rv, f, caps) ? tsn2_re_result(c, f, caps) : TSN2_NULL;
  if (caps != sb) free(caps);
  return r;
}

// ---- constructor ----
TSN2_FN void tsn2_re_bad_flags(TsnStr2 *fs) {   // raises SyntaxError (callers return)
  char *s = tsn2_str_cstr(fs); size_t n = strlen(s) + 64; char *m = (char *)malloc(n);
  snprintf(m, n, "Invalid flags supplied to RegExp constructor '%s'", s);
  tsn2_raise(3 /* TSN2_E_SYNTAX */, m); free(m); free(s);
}
// RegExpCreate / RegExpInitialize with a pattern and flags value (undefined → "")
TSN2_FN TsnV tsn2_re_create(TsnObj2 *proto, TsnV pv, TsnV fv) {
  TsnStr2 *p = pv == TSN2_UNDEF ? tsn2_iname("") : tsn2_tostr_s(pv);
  if (tsn2_pend) return TSN2_UNDEF;
  TsnStr2 *fs = fv == TSN2_UNDEF ? tsn2_iname("") : tsn2_tostr_s(fv);
  if (tsn2_pend) return TSN2_UNDEF;
  int fl = tsn2_re_parse_flags(fs);
  if (fl < 0) { tsn2_re_bad_flags(fs); return TSN2_UNDEF; }
  TsnReCode2 *c = tsn2_re_compile(p, fl); if (!c) return TSN2_UNDEF;
  return tsn2_re_alloc(proto, c);
}
TSN2_FN TsnV tsn2_re_construct(TsnV pattern, TsnV flags, TsnV nt) {
  TsnObj2 *proto = tsn2_proto_from_ctor(nt, tsn2_regexp_proto);
  if (tsn2_isregexp(pattern)) {
    TsnReCode2 *c = tsn2_re(pattern)->code;
    if (flags == TSN2_UNDEF) return tsn2_re_alloc(proto, c);
    return tsn2_re_create(proto, tsn2_sv(c->pattern), flags);
  }
  return tsn2_re_create(proto, pattern, flags);
}
TSN2_NATIVE(tsn2_regexp_call) {
  (void)t;
  TsnV p = TSN2_ARG(0), fl = TSN2_ARG(1), nt = tsn2_ov((TsnObj2 *)self_);
  // RegExp(re) without new and without flags returns re itself when re.constructor is RegExp
  if (tsn2_isregexp(p) && fl == TSN2_UNDEF && tsn2_getk(p, tsn2_k_constructor) == nt) return p;
  return tsn2_re_construct(p, fl, nt);
}
TSN2_FN TsnV tsn2_regexp_construct(struct TsnFn2 *self_, int argc, const TsnV *argv, TsnV nt) {
  (void)self_; return tsn2_re_construct(TSN2_ARG(0), TSN2_ARG(1), nt);
}
TSN2_FN void tsn2_regexp_init(void);
TSN2_FN TsnV tsn2_regexp_lit(TsnRegLit2 *site, TsnStr2 *source, const char *flags) {
  if (!site->code) {
    if (!tsn2_regexp_proto) tsn2_regexp_init();   // defensive: the library init normally ran already
    int fl = tsn2_re_parse_flags(tsn2_cstr1(flags));
    if (fl < 0) { tsn2_re_bad_flags(tsn2_cstr1(flags)); return TSN2_UNDEF; }   // (the checker rejects these literals first)
    site->code = tsn2_re_compile(source, fl);
    if (!site->code) return TSN2_UNDEF;
  }
  return tsn2_re_alloc(tsn2_regexp_proto, site->code);
}
// A literal whose only use is the pattern of String.prototype.replace / replaceAll / match / search called directly
// (lir_opt.rs re_shared): the runtime only reads it and nothing keeps it, so the site's one object serves every evaluation,
// with lastIndex 0 as a new one has (its own writable data property: nothing could reshape it).
TSN2_FN TsnV tsn2_regexp_lit1(TsnRegLit2 *site, TsnStr2 *source, const char *flags) {
  TsnV v = site->obj;
  if (__builtin_expect(tsn2_isobj(v), 1)) { tsn2_re(v)->s0 = tsn2_num(0); return v; }
  v = tsn2_regexp_lit(site, source, flags);
  if (!tsn2_isobj(v)) return v;
  tsn2_o(v)->hc = tsn2_regexp_hc_sh;
  site->obj = v; tsn2_gc_root(&site->obj);
  return v;
}
// the method call of a receiver that is not a string, whose pattern argument argv[0] is a shared literal: the user method
// gets a new object (out of line: the sites stay the size of a plain tsn2p_callm)
TSN2_FN TsnV tsn2p_callm_o(TsnV o, TsnStr2 *k, TsnPIC2 **cp, int argc, const TsnV *argv);
TSN2_FN __attribute__((noinline, cold)) TsnV tsn2p_callm_ru(TsnV o, TsnStr2 *k, TsnPIC2 **cp, int argc, const TsnV *argv) {
  TsnV a[8]; int n = argc < 8 ? argc : 8;
  memcpy(a, argv, sizeof(TsnV) * (size_t)n);
  TsnV v = a[0];
  if (tsn2_isobj(v) && tsn2_o(v)->hc == tsn2_regexp_hc_sh) a[0] = tsn2_re_alloc(tsn2_regexp_proto, tsn2_re(v)->code);
  return tsn2p_callm_o(o, k, cp, argc, argc <= 8 ? a : argv);
}
// (lir_opt.rs CallNativeS `+u`: tsn2_cold.h's tsn2p_ns_str, the other branch through tsn2p_callm_ru)
static inline __attribute__((always_inline)) TsnV tsn2p_ns_stru(TsnCode2 f, TsnV o, TsnStr2 *k, TsnPIC2 **cp, int argc, const TsnV *argv) {
  return tsn2_isstr(o) ? f(NULL, o, argc, argv) : tsn2p_callm_ru(o, k, cp, argc, argv);
}
TSN2_FN __attribute__((noinline)) TsnV tsn2p_ns_stru_o(TsnCode2 f, TsnV o, TsnStr2 *k, TsnPIC2 **cp, int argc, const TsnV *argv) { return tsn2p_ns_stru(f, o, k, cp, argc, argv); }


// ---- RegExp.prototype ----
TSN2_FN TsnV tsn2_this_re(TsnV t, const char *m) {
  if (!tsn2_isregexp(t)) {
    char *ts = tsn2_isobj(t) ? strdup("#<Object>") : tsn2_str_cstr(tsn2_tostr_s(t));
    size_t n = strlen(ts) + strlen(m) + 80; char *b = (char *)malloc(n);
    snprintf(b, n, "Method RegExp.prototype.%s called on incompatible receiver %s", m, ts);
    tsn2_throw_type_r("%s", b); free(b); free(ts);
    return TSN2_UNDEF;   // callers return
  }
  return t;
}
// a RegExp of RegExp.prototype with no own key but lastIndex (src/predict_natives.rs re_direct_maybe: exec / test called
// as the natives when RegExp.prototype's are pinned)
// (or a literal site's shared object, the receiver of exec / test there: lir_opt.rs re_shared)
static inline bool tsn2_isregexp0(TsnV v) { return tsn2_isobj(v) && (tsn2_o(v)->hc == tsn2_regexp_hc || tsn2_o(v)->hc == tsn2_regexp_hc_sh); }
// exec / test of a RegExp as made (tsn2_isregexp0) on a string: no receiver / ToString steps; neither global nor sticky
// and a number in lastIndex: nothing of the object is read or written (ToLength of a number has no effect to see) and the
// match starts at 0, so the call is the matcher alone (c: its code, used at least once: ncap is known)
#define TSN2_RE_LEAN(c) (argc > 0 && tsn2_isregexp0(t) && tsn2_isstr(argv[0]) && ((c) = tsn2_re(t)->code)->ncap && (c)->ncap <= 16)
#define TSN2_RE_STATELESS(c) (!((c)->flags & (LRE_FLAG_GLOBAL | LRE_FLAG_STICKY)) && tsn2_isnum(tsn2_re(t)->s0))
TSN2_NATIVE(tsn2_rep_exec) {
  TSN2_UNUSED; TsnReCode2 *c;
  if (__builtin_expect(TSN2_RE_LEAN(c), 1)) {
    int caps[32]; TsnStr2 *f = tsn2_flat_or_part(tsn2_s(argv[0]));
    return (TSN2_RE_STATELESS(c) ? tsn2_re_run(c, f, 0, caps) : tsn2_re_exec_raw(t, f, caps)) ? tsn2_re_result(c, f, caps) : TSN2_NULL;
  }
  TsnV r = tsn2_this_re(t, "exec"); if (r == TSN2_UNDEF) return r; return tsn2_re_exec(r, tsn2_flat_or_part(tsn2_tostr_s(TSN2_ARG(0))));
}
// RegExp.prototype.test (22.2.6.16): RegExpExec runs the receiver's `exec` when it is not the built-in one (a subclass's, an
// own one); tsn2_rep_test0 is the built-in exec's path (the compiled code calls it directly on a plain RegExp when
// RegExp.prototype.exec and .test are pinned: src/predict_natives.rs re_direct_maybe)
TSN2_NATIVE(tsn2_rep_test0);
TSN2_NATIVE(tsn2_rep_test) {
  if (tsn2_isobj(t)) {
    TsnV ex = tsn2_getc(t, "exec");
    if (tsn2_pend) return TSN2_UNDEF;
    if (tsn2_isfn(ex) && ((TsnFn2 *)tsn2_o(ex))->code != tsn2_rep_exec) {
      TsnV s = tsn2_sv(tsn2_tostr_s(TSN2_ARG(0)));
      if (tsn2_pend) return TSN2_UNDEF;
      TsnV m = tsn2_call(ex, t, 1, &s);
      if (tsn2_pend) return TSN2_UNDEF;
      if (m != TSN2_NULL && !tsn2_isobj(m)) { tsn2_throw_type_r("%s", "RegExp exec method returned something other than an Object or null"); return TSN2_UNDEF; }
      return tsn2_bool(m != TSN2_NULL);
    }
  }
  return tsn2_rep_test0(self_, t, argc, argv);
}
TSN2_NATIVE(tsn2_rep_test0) {
  TSN2_UNUSED; TsnReCode2 *c0;
  if (__builtin_expect(TSN2_RE_LEAN(c0), 1)) {
    int caps[32]; TsnStr2 *f = tsn2_flat_or_part(tsn2_s(argv[0]));
    return tsn2_bool(TSN2_RE_STATELESS(c0) ? tsn2_re_run(c0, f, 0, caps) : tsn2_re_exec_raw(t, f, caps));
  }
  TsnV r = tsn2_this_re(t, "exec"); if (r == TSN2_UNDEF) return r; TsnStr2 *f = tsn2_flat_or_part(tsn2_tostr_s(TSN2_ARG(0)));
  TsnReCode2 *c = tsn2_re_force(tsn2_re(r)->code); int sb[32]; int *caps = tsn2_re_caps(c, sb, 32);
  bool ok = tsn2_re_exec_raw(r, f, caps);
  if (caps != sb) free(caps);
  return tsn2_bool(ok);
}
TSN2_NATIVE(tsn2_rep_tostring) {
  TSN2_UNUSED;
  if (!tsn2_isobj(t)) { tsn2_raise_type_v("Method RegExp.prototype.toString called on incompatible receiver ", t, "", false); return TSN2_UNDEF; }
  // spec: "/" + ToString(Get(R, "source")) + "/" + ToString(Get(R, "flags"))
  TsnStr2 *src = tsn2_tostr_s(tsn2_getc(t, "source")), *fl = tsn2_tostr_s(tsn2_getc(t, "flags")), *sl = tsn2_iname("/");
  return tsn2_sv(tsn2_str_cat(tsn2_str_cat(tsn2_str_cat(sl, src), sl), fl));
}
// flag getters: the RegExp.prototype object itself reads undefined (source: "(?:)")
TSN2_FN TsnV tsn2_re_flag_get(TsnV t, int bit, const char *name) {
  if (tsn2_isregexp(t)) return tsn2_bool((tsn2_re(t)->code->flags & bit) != 0);
  if (tsn2_isobj(t) && tsn2_o(t) == tsn2_regexp_proto) return TSN2_UNDEF;
  char b[160]; snprintf(b, sizeof b, "RegExp.prototype.%s getter called on non-RegExp object", name);
  tsn2_throw_type_r("%s", b);
  return TSN2_UNDEF;
}
#define TSN2_RE_FLAG_GETTER(fn, bit, name) TSN2_NATIVE(fn) { TSN2_UNUSED; return tsn2_re_flag_get(t, bit, name); }
TSN2_RE_FLAG_GETTER(tsn2_rep_hasindices, LRE_FLAG_INDICES, "hasIndices")
TSN2_RE_FLAG_GETTER(tsn2_rep_global, LRE_FLAG_GLOBAL, "global")
TSN2_RE_FLAG_GETTER(tsn2_rep_ignorecase, LRE_FLAG_IGNORECASE, "ignoreCase")
TSN2_RE_FLAG_GETTER(tsn2_rep_multiline, LRE_FLAG_MULTILINE, "multiline")
TSN2_RE_FLAG_GETTER(tsn2_rep_dotall, LRE_FLAG_DOTALL, "dotAll")
TSN2_RE_FLAG_GETTER(tsn2_rep_unicode, LRE_FLAG_UNICODE, "unicode")
TSN2_RE_FLAG_GETTER(tsn2_rep_unicodesets, LRE_FLAG_UNICODE_SETS, "unicodeSets")
TSN2_RE_FLAG_GETTER(tsn2_rep_sticky, LRE_FLAG_STICKY, "sticky")
TSN2_NATIVE(tsn2_rep_source) {
  TSN2_UNUSED;
  if (tsn2_isregexp(t)) return tsn2_sv(tsn2_re(t)->code->source);
  if (tsn2_isobj(t) && tsn2_o(t) == tsn2_regexp_proto) return tsn2_cs("(?:)");
  tsn2_throw_type_r("%s", "RegExp.prototype.source getter called on non-RegExp object");
  return TSN2_UNDEF;
}
// get flags: generic over the flag properties (spec 22.2.6.4)
TSN2_NATIVE(tsn2_rep_flags) {
  TSN2_UNUSED;
  if (!tsn2_isobj(t)) { tsn2_raise_type_v("RegExp.prototype.flags getter called on non-object ", t, "", false); return TSN2_UNDEF; }
  if (tsn2_isregexp(t) && tsn2_o(t)->hc->proto == tsn2_regexp_proto) return tsn2_sv(tsn2_re_flags_str(tsn2_re(t)->code->flags));
  static const char *props[] = { "hasIndices", "global", "ignoreCase", "multiline", "dotAll", "unicode", "unicodeSets", "sticky" };
  static const char letters[] = "dgimsuvy";
  char b[9]; int n = 0;
  for (int i = 0; i < 8; i++) if (tsn2_truthy(tsn2_getc(t, props[i]))) b[n++] = letters[i];
  return tsn2_sv(tsn2_intern(b, (size_t)n));
}
// String(re) / flags string of a RegExp whose flags getter is the built-in one
TSN2_FN TsnStr2 *tsn2_re_flags_of(TsnV rx) {
  if (tsn2_o(rx)->hc->proto == tsn2_regexp_proto) return tsn2_re_flags_str(tsn2_re(rx)->code->flags);
  return tsn2_tostr_s(tsn2_getc(rx, "flags"));
}
TSN2_FN bool tsn2_str_has_unit(TsnStr2 *s, uint16_t c);
// the flags g, u and v of rx (flags_of) as LRE_FLAG_ bits; u stands for u or v
TSN2_FN int tsn2_re_gu(TsnV rx) {
  int fl;
  if (__builtin_expect(tsn2_o(rx)->hc->proto == tsn2_regexp_proto, 1)) fl = tsn2_re(rx)->code->flags;
  else {
    TsnStr2 *f = tsn2_re_flags_of(rx); if (tsn2_pend) return 0;
    fl = (tsn2_str_has_unit(f, 'g') ? LRE_FLAG_GLOBAL : 0) | (tsn2_str_has_unit(f, 'u') || tsn2_str_has_unit(f, 'v') ? LRE_FLAG_UNICODE : 0);
  }
  return (fl & LRE_FLAG_GLOBAL) | (fl & (LRE_FLAG_UNICODE | LRE_FLAG_UNICODE_SETS) ? LRE_FLAG_UNICODE : 0);
}
// append units a..e of the flat string f
static inline void tsn2_sb_sub(TsnSB2 *b, TsnStr2 *f, uint32_t a, uint32_t e) {
  if (a >= e) return;
  if (f->kind == TSN2_S1) tsn2_sb_ascii(b, (const char *)tsn2_s1p(f) + a, e - a); else tsn2_sb_units(b, tsn2_s2p(f) + a, e - a);
}
TSN2_FN bool tsn2_str_has_unit(TsnStr2 *s, uint16_t c) { s = tsn2_flat(s); for (uint32_t i = 0; i < s->len; i++) if (tsn2_cu(s, i) == c) return true; return false; }

// ---- String.prototype paths ----
// a RegExp from a non-RegExp argument (RegExpCreate(arg, flags))
TSN2_FN TsnV tsn2_re_from(TsnV re, const char *flags) {
  if (tsn2_isregexp(re)) return re;
  return tsn2_re_create(tsn2_regexp_proto, re, flags ? tsn2_cs(flags) : TSN2_UNDEF);
}
// ---- a receiver with its own `exec` (an own property, a subclass's method): the spec's RegExpExec through it ----
// These paths (and @@split / @@matchAll's below) run only for a receiver that is not a RegExp as made: the callers test
// tsn2_re_std inline, everything else is out of line and compiled for size (TSN2_RE_SPEC).
#define TSN2_RE_SPEC __attribute__((cold, noinline))
// The receiver's exec when it is not the built-in one (RegExp as made: never), else undefined.
TSN2_FN TSN2_RE_SPEC TsnV tsn2_re_user_exec(TsnV rx) {
  if (__builtin_expect(tsn2_re_std(rx), 1)) return TSN2_UNDEF;
  TsnV ex = tsn2_getc(rx, "exec"); if (tsn2_pend) return TSN2_UNDEF;
  if (tsn2_iscallable(ex) && !(tsn2_isfn(ex) && ((TsnFn2 *)tsn2_o(ex))->code == tsn2_rep_exec)) return ex;
  return TSN2_UNDEF;
}
// RegExpExec (22.2.7.1): `exec` read again at every call; the built-in one when it is not callable
TSN2_FN TSN2_RE_SPEC TsnV tsn2_re_exec_spec(TsnV rx, TsnStr2 *S) {
  TsnV ex = tsn2_getc(rx, "exec"); if (tsn2_pend) return TSN2_UNDEF;
  if (tsn2_iscallable(ex) && !(tsn2_isfn(ex) && ((TsnFn2 *)tsn2_o(ex))->code == tsn2_rep_exec)) {
    TsnV sv = tsn2_sv(S), m = tsn2_call(ex, rx, 1, &sv); if (tsn2_pend) return TSN2_UNDEF;
    if (m != TSN2_NULL && !tsn2_isobj(m)) { tsn2_throw_type_r("%s", "RegExp exec method returned something other than an Object or null"); return TSN2_UNDEF; }
    return m;
  }
  return tsn2_re_exec(rx, S);
}
// the empty-match step of the global loops: lastIndex = AdvanceStringIndex(S, ToLength(lastIndex), full)
static inline void tsn2_re_spec_step(TsnV rx, TsnStr2 *S, bool full) {
  TsnV li = tsn2_getk(rx, tsn2_k_lastindex); if (tsn2_pend) return;
  double d = tsn2_re_tolength(li); if (tsn2_pend) return;
  tsn2_setk(rx, tsn2_k_lastindex, tsn2_num(d < 4294967295.0 ? (double)tsn2_re_advance(S, d, full) : d + 1));
}
// The RegExpExec loop of @@match / @@replace / @@matchAll: the results in order (strs: ToString of each one's [0] instead,
// for @@match); a non-global one stops at the first result. lastIndex is advanced after an empty match of a global one.
TSN2_FN TSN2_RE_SPEC TsnV tsn2_re_spec_all(TsnV rx, TsnStr2 *S, bool global, bool full, bool strs) {
  TsnV a = tsn2_new_arr(0, NULL);
  for (;;) {
    TsnV r = tsn2_re_exec_spec(rx, S); if (tsn2_pend) return TSN2_UNDEF;
    if (r == TSN2_NULL) return a;
    if (!global) { tsn2_arr_push1(a, r); return a; }
    TsnStr2 *m = tsn2_tostr_s(tsn2_get_elem(r, tsn2_num(0))); if (tsn2_pend) return TSN2_UNDEF;
    tsn2_arr_push1(a, strs ? tsn2_sv(m) : r);
    if (m->len == 0) { tsn2_re_spec_step(rx, S, full); if (tsn2_pend) return TSN2_UNDEF; }
  }
}
// the `flags` property's string (as the spec reads it); *g: it has g, *full: u or v
TSN2_FN TSN2_RE_SPEC TsnStr2 *tsn2_re_spec_flags(TsnV rx, bool *g, bool *full) {
  TsnStr2 *fl = tsn2_tostr_s(tsn2_getc(rx, "flags")); if (tsn2_pend) return NULL;
  *g = tsn2_str_has_unit(fl, 'g'); *full = tsn2_str_has_unit(fl, 'u') || tsn2_str_has_unit(fl, 'v');
  return fl;
}
// RegExp.prototype[@@match] through RegExpExec (flags from the `flags` property, as the spec reads them)
TSN2_FN TSN2_RE_SPEC TsnV tsn2_re_match_spec(TsnStr2 *S, TsnV rx) {
  bool global, full;
  if (!tsn2_re_spec_flags(rx, &global, &full)) return TSN2_UNDEF;
  if (!global) return tsn2_re_exec_spec(rx, S);
  tsn2_setk(rx, tsn2_k_lastindex, tsn2_num(0)); if (tsn2_pend) return TSN2_UNDEF;
  TsnV a = tsn2_re_spec_all(rx, S, true, full, true); if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_arr(a)->len ? a : TSN2_NULL;
}
// GetSubstitution (22.1.3.19.1) from a match result's values: matched, position, the captures cv[0..m) (undefined or
// strings), groups (undefined or an object); S and rep flat
TSN2_FN TSN2_RE_SPEC void tsn2_re_subst_v(TsnSB2 *b, TsnStr2 *matched, TsnStr2 *S, uint32_t pos, TsnV cv, int m, TsnV groups, TsnStr2 *rep) {
  uint32_t tail = pos + matched->len < S->len ? pos + matched->len : S->len;
  for (uint32_t i = 0; i < rep->len; i++) {
    uint16_t ch = tsn2_cu(rep, i);
    if (ch != '$' || i + 1 >= rep->len) { tsn2_sb_unit(b, ch); continue; }
    uint16_t d = tsn2_cu(rep, i + 1);
    if (d == '$') { tsn2_sb_unit(b, '$'); i++; continue; }
    if (d == '&') { tsn2_sb_str(b, matched); i++; continue; }
    if (d == '`') { tsn2_sb_sub(b, S, 0, pos < S->len ? pos : S->len); i++; continue; }
    if (d == '\'') { tsn2_sb_sub(b, S, tail, S->len); i++; continue; }
    if (d >= '0' && d <= '9') {
      int dc = (i + 2 < rep->len && tsn2_cu(rep, i + 2) >= '0' && tsn2_cu(rep, i + 2) <= '9') ? 2 : 1;
      int idx = dc == 2 ? (d - '0') * 10 + (tsn2_cu(rep, i + 2) - '0') : d - '0';
      if (idx > m && dc == 2) { dc = 1; idx = d - '0'; }
      if (idx >= 1 && idx <= m) { TsnV c = tsn2_get_elem(cv, tsn2_num(idx - 1)); if (c != TSN2_UNDEF) tsn2_sb_str(b, tsn2_s(c)); }
      else { for (int k = 0; k <= dc; k++) tsn2_sb_unit(b, tsn2_cu(rep, i + (uint32_t)k)); }
      i += (uint32_t)dc;
      continue;
    }
    if (d == '<' && groups != TSN2_UNDEF) {
      uint32_t gt = i + 2; while (gt < rep->len && tsn2_cu(rep, gt) != '>') gt++;
      if (gt < rep->len) {
        TsnV c = tsn2_getk(groups, tsn2_intern_str(tsn2_str_sub(rep, i + 2, gt))); if (tsn2_pend) return;
        if (c != TSN2_UNDEF) { TsnStr2 *cs = tsn2_tostr_s(c); if (tsn2_pend) return; tsn2_sb_str(b, cs); }
        i = gt;
        continue;
      }
    }
    tsn2_sb_unit(b, '$');
  }
}
// RegExp.prototype[@@replace] (22.2.6.11) through RegExpExec: every step the spec takes, in its order (S flat)
TSN2_FN TSN2_RE_SPEC TsnV tsn2_re_replace_spec(TsnStr2 *S, TsnV rx, TsnV repl) {
  bool fn = tsn2_iscallable(repl);
  TsnStr2 *rep = fn ? NULL : tsn2_flat(tsn2_tostr_s(repl)); if (tsn2_pend) return TSN2_UNDEF;
  bool global, full;
  if (!tsn2_re_spec_flags(rx, &global, &full)) return TSN2_UNDEF;
  if (global) { tsn2_setk(rx, tsn2_k_lastindex, tsn2_num(0)); if (tsn2_pend) return TSN2_UNDEF; }
  TsnV results = tsn2_re_spec_all(rx, S, global, full, false); if (tsn2_pend) return TSN2_UNDEF;
  TsnSB2 b = {0}; uint32_t next = 0, nres = tsn2_arr(results)->len;
  for (uint32_t k = 0; k < nres; k++) {
    TsnV r = tsn2_get_elem(results, tsn2_num(k));
    double nc = tsn2_re_tolength(tsn2_getc(r, "length")); if (tsn2_pend) goto fail;
    int m = nc > 1 ? (nc - 1 > 65535 ? 65535 : (int)(nc - 1)) : 0;
    TsnStr2 *matched = tsn2_tostr_s(tsn2_get_elem(r, tsn2_num(0))); if (tsn2_pend) goto fail;
    TsnV mv = tsn2_sv(matched); (void)mv;
    double pd = tsn2_tonum(tsn2_getk(r, tsn2_k_index)); if (tsn2_pend) goto fail;
    pd = pd != pd ? 0 : trunc(pd);
    uint32_t pos = pd < 0 ? 0 : pd > S->len ? S->len : (uint32_t)pd;
    TsnV cv = tsn2_new_arr(0, NULL);
    for (int i = 1; i <= m; i++) {
      TsnV c = tsn2_get_elem(r, tsn2_num(i)); if (tsn2_pend) goto fail;
      if (c != TSN2_UNDEF) { c = tsn2_sv(tsn2_tostr_s(c)); if (tsn2_pend) goto fail; }
      tsn2_arr_push1(cv, c);
    }
    TsnV groups = tsn2_getk(r, tsn2_k_groups); if (tsn2_pend) goto fail;
    TsnStr2 *replacement;
    if (fn) {
      int n = 0; TsnV *args = (TsnV *)calloc((size_t)m + 4, sizeof(TsnV));
      TSN2_TMP_ROOTS(args, (size_t)m + 4);
      args[n++] = mv;
      for (int i = 0; i < m; i++) args[n++] = tsn2_get_elem(cv, tsn2_num(i));
      args[n++] = tsn2_num(pos); args[n++] = tsn2_sv(S);
      if (groups != TSN2_UNDEF) args[n++] = groups;
      TsnV rv = tsn2_call(repl, TSN2_UNDEF, n, args);
      replacement = tsn2_pend ? NULL : tsn2_tostr_s(rv);
      free(args);
      if (tsn2_pend) goto fail;
    } else {
      if (groups == TSN2_NULL) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); goto fail; }
      TsnSB2 rb = {0};
      tsn2_re_subst_v(&rb, matched, S, pos, cv, m, groups, rep);
      replacement = tsn2_sb_done(&rb);
      if (tsn2_pend) goto fail;
    }
    if (pos >= next) {
      tsn2_sb_sub(&b, S, next, pos);
      tsn2_sb_str(&b, replacement);
      next = pos + matched->len;
    }
  }
  if (next < S->len) tsn2_sb_sub(&b, S, next, S->len);
  return tsn2_sv(tsn2_sb_done(&b));
fail:
  tsn2_sb_done(&b);
  return TSN2_UNDEF;
}
// RegExp.prototype[@@match]
TSN2_FN TsnV tsn2_regexp_str_match(TsnV s, TsnV re) {
  TsnStr2 *f = tsn2_flat_or_part(tsn2_tostr_s(s)); TsnV rx = tsn2_re_from(re, NULL); if (tsn2_pend) return TSN2_UNDEF;
  if (__builtin_expect(!tsn2_re_std(rx), 0)) { TsnV ex = tsn2_re_user_exec(rx); if (tsn2_pend) return TSN2_UNDEF; if (ex != TSN2_UNDEF) return tsn2_re_match_spec(tsn2_flat(f), rx); }
  int fl = tsn2_re_gu(rx);
  if (!(fl & LRE_FLAG_GLOBAL)) {
    TsnReCode2 *c = tsn2_re(rx)->code;
    if (tsn2_re_std(rx) && c->ncap && c->ncap <= 16 && !(c->flags & LRE_FLAG_STICKY) && tsn2_isnum(tsn2_re(rx)->s0)) {   // (as tsn2_rep_exec)
      int caps[32];
      return tsn2_re_run(c, f, 0, caps) ? tsn2_re_result(c, f, caps) : TSN2_NULL;
    }
    return tsn2_re_exec(rx, f);
  }
  f = tsn2_flat(f);
  bool full = (fl & LRE_FLAG_UNICODE) != 0;
  tsn2_re_set_li(rx, 0);
  TsnReCode2 *c = tsn2_re_force(tsn2_re(rx)->code); int sb[32]; int *caps = tsn2_re_caps(c, sb, 32);
  TsnV a = tsn2_new_arr(0, NULL); uint32_t n = 0;
  if (tsn2_re_li_plain(rx)) {
    uint32_t li = 0;
    while (tsn2_re_next_local(c, f, &li, caps, full)) { tsn2_arr_push1(a, tsn2_re_capv(f, caps, 0)); n++; }
    tsn2_re_set_li(rx, 0);
  } else
  while (tsn2_re_exec_raw(rx, f, caps)) {
    tsn2_arr_push1(a, tsn2_re_capv(f, caps, 0)); n++;
    if (caps[0] == caps[1]) tsn2_re_set_li(rx, tsn2_re_advance(f, tsn2_re_tolength(tsn2_re_get_li(rx)), full));
  }
  if (caps != sb) free(caps);
  return n ? a : TSN2_NULL;
}
// RegExp.prototype[@@search]
TSN2_FN TsnV tsn2_regexp_str_search(TsnV s, TsnV re) {
  TsnStr2 *f = tsn2_flat(tsn2_tostr_s(s)); TsnV rx = tsn2_re_from(re, NULL); if (tsn2_pend) return TSN2_UNDEF;
  TsnV prev = tsn2_re_get_li(rx);
  bool prev0 = tsn2_isnum(prev) && tsn2_d(prev) == 0 && !signbit(tsn2_d(prev));
  if (!prev0) tsn2_re_set_li(rx, 0);
  TsnReCode2 *c = tsn2_re_force(tsn2_re(rx)->code); int sb[32]; int *caps = tsn2_re_caps(c, sb, 32);
  TsnV ex = tsn2_re_std(rx) ? TSN2_UNDEF : tsn2_re_user_exec(rx); if (tsn2_pend) { if (caps != sb) free(caps); return TSN2_UNDEF; }
  TsnV ur = TSN2_NULL;   // (RegExpExec through a user exec: its result's `index`)
  bool ok = ex == TSN2_UNDEF ? tsn2_re_exec_raw(rx, f, caps) : (ur = tsn2_re_exec_spec(rx, f)) != TSN2_NULL;
  if (tsn2_pend) { if (caps != sb) free(caps); return TSN2_UNDEF; }
  TsnV cur = tsn2_re_get_li(rx);
  // SameValue(currentLastIndex, previousLastIndex)
  bool same = tsn2_isnum(cur) && tsn2_isnum(prev) ? (tsn2_d(cur) == tsn2_d(prev) ? signbit(tsn2_d(cur)) == signbit(tsn2_d(prev)) : (tsn2_d(cur) != tsn2_d(cur) && tsn2_d(prev) != tsn2_d(prev))) : tsn2_stricteq(cur, prev);
  if (!same) tsn2_setk(rx, tsn2_k_lastindex, prev);
  TsnV r = ex != TSN2_UNDEF ? (ok ? tsn2_getk(ur, tsn2_k_index) : tsn2_num(-1)) : tsn2_num(ok ? caps[0] : -1);
  if (caps != sb) free(caps);
  return r;
}
// GetSubstitution (ECMA-262 22.1.3.19.1) of the match caps of c in the flat string S, appended to b: the captures are copied
// from S by their offsets (no substring, no groups object: `$<name>` reads what that object would hold, the participating
// group of that name). rep is flat.
TSN2_FN void tsn2_re_subst(TsnSB2 *b, TsnReCode2 *c, TsnStr2 *S, const int *caps, TsnStr2 *rep) {
  int m = c->ncap - 1; uint32_t pos = (uint32_t)caps[0], end = (uint32_t)caps[1];
  for (uint32_t i = 0; i < rep->len; i++) {
    uint16_t ch = tsn2_cu(rep, i);
    if (ch != '$' || i + 1 >= rep->len) { tsn2_sb_unit(b, ch); continue; }
    uint16_t d = tsn2_cu(rep, i + 1);
    if (d == '$') { tsn2_sb_unit(b, '$'); i++; continue; }
    if (d == '&') { tsn2_sb_sub(b, S, pos, end); i++; continue; }
    if (d == '`') { tsn2_sb_sub(b, S, 0, pos); i++; continue; }
    if (d == '\'') { tsn2_sb_sub(b, S, end, S->len); i++; continue; }
    if (d >= '0' && d <= '9') {
      int dc = (i + 2 < rep->len && tsn2_cu(rep, i + 2) >= '0' && tsn2_cu(rep, i + 2) <= '9') ? 2 : 1;
      int idx = dc == 2 ? (d - '0') * 10 + (tsn2_cu(rep, i + 2) - '0') : d - '0';
      if (idx > m && dc == 2) { dc = 1; idx = d - '0'; }
      if (idx >= 1 && idx <= m) { if (caps[2 * idx] >= 0) tsn2_sb_sub(b, S, (uint32_t)caps[2 * idx], (uint32_t)caps[2 * idx + 1]); }
      else { for (int k = 0; k <= dc; k++) tsn2_sb_unit(b, tsn2_cu(rep, i + (uint32_t)k)); }
      i += (uint32_t)dc;
      continue;
    }
    if (d == '<' && c->names) {
      uint32_t gt = i + 2; while (gt < rep->len && tsn2_cu(rep, gt) != '>') gt++;
      if (gt < rep->len) {
        TsnStr2 *name = tsn2_intern_str(tsn2_str_sub(rep, i + 2, gt));
        for (int k = 1; k <= m; k++) if (c->names[k] == name && caps[2 * k] >= 0) { tsn2_sb_sub(b, S, (uint32_t)caps[2 * k], (uint32_t)caps[2 * k + 1]); break; }
        i = gt;
        continue;
      }
    }
    tsn2_sb_unit(b, '$');
  }
}
// replace with a string (rep) on the flat string S: no code runs between the matches or after them; each is appended as it is
// found. Where lastIndex is rx's own writable data property its values in between cannot be seen (tsn2_re_next_local); a
// RegExp that is neither global nor sticky with a number there reads and writes nothing of it.
// first: NULL, or the first match, already found (from 0, where `local` below holds: tsn2p_rxd_replace)
TSN2_FN TsnV tsn2_re_replace_str1(TsnStr2 *S, TsnV rx, TsnReCode2 *c, TsnStr2 *rep, bool global, bool full, const int *first) {
  int sb[32]; int *caps = tsn2_re_caps(c, sb, 32);
  TsnSB2 b = {0}; uint32_t next = 0, li = 0, nres = 0; bool subst = false, got = first != NULL;
  bool local = got || (tsn2_re_li_plain(rx) && (global || (!(c->flags & LRE_FLAG_STICKY) && tsn2_isnum(tsn2_re_get_li(rx)))));
  if (got) { memcpy(caps, first, sizeof(int) * 2 * (size_t)c->ncap); li = caps[0] == caps[1] ? tsn2_re_advance(S, (double)caps[1], full) : (uint32_t)caps[1]; }
  while (got || (local ? tsn2_re_next_local(c, S, &li, caps, full) : tsn2_re_exec_raw(rx, S, caps))) {
    got = false;
    if (!nres++) {
      rep = tsn2_flat(rep);
      subst = rep->kind == TSN2_S1 ? memchr(tsn2_s1p(rep), '$', rep->len) != NULL : tsn2_str_has_unit(rep, '$');
      tsn2_sb_grow(&b, (size_t)S->len + rep->len);
    }
    if ((uint32_t)caps[0] >= next) {
      tsn2_sb_sub(&b, S, next, (uint32_t)caps[0]);
      if (subst) tsn2_re_subst(&b, c, S, caps, rep); else tsn2_sb_sub(&b, rep, 0, rep->len);
      next = (uint32_t)caps[1];
    }
    if (!global) break;
    if (!local && caps[0] == caps[1]) tsn2_re_set_li(rx, tsn2_re_advance(S, tsn2_re_tolength(tsn2_re_get_li(rx)), full));
  }
  if (local && global) tsn2_re_set_li(rx, 0);   // (its slot: inline only in a RegExp as made)
  if (caps != sb) free(caps);
  if (!nres) return tsn2_sv(S);
  tsn2_sb_sub(&b, S, next, S->len);
  return tsn2_sv(tsn2_sb_done(&b));
}
TSN2_FN TsnV tsn2_re_replace_str(TsnStr2 *S, TsnV rx, TsnReCode2 *c, TsnStr2 *rep, bool global, bool full) { return tsn2_re_replace_str1(S, rx, c, rep, global, full, NULL); }
// Append n bytes to a 1-byte replacement output buffer (stack buffer sbuf, promoted to heap on overflow).
typedef struct { char *out; size_t len, cap; char *sbuf; } TsnRe1Buf;
TSN2_FN __attribute__((noinline)) void tsn2_re1_put(TsnRe1Buf *b, const void *src, size_t n) {
  if (!n) return;
  size_t need = b->len + n;
  if (__builtin_expect(need > b->cap, 0)) {
    size_t nc = b->cap * 2;
    while (nc < need) nc *= 2;
    char *p = (char *)(b->out == b->sbuf ? malloc(nc) : realloc(b->out, nc));
    if (!p) tsn2_oom();
    if (b->out == b->sbuf && b->len) memcpy(p, b->sbuf, b->len);
    b->out = p; b->cap = nc;
  }
  memcpy(b->out + b->len, src, n);
  b->len = need;
}
static inline void tsn2_re1_put_fast(TsnRe1Buf *b, const void *src, size_t n) {
  if (!n) return;
  size_t need = b->len + n;
  if (__builtin_expect(need <= b->cap, 1)) { tsn2_cat_cpy(b->out + b->len, (const char *)src, (uint32_t)n); b->len = need; return; }
  tsn2_re1_put(b, src, n);
}
// 1-byte GetSubstitution (ECMA-262 22.1.3.19.1) without named groups (x->names == NULL).
TSN2_FN __attribute__((noinline)) void tsn2_re1_subst(TsnRe1Buf *b, const uint8_t *sb, uint32_t slen, const int *caps, int m, const uint8_t *rb, uint32_t rlen) {
  uint32_t pos = (uint32_t)caps[0], end = (uint32_t)caps[1];
  for (uint32_t i = 0; i < rlen; i++) {
    uint8_t ch = rb[i];
    if (ch != '$' || i + 1 >= rlen) { tsn2_re1_put(b, &ch, 1); continue; }
    uint8_t d = rb[i + 1];
    if (d == '$') { tsn2_re1_put(b, "$", 1); i++; continue; }
    if (d == '&') { tsn2_re1_put(b, sb + pos, end - pos); i++; continue; }
    if (d == '`') { tsn2_re1_put(b, sb, pos); i++; continue; }
    if (d == '\'') { tsn2_re1_put(b, sb + end, slen - end); i++; continue; }
    if (d >= '0' && d <= '9') {
      int dc = (i + 2 < rlen && rb[i + 2] >= '0' && rb[i + 2] <= '9') ? 2 : 1;
      int idx = dc == 2 ? (d - '0') * 10 + (rb[i + 2] - '0') : d - '0';
      if (idx > m && dc == 2) { dc = 1; idx = d - '0'; }
      if (idx >= 1 && idx <= m) { if (caps[2 * idx] >= 0) tsn2_re1_put(b, sb + caps[2 * idx], (size_t)(caps[2 * idx + 1] - caps[2 * idx])); }
      else tsn2_re1_put(b, rb + i, (size_t)dc + 1);
      i += (uint32_t)dc;
      continue;
    }
    tsn2_re1_put(b, "$", 1);
  }
}
// (tsn2p_rxd_replace: the subject f (tsn2_flat_or_part), the RegExp as made, its first match in first)
// Keeps using the compiled 1-byte matcher x->f8 for subsequent global matches and builds 1-byte results in a stack
// buffer (no tsn2_re_force, no tsn2_re_run, no malloc/free TsnSB2) whenever replacement is 1-byte and pattern has no
// named capture groups or sticky flag.
TSN2_FN __attribute__((noinline)) TsnV tsn2_re_replace_first(TsnStr2 *f, TsnV re, TsnV repv, const int *first) {
  const TsnRx2 *x = tsn2_re(re)->code->rx;
  if (__builtin_expect(x != NULL && x->f8 != NULL && x->ncap <= 16 && !(x->flags & LRE_FLAG_STICKY), 1)) {
    uint32_t soff, roff;
    TsnStr2 *su = tsn2_flat_at(f, &soff);
    TsnStr2 *rep = tsn2_s(repv);
    TsnStr2 *ru = tsn2_flat_at(rep, &roff);
    if (__builtin_expect(su->kind == TSN2_S1 && ru->kind == TSN2_S1, 1)) {
      const uint8_t *rb = tsn2_s1p(ru) + roff;
      uint32_t rlen = rep->len;
      bool subst = memchr(rb, '$', rlen) != NULL;
      if (__builtin_expect(!subst || !x->names, 1)) {
        const uint8_t *sb = tsn2_s1p(su) + soff;
        uint32_t slen = f->len;
        bool global = (x->flags & LRE_FLAG_GLOBAL) != 0;
        int caps[32];
        memcpy(caps, first, sizeof(int) * 2 * (size_t)x->ncap);
        char sbuf[512];
        TsnRe1Buf b = { sbuf, 0, sizeof sbuf, sbuf };
        uint32_t next = 0, li = 0;
        bool got = true;
        int m = x->ncap - 1;
        while (got || (li <= slen && x->f8(sb, (int)li, (int)slen, caps))) {
          if (!got) {
#ifdef TSN2_VERIFY
            TsnReCode2 *vc = tsn2_re_force(tsn2_re(re)->code);
            int ec[32]; bool eq = tsn2_re_engine(vc, f, li, ec);
            if (!eq || memcmp(caps, ec, sizeof(int) * 2 * (size_t)x->ncap)) { fprintf(stderr, "tsn2 VERIFY: compiled matcher mismatch in replace_first\n"); abort(); }
#endif
            TSN2_REL_SAVE(1, f, caps, x->ncap);
          }
          got = false;
          if ((uint32_t)caps[0] >= next) {
            tsn2_re1_put_fast(&b, sb + next, (uint32_t)caps[0] - next);
            if (subst) tsn2_re1_subst(&b, sb, slen, caps, m, rb, rlen);
            else tsn2_re1_put_fast(&b, rb, rlen);
            next = (uint32_t)caps[1];
          }
          if (!global) break;
          li = (uint32_t)caps[1] + (caps[0] == caps[1] ? 1u : 0u);
        }
        if (global) tsn2_re(re)->s0 = tsn2_num(0);
        tsn2_re1_put_fast(&b, sb + next, slen - next);
        TsnStr2 *res = tsn2_str1(b.out, b.len);
        if (b.out != sbuf) free(b.out);
        return tsn2_sv(res);
      }
    }
  }
  TsnReCode2 *c = tsn2_re_force(tsn2_re(re)->code); bool global = (c->flags & LRE_FLAG_GLOBAL) != 0;
  return tsn2_re_replace_str1(tsn2_flat(f), re, c, tsn2_s(repv), global, global && tsn2_re_unicode(c->flags), first);
}
// (tsn2p_rxd_subj: a string that is not a flat one-byte one)
TSN2_FN __attribute__((noinline)) TsnStr2 *tsn2_rxd_subj_slow(TsnStr2 *s, const uint8_t **b) {
  TsnStr2 *f = tsn2_flat_or_part(s); uint32_t off; TsnStr2 *u = tsn2_flat_at(f, &off);
  if (u->kind != TSN2_S1) return NULL;
  *b = tsn2_s1p(u) + off; return f;
}
// tsn2p_rxd_exec_c / _match_c: the offsets of the match the marker tsn2_rxc_v stands for (read right behind the call, before
// any other match), and capture k / the groups object of it (s: the string matched)
TSN2_VAR int tsn2_rxc_caps[32]; TSN2_VAR TsnV tsn2_rxc_v;
TSN2_FN __attribute__((noinline)) TsnV tsn2_rxc_groupsv(TsnV re, TsnV s) { return tsn2_re_groups(tsn2_re_force(tsn2_re(re)->code), tsn2_flat_or_part(tsn2_s(s)), tsn2_rxc_caps, false, NULL); }
TSN2_FN __attribute__((noinline)) TsnV tsn2_rxc_capv(TsnV s, int k) { return tsn2_re_capv(tsn2_flat_or_part(tsn2_s(s)), tsn2_rxc_caps, k); }
// (tsn2p_rxd_exec / _match: the result of the match in caps)
TSN2_FN __attribute__((noinline)) TsnV tsn2_re_result_first(TsnV re, TsnStr2 *f, const int *caps) { return tsn2_re_result(tsn2_re_force(tsn2_re(re)->code), f, caps); }
// RegExp.prototype[@@replace]; all: String.prototype.replaceAll (the RegExp must be global)
TSN2_FN TsnV tsn2_regexp_str_replace(TsnV s, TsnV re, TsnV repl, bool all) {
  if (tsn2_isstr(s) && tsn2_isstr(repl) && tsn2_isobj(re) && tsn2_re_std(re)) {   // a RegExp as made: its flags are its code's
    TsnReCode2 *c = tsn2_re(re)->code; bool global = (c->flags & LRE_FLAG_GLOBAL) != 0;
    if (global || !all) {
      if (global) tsn2_re(re)->s0 = tsn2_num(0);
      return tsn2_re_replace_str(tsn2_flat(tsn2_s(s)), re, tsn2_re_force(c), tsn2_s(repl), global, global && tsn2_re_unicode(c->flags));
    }
  }
  TsnStr2 *S = tsn2_flat(tsn2_tostr_s(s)); TsnV rx = tsn2_re_from(re, NULL); if (tsn2_pend) return TSN2_UNDEF;
  if (all && !(tsn2_re_gu(rx) & LRE_FLAG_GLOBAL)) { tsn2_throw_type_r("%s", "String.prototype.replaceAll called with a non-global RegExp argument"); return TSN2_UNDEF; }
  if (__builtin_expect(!tsn2_re_std(rx), 0)) { TsnV ex = tsn2_re_user_exec(rx); if (tsn2_pend) return TSN2_UNDEF; if (ex != TSN2_UNDEF) return tsn2_re_replace_spec(S, rx, repl); }
  bool fn = tsn2_iscallable(repl);
  TsnStr2 *rep = fn ? NULL : tsn2_tostr_s(repl);
  int fl = tsn2_re_gu(rx);
  bool global = (fl & LRE_FLAG_GLOBAL) != 0, full = global && (fl & LRE_FLAG_UNICODE);
  if (global) tsn2_re_set_li(rx, 0);
  TsnReCode2 *c = tsn2_re_force(tsn2_re(rx)->code); int nc = 2 * c->ncap;
  if (!fn) return tsn2_re_replace_str(S, rx, c, rep, global, full);
  int *all_caps = NULL; uint32_t nres = 0, capres = 0;
  int sb[32]; int *caps = tsn2_re_caps(c, sb, 32);
  bool local = global && tsn2_re_li_plain(rx); uint32_t li = 0;
  while (local ? tsn2_re_next_local(c, S, &li, caps, full) : tsn2_re_exec_raw(rx, S, caps)) {
    if (nres == capres) { capres = capres ? capres * 2 : 4; all_caps = (int *)realloc(all_caps, sizeof(int) * (size_t)nc * capres); }
    memcpy(all_caps + (size_t)nc * nres++, caps, sizeof(int) * (size_t)nc);
    if (!global) break;
    if (local) continue;
    if (caps[0] == caps[1]) tsn2_re_set_li(rx, tsn2_re_advance(S, tsn2_re_tolength(tsn2_re_get_li(rx)), full));
  }
  if (local) tsn2_re_set_li(rx, 0);   // (before the replacer runs: it may read it)
  if (caps != sb) free(caps);
  if (!nres) return tsn2_sv(S);
  TsnSB2 b = {0}; uint32_t next = 0; int m = c->ncap - 1;
  TsnV *args = (TsnV *)calloc((size_t)(c->ncap + 3), sizeof(TsnV));
  TSN2_TMP_ROOTS(args, (size_t)(c->ncap + 3));
  for (uint32_t r = 0; r < nres; r++) {
    const int *cp = all_caps + (size_t)nc * r;
    uint32_t pos = (uint32_t)cp[0];
    TsnStr2 *matched = tsn2_str_part(S, (uint32_t)cp[0], (uint32_t)cp[1]);
    for (int i = 1; i <= m; i++) args[i] = tsn2_re_capv(S, cp, i);
    TsnV groups = tsn2_re_groups(c, S, cp, false, args);   // (args[i]: capture i)
    int n = 0; args[n++] = tsn2_sv(matched); n += m;
    args[n++] = tsn2_num(pos); args[n++] = tsn2_sv(S);
    if (groups != TSN2_UNDEF) args[n++] = groups;
    TsnStr2 *replacement = tsn2_tostr_s(tsn2_call(repl, TSN2_UNDEF, n, args));
    if (pos >= next) {
      tsn2_sb_sub(&b, S, next, pos);
      tsn2_sb_str(&b, replacement);
      next = pos + matched->len;
    }
  }
  tsn2_sb_sub(&b, S, next, S->len);
  free(args); free(all_caps);
  return tsn2_sv(tsn2_sb_done(&b));
}
// RegExp.prototype[@@split] on a RegExp as made (or a splitter the spec path made): the engine over rx's own code. The spec
// matches a sticky copy at each position q; a non-sticky search from q finds the same first match position (and the same
// match there), so the engine's own scan is used unless the pattern is sticky.
TSN2_FN TsnV tsn2_re_split_core(TsnStr2 *S, TsnV rx, uint32_t lim) {
  bool full = (tsn2_re_gu(rx) & LRE_FLAG_UNICODE) != 0;
  TsnReCode2 *c = tsn2_re_force(tsn2_re(rx)->code);
  TsnV a = tsn2_new_arr(0, NULL);
  if (lim == 0) return a;
  int sb[32]; int *caps = tsn2_re_caps(c, sb, 32);
  bool sticky = (c->flags & LRE_FLAG_STICKY) != 0;
  uint32_t size = S->len;
  if (size == 0) {
    if (!tsn2_re_run(c, S, 0, caps)) tsn2_arr_push1(a, tsn2_sv(S));
    if (caps != sb) free(caps);
    return a;
  }
  uint32_t p = 0, q = 0;
  while (q < size) {
    if (!tsn2_re_run(c, S, q, caps)) { if (!sticky) break; q = tsn2_re_advance(S, q, full); continue; }
    uint32_t z = (uint32_t)caps[0], e = (uint32_t)caps[1];
    if (z >= size) break;
    if (e > size) e = size;
    if (e == p) { q = tsn2_re_advance(S, z, full); continue; }
    tsn2_arr_push1(a, tsn2_sv(tsn2_str_part(S, p, z)));
    if (tsn2_arr(a)->len == lim) goto out;
    p = e;
    for (int i = 1; i < c->ncap; i++) {
      tsn2_arr_push1(a, tsn2_re_capv(S, caps, i));
      if (tsn2_arr(a)->len == lim) goto out;
    }
    q = p;
  }
  tsn2_arr_push1(a, tsn2_sv(tsn2_str_part(S, p, size)));
out:
  if (caps != sb) free(caps);
  return a;
}
// ---- @@split / @@matchAll of a RegExp that is not as made (a subclass's instance, own keys): the spec's steps ----
TSN2_VAR TsnStr2 *tsn2_k_symsplit, *tsn2_k_symmatchall, *tsn2_k_symspecies;
// SpeciesConstructor(rx, %RegExp%) (7.3.22)
TSN2_FN TSN2_RE_SPEC TsnV tsn2_re_species(TsnV rx) {
  TsnV C = tsn2_getk(rx, tsn2_k_constructor); if (tsn2_pend) return TSN2_UNDEF;
  if (C == TSN2_UNDEF) return tsn2_regexp_ctor_v;
  if (!tsn2_isobj(C)) { tsn2_throw_type_r("%s", "The .constructor property is not an object"); return TSN2_UNDEF; }
  TsnV sp = tsn2_getk(C, tsn2_k_symspecies); if (tsn2_pend) return TSN2_UNDEF;
  if (sp == TSN2_UNDEF || sp == TSN2_NULL) return tsn2_regexp_ctor_v;
  if (!tsn2_isctor(sp)) { tsn2_throw_type_r("%s", "object.constructor[Symbol.species] is not a constructor"); return TSN2_UNDEF; }
  return sp;
}
// Construct(C, «rx, flags») of @@split / @@matchAll: C from tsn2_re_species, flags its `flags` property's string
TSN2_FN TSN2_RE_SPEC TsnV tsn2_re_species_new(TsnV rx, TsnV C, TsnStr2 *flags) {
  TsnV args[2] = { rx, tsn2_sv(flags) };
  return tsn2_construct(C, 2, args, C, tsn2_iname("RegExp"));
}
// RegExp.prototype[@@split] (22.2.6.14) through the species constructor and RegExpExec, in the spec's order (S flat)
TSN2_FN TSN2_RE_SPEC TsnV tsn2_re_split_spec(TsnStr2 *S, TsnV rx, TsnV limit) {
  TsnV C = tsn2_re_species(rx); if (tsn2_pend) return TSN2_UNDEF;
  TsnStr2 *fl = tsn2_tostr_s(tsn2_getc(rx, "flags")); if (tsn2_pend) return TSN2_UNDEF;
  bool full = tsn2_str_has_unit(fl, 'u') || tsn2_str_has_unit(fl, 'v');
  TsnStr2 *nf = tsn2_str_has_unit(fl, 'y') ? fl : tsn2_str_cat(fl, tsn2_iname("y"));
  TsnV sp = tsn2_re_species_new(rx, C, nf); if (tsn2_pend) return TSN2_UNDEF;
  uint32_t lim = limit == TSN2_UNDEF ? 0xFFFFFFFFu : tsn2_touint32(tsn2_tonum(limit)); if (tsn2_pend) return TSN2_UNDEF;
  if (tsn2_isregexp0(sp)) return tsn2_re_split_core(S, sp, lim);   // a RegExp as made: its exec is the built-in one
  TsnV a = tsn2_new_arr(0, NULL);
  if (lim == 0) return a;
  uint32_t size = S->len;
  if (size == 0) {
    TsnV z = tsn2_re_exec_spec(sp, S); if (tsn2_pend) return TSN2_UNDEF;
    if (z == TSN2_NULL) tsn2_arr_push1(a, tsn2_sv(S));
    return a;
  }
  uint32_t p = 0, q = 0;
  while (q < size) {
    tsn2_setk(sp, tsn2_k_lastindex, tsn2_num(q)); if (tsn2_pend) return TSN2_UNDEF;
    TsnV z = tsn2_re_exec_spec(sp, S); if (tsn2_pend) return TSN2_UNDEF;
    if (z == TSN2_NULL) { q = tsn2_re_advance(S, q, full); continue; }
    double ed = tsn2_re_tolength(tsn2_getk(sp, tsn2_k_lastindex)); if (tsn2_pend) return TSN2_UNDEF;
    uint32_t e = ed < size ? (uint32_t)ed : size;
    if (e == p) { q = tsn2_re_advance(S, q, full); continue; }
    tsn2_arr_push1(a, tsn2_sv(tsn2_str_part(S, p, q)));
    if (tsn2_arr(a)->len == lim) return a;
    p = e;
    double nc = tsn2_re_tolength(tsn2_getc(z, "length")); if (tsn2_pend) return TSN2_UNDEF;
    for (double i = 1; i < nc; i++) {
      TsnV v = tsn2_get_elem(z, tsn2_num(i)); if (tsn2_pend) return TSN2_UNDEF;
      tsn2_arr_push1(a, v);
      if (tsn2_arr(a)->len == lim) return a;
    }
    q = p;
  }
  tsn2_arr_push1(a, tsn2_sv(tsn2_str_part(S, p, size)));
  return a;
}
TSN2_FN TsnV tsn2_regexp_str_split(TsnV s, TsnV re, TsnV limit) {
  TsnStr2 *S = tsn2_flat(tsn2_tostr_s(s)); TsnV rx = tsn2_re_from(re, NULL); if (tsn2_pend) return TSN2_UNDEF;
  if (__builtin_expect(!tsn2_re_std(rx), 0)) return tsn2_re_split_spec(S, rx, limit);
  uint32_t lim = limit == TSN2_UNDEF ? 0xFFFFFFFFu : tsn2_touint32(tsn2_tonum(limit));
  return tsn2_re_split_core(S, rx, lim);
}
// RegExp.prototype[@@matchAll] (22.2.6.9) of a RegExp that is not as made: matcher = new C(R, flags) for C its species
// constructor, R's lastIndex, then RegExpExec on the matcher. The matches are collected eagerly, as in the built-in path
// below (the RegExp String Iterator's steps, but all of them at the call: an exec with effects runs before the first next()).
TSN2_FN TSN2_RE_SPEC TsnV tsn2_re_matchall_spec(TsnStr2 *S, TsnV R) {
  TsnV C = tsn2_re_species(R); if (tsn2_pend) return TSN2_UNDEF;
  TsnStr2 *fl = tsn2_tostr_s(tsn2_getc(R, "flags")); if (tsn2_pend) return TSN2_UNDEF;
  TsnV m = tsn2_re_species_new(R, C, fl); if (tsn2_pend) return TSN2_UNDEF;
  double li = tsn2_re_tolength(tsn2_getk(R, tsn2_k_lastindex)); if (tsn2_pend) return TSN2_UNDEF;
  tsn2_setk(m, tsn2_k_lastindex, tsn2_num(li)); if (tsn2_pend) return TSN2_UNDEF;
  bool global = tsn2_str_has_unit(fl, 'g'), full = tsn2_str_has_unit(fl, 'u') || tsn2_str_has_unit(fl, 'v');
  TsnV rs = tsn2_re_spec_all(m, S, global, full, false); if (tsn2_pend) return TSN2_UNDEF;
  struct TsnColl2 *set = tsn2_coll_new(false, tsn2_set_proto);
  for (uint32_t i = 0, n = tsn2_arr(rs)->len; i < n; i++) tsn2_coll_add(set, tsn2_get_elem(rs, tsn2_num(i)), TSN2_UNDEF);
  return tsn2_coll_reiter(set);
}
// RegExp.prototype[@@matchAll] on a RegExp as made: the matches collected eagerly (the matcher is a private copy and strings
// are immutable, so nothing observable runs in between) into a Set whose values iterator is the result
TSN2_FN TsnV tsn2_re_matchall_core(TsnStr2 *S, TsnV rx) {
  // matcher = new RegExp(R, flags) with R's lastIndex
  TsnStr2 *flags = tsn2_re_flags_of(rx);
  int fl = tsn2_re_parse_flags(flags);
  if (fl < 0) { tsn2_re_bad_flags(flags); return TSN2_UNDEF; }
  TsnReCode2 *c = fl == tsn2_re(rx)->code->flags ? tsn2_re(rx)->code : tsn2_re_compile(tsn2_re(rx)->code->pattern, fl);
  if (!c) return TSN2_UNDEF;
  tsn2_re_force(c);
  TsnV m = tsn2_re_alloc(tsn2_regexp_proto, c);
  tsn2_re_set_li(m, tsn2_re_tolength(tsn2_re_get_li(rx)));
  bool global = (fl & LRE_FLAG_GLOBAL) != 0, full = tsn2_re_unicode(fl);
  struct TsnColl2 *set = tsn2_coll_new(false, tsn2_set_proto);
  int sb[32]; int *caps = tsn2_re_caps(c, sb, 32);
  while (tsn2_re_exec_raw(m, S, caps)) {
    tsn2_coll_add(set, tsn2_re_result(c, S, caps), TSN2_UNDEF);
    if (!global) break;
    if (caps[0] == caps[1]) tsn2_re_set_li(m, tsn2_re_advance(S, tsn2_re_tolength(tsn2_re_get_li(m)), full));
  }
  if (caps != sb) free(caps);
  return tsn2_coll_reiter(set);
}
// String.prototype.matchAll with a RegExp (or the RegExp made from its argument)
TSN2_FN TsnV tsn2_regexp_str_matchall(TsnV s, TsnV re) {
  TsnStr2 *S = tsn2_flat(tsn2_tostr_s(s));
  if (tsn2_isregexp(re) && !tsn2_str_has_unit(tsn2_re_flags_of(re), 'g')) { tsn2_throw_type_r("%s", "String.prototype.matchAll called with a non-global RegExp argument"); return TSN2_UNDEF; }
  TsnV rx = tsn2_isregexp(re) ? re : tsn2_re_from(re, "g");
  if (tsn2_pend) return TSN2_UNDEF;
  if (__builtin_expect(!tsn2_re_std(rx), 0)) return tsn2_re_matchall_spec(S, rx);
  return tsn2_re_matchall_core(S, rx);
}
// RegExp.prototype[@@split](string, limit) / [@@matchAll](string): called by name (a subclass's super[Symbol.split], .call)
TSN2_NATIVE(tsn2_rep_split) {
  TSN2_UNUSED;
  if (!tsn2_isobj(t)) { tsn2_this_re(t, "@@split"); return TSN2_UNDEF; }
  TsnStr2 *S = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0))); if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_isregexp0(t)) return tsn2_re_split_spec(S, t, TSN2_ARG(1));
  uint32_t lim = TSN2_ARG(1) == TSN2_UNDEF ? 0xFFFFFFFFu : tsn2_touint32(tsn2_tonum(TSN2_ARG(1))); if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_re_split_core(S, t, lim);
}
TSN2_NATIVE(tsn2_rep_matchall) {
  TSN2_UNUSED;
  if (!tsn2_isobj(t)) { tsn2_this_re(t, "@@matchAll"); return TSN2_UNDEF; }
  TsnStr2 *S = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0))); if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_isregexp0(t) ? tsn2_re_matchall_core(S, t) : tsn2_re_matchall_spec(S, t);
}
// the receiver's [@@split] / [@@matchAll] when it is not the built-in one (String.prototype.split / matchAll call it), else
// undefined; `sym` is the key, `native` the built-in's code
TSN2_FN TsnV tsn2_re_user_proto(TsnV o, TsnStr2 *sym, TsnCode2 native) {
  TsnV f = tsn2_getk(o, sym); if (tsn2_pend) return TSN2_UNDEF;
  if (f == TSN2_UNDEF || f == TSN2_NULL) return TSN2_UNDEF;
  if (tsn2_isfn(f) && ((TsnFn2 *)tsn2_o(f))->code == native) return TSN2_UNDEF;
  if (!tsn2_iscallable(f)) { tsn2_throw_type_r("%s", "object is not a function"); return TSN2_UNDEF; }
  return f;
}

// String.prototype.split (matchAll: split false) with an object argument o that is not a RegExp as made: o's [@@split] /
// [@@matchAll] when that is not the built-in one is called with the receiver t (and the limit); a RegExp's built-in one takes
// the spec's steps on S (t as a flat string). true when this answered (*out: the result; tsn2_pend on a throw), false for
// an object that is not a RegExp and has no such method (split: the separator becomes a string; matchAll: new RegExp(o, "g")).
TSN2_FN bool tsn2_re_proto_call(TsnV t, TsnStr2 *S, TsnV o, bool split, TsnV lim, TsnV *out) {
  *out = TSN2_UNDEF;
  if (tsn2_isregexp0(o)) return false;
  bool re = tsn2_isregexp(o);
  if (!split && re) {   // String.prototype.matchAll step 2.b: a RegExp argument must be global
    TsnStr2 *fl = tsn2_tostr_s(tsn2_getc(o, "flags")); if (tsn2_pend) return true;
    if (!tsn2_str_has_unit(fl, 'g')) { tsn2_throw_type_r("%s", "String.prototype.matchAll called with a non-global RegExp argument"); return true; }
  }
  TsnV f = tsn2_re_user_proto(o, split ? tsn2_k_symsplit : tsn2_k_symmatchall, split ? tsn2_rep_split : tsn2_rep_matchall);
  if (tsn2_pend) return true;
  if (f != TSN2_UNDEF) { TsnV args[2] = { t, lim }; *out = tsn2_call(f, o, split ? 2 : 1, args); return true; }
  if (!re) return false;
  *out = split ? tsn2_re_split_spec(tsn2_flat(S), o, lim) : tsn2_re_matchall_spec(tsn2_flat(S), o);
  return true;
}

// ---- inspect / [[Get]] hook ----
// util.inspect of a RegExp: /source/flags (own enumerable properties would follow in braces: not supported)
TSN2_FN void tsn2_regexp_inspect(TsnSB2 *out, TsnObj2 *o) {
  for (uint32_t i = 0; i < o->hc->nkeys; i++)
    if (!(tsn2_hc_attr(o->hc, i) & TSN2_A_NOENUM) && !tsn2_key_private(o->hc->keys[i])) { tsn2_unsup("inspecting a RegExp with own enumerable properties"); return; }
  if (o->hc->proto != tsn2_regexp_proto) { tsn2_unsup("inspecting a RegExp whose prototype is not RegExp.prototype"); return; }
  TsnReCode2 *c = ((TsnRegExp2 *)o)->code;
  tsn2_sb_unit(out, '/'); tsn2_sb_str(out, c->source); tsn2_sb_unit(out, '/'); tsn2_sb_str(out, tsn2_re_flags_str(c->flags));
}
// The flag / source / flags properties are real accessors on RegExp.prototype, so the internal-slot [[Get]] hook has
// nothing to add; kept so tsn2_kind_get may call it.
TSN2_FN bool tsn2_regexp_kind_get(TsnObj2 *o, TsnStr2 *k, TsnV *out) { (void)o; (void)k; (void)out; return false; }

TSN2_FNS void tsn2_regexp_init(void) {
  tsn2_k_lastindex = tsn2_iname("lastIndex"); tsn2_k_index = tsn2_iname("index"); tsn2_k_input = tsn2_iname("input");
  tsn2_k_groups = tsn2_iname("groups"); tsn2_k_indices = tsn2_iname("indices");
  TsnObj2 *p = tsn2_new_plain(24);
  tsn2_regexp_proto = p;
  tsn2_regexp_hc = tsn2_hc_add_a(tsn2_hc_newroot(1, TSN2_K_REGEXP, p), tsn2_k_lastindex, TSN2_A_NOENUM | TSN2_A_NOCONF);
  tsn2_rxc_v = tsn2_new_arr(0, NULL); tsn2_gc_root(&tsn2_rxc_v);
  tsn2_regexp_hc_sh = tsn2_hc_add_a(tsn2_hc_newroot(1, TSN2_K_REGEXP, p), tsn2_k_lastindex, TSN2_A_NOENUM | TSN2_A_NOCONF);
  (tsn2_defn)(p, "exec", tsn2_rep_exec);
  (tsn2_defn)(p, "test", tsn2_rep_test);
  (tsn2_defn)(p, "toString", tsn2_rep_tostring);
  TsnV sym = tsn2_getc(tsn2_ov(tsn2_global), "Symbol");
  tsn2_k_symsplit = tsn2_sym(tsn2_getc(sym, "split")); tsn2_k_symmatchall = tsn2_sym(tsn2_getc(sym, "matchAll"));
  tsn2_k_symspecies = tsn2_sym(tsn2_getc(sym, "species"));
  TsnV fs = tsn2_closure(tsn2_rep_split, "[Symbol.split]", 0, NULL), fm = tsn2_closure(tsn2_rep_matchall, "[Symbol.matchAll]", 0, NULL);
  tsn2_fn_setlen((TsnFn2 *)tsn2_o(fs), 2); tsn2_fn_setlen((TsnFn2 *)tsn2_o(fm), 1);
  tsn2_obj_addkey_ap(p, tsn2_k_symsplit, fs, TSN2_A_NOENUM);
  tsn2_obj_addkey_ap(p, tsn2_k_symmatchall, fm, TSN2_A_NOENUM);
  static const struct { const char *n; TsnCode2 f; } getters[] = {
    { "dotAll", tsn2_rep_dotall }, { "flags", tsn2_rep_flags }, { "global", tsn2_rep_global }, { "hasIndices", tsn2_rep_hasindices },
    { "ignoreCase", tsn2_rep_ignorecase }, { "multiline", tsn2_rep_multiline }, { "source", tsn2_rep_source },
    { "sticky", tsn2_rep_sticky }, { "unicode", tsn2_rep_unicode }, { "unicodeSets", tsn2_rep_unicodesets },
  };
  for (size_t i = 0; i < sizeof getters / sizeof getters[0]; i++) tsn2_def_getter(tsn2_ov(p), tsn2_cs(getters[i].n), tsn2_closure(getters[i].f, getters[i].n, 0, NULL));
  TsnV c = tsn2_native_ctor("RegExp", tsn2_regexp_call, tsn2_regexp_construct);
  tsn2_regexp_ctor_v = c;
  (tsn2_defn)(tsn2_o(c), "escape", tsn2_regexp_escape);
  tsn2_defv(tsn2_o(c), "prototype", tsn2_ov(p), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(p, "constructor", c, TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "RegExp", c, TSN2_A_NOENUM);
  tsn2_obj_addkey_ap(tsn2_o(c), tsn2_k_symspecies, tsn2_acc_new(tsn2_closure(tsn2_species_get, "get [Symbol.species]", 0, NULL), TSN2_UNDEF), TSN2_A_ACC | TSN2_A_NOENUM);
}
// the RegExp group (rt/tsn2_lib.h tsn2_grp_regexp): String.prototype's methods that make RegExps (phase 0, in their place
// among String.prototype's), then RegExp itself (1); the hooks the rest of the runtime calls
TSN2_NATIVE(tsn2_strp_match); TSN2_NATIVE(tsn2_strp_matchall); TSN2_NATIVE(tsn2_strp_search);
TSN2_FNS void tsn2_regexp_grp(int phase) {
  if (phase == 0) {
    tsn2_rxh = (TsnRxHooks2){ tsn2_re_proto_call, tsn2_regexp_str_split, tsn2_regexp_str_replace, tsn2_regexp_kind_get, tsn2_regexp_inspect };
    (tsn2_defn)(tsn2_string_proto, "match", tsn2_strp_match); (tsn2_defn)(tsn2_string_proto, "matchAll", tsn2_strp_matchall);
    (tsn2_defn)(tsn2_string_proto, "search", tsn2_strp_search);
  } else {
    tsn2_regexp_init();
  }
}
// the code (TsnReCode2) is a TSN2_GK_CONS block (pattern, source, bytecode, names)
TSN2_FN void tsn2_re_trace(void *p) { tsn2_visit_inline((TsnObj2 *)p, 1); tsn2_visit_p((void **)(void *)&((TsnRegExp2 *)p)->code); }
TSN2_GC_KIND(TSN2_K_REGEXP, tsn2_re_trace)
#endif
