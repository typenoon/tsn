// tsn2.h — the v2 runtime (docs/design-v2-ir.md §1). Slice: values (NaN-boxed TsnV), strings, numbers, console.log.
// Objects: tsn2_obj.h; the collector: tsn2_gc.h (heap, roots, barrier) and tsn2_gc_impl.h (collection).
#ifndef TSN2_H
#define TSN2_H
#include "tsn2_linkage.h"
#include <stdint.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <time.h>

// ---- values: NaN-boxing ----
// A double is stored as its bits (NaNs canonicalized). Everything else lives above 0xFFF9 in the top 16 bits:
//   0xFFF9: undefined / null / false / true      0xFFFA: BigInt (pointer to an immutable leaf, tsn2_big.h)
//   0xFFFB: string (48-bit pointer)              0xFFFC: object      0xFFFD: symbol
typedef uint64_t TsnV;
#define TSN2_TOP(v) ((v) >> 48)
#define TSN2_SPECIAL 0xFFF9ull
#define TSN2_STR 0xFFFBull
#define TSN2_SYM 0xFFFDull   // a symbol: pointer to its key string (tsn2_sym.h)
#define TSN2_UNDEF ((TSN2_SPECIAL << 48) | 1)
#define TSN2_NULL ((TSN2_SPECIAL << 48) | 2)
#define TSN2_FALSE ((TSN2_SPECIAL << 48) | 3)
#define TSN2_TRUE ((TSN2_SPECIAL << 48) | 4)
#define TSN2_HOLE ((TSN2_SPECIAL << 48) | 5)   // array element that does not exist (never a JS value)

#ifdef TSN2_ACC   // the access census (tsn2_acccnt.h): events of the runtime itself
TSN2_VAR uint64_t tsn2_accn[16];
#define TSN2_ACCN(i) (tsn2_accn[i]++)
#else
#define TSN2_ACCN(i) ((void)0)
#endif
#include "tsn2_gc.h"   // strings are allocated on the GC heap
#include "tsn2_str.h"
#define TSN2_BIG 0xFFFAull
typedef struct TsnBig2 { uint32_t n; uint32_t neg; uint32_t l[]; } TsnBig2;
static inline bool tsn2_isbig(TsnV v) { return TSN2_TOP(v) == TSN2_BIG; }
static inline TsnBig2 *tsn2_b(TsnV v) { return (TsnBig2 *)(uintptr_t)(v & 0x0000FFFFFFFFFFFFull); }
static inline TsnV tsn2_bv(TsnBig2 *b) { return (TSN2_BIG << 48) | (uint64_t)(uintptr_t)b; }
typedef uint64_t __attribute__((may_alias)) TsnBigW2;   // a BigInt value's limbs read in 64-bit words (tsn2_big.h)
// two BigInt values: -1 / 0 / 1 (values keep whole words: tsn2_big.h "BigInt values as 64-bit words")
static inline __attribute__((always_inline)) int tsn2_big_cmp_v(const TsnBig2 *a, const TsnBig2 *b) {
  uint32_t an = a->n, bn = b->n, neg = a->neg;
  if (neg != b->neg) return neg ? -1 : 1;
  int c = 0;
  if (an != bn) c = an < bn ? -1 : 1;
  else { const TsnBigW2 *x = (const TsnBigW2 *)(const void *)a->l, *y = (const TsnBigW2 *)(const void *)b->l; for (uint32_t i = (an + 1) >> 1; i-- > 0;) if (x[i] != y[i]) { c = x[i] < y[i] ? -1 : 1; break; } }
  return neg ? -c : c;
}
// tsn2_big.h / tsn2_obj.h
// -DTSN2_BIG_STATS: BigInt operations by operator and operand widths, result allocations (four `gc: big` lines at exit)
#ifdef TSN2_BIG_STATS
TSN2_FN void tsn2_bigstat(int op, TsnV a, TsnV b);
TSN2_VAR uint64_t tsn2_bigstat_tsc[128];   // time-stamp counter ticks inside tsn2_big_bin_s per operator (x86)
#define TSN2_BIGSTAT(op, a, b) tsn2_bigstat(op, a, b)
#else
#define TSN2_BIGSTAT(op, a, b) ((void)0)
#endif
TSN2_FN TsnV tsn2_big_tostr(TsnBig2 *b);
TSN2_FN char *tsn2_big_dec(TsnBig2 *b, size_t *len);
TSN2_FN TsnV tsn2_big_bin(char op, TsnV a, TsnV b);
TSN2_FN int tsn2_big_lt(TsnV a, TsnV b);
TSN2_FN int tsn2_big_cmp(const TsnBig2 *a, const TsnBig2 *b);
TSN2_FN TsnV tsn2_big_bin_s(char op, TsnV a, TsnV b, const TsnBig2 *x, const TsnBig2 *y);
TSN2_FN bool tsn2_big_looseeq(TsnV a, TsnV b);
TSN2_FN bool tsn2_big_eq(TsnBig2 *a, TsnBig2 *b);
TSN2_FN TsnV tsn2_big_neg(TsnBig2 *a);
TSN2_FN TsnV tsn2_big_not(TsnBig2 *a);
TSN2_FN TsnV tsn2_big_step(TsnBig2 *a, int d);
TSN2_FN void tsn2_throw_type(const char *fmt, const char *a);
TSN2_FN void tsn2_throw_type_r(const char *fmt, const char *a);
TSN2_FN void tsn2_flush(void);

TSN2_FN void tsn2_bad_nan(TsnV v);
static inline bool tsn2_isnum(TsnV v) { return v < (TSN2_SPECIAL << 48); }
static inline bool tsn2_isstr(TsnV v) { return TSN2_TOP(v) == TSN2_STR; }
static inline double tsn2_d(TsnV v) { double d; memcpy(&d, &v, 8); return d; }
static inline TsnV tsn2_num(double d) { TsnV v; if (d != d) return 0x7FF8000000000000ull; memcpy(&v, &d, 8); return v; }
// The bits of a double the program computed. docs/design-v2-ir.md §1.1: a boxed NaN is 0x7FF8<<48 or 0xFFF8<<48. Arithmetic
// on numbers (unboxed TsnV, + - * / negation, sqrt / floor / ceil / trunc / fabs, C's NAN) gives no other NaN, so
// generated code boxes without a test; a double from anywhere else (typed arrays, libm, strtod, natives) takes tsn2_num.
static inline TsnV tsn2_numr(double d) {
  TsnV v; memcpy(&v, &d, 8);
#ifdef TSN2_VERIFY
  if (d != d && v << 1 != 0xFFF0000000000000ull) tsn2_bad_nan(v);
#endif
  return v;
}
static inline double tsn2_canon(double d) { return d != d ? NAN : d; }   // a foreign double as a number of the program
static inline TsnV tsn2_bool(bool b) { return b ? TSN2_TRUE : TSN2_FALSE; }
static inline TsnStr2 *tsn2_s(TsnV v) { return (TsnStr2 *)(uintptr_t)(v & 0x0000FFFFFFFFFFFFull); }
static inline TsnV tsn2_sv(TsnStr2 *s) { return (TSN2_STR << 48) | (uint64_t)(uintptr_t)s; }
TSN2_FN TsnV tsn2_str_lit(const char *p, size_t n) { return tsn2_sv(tsn2_str1(p, n)); }
TSN2_FN TsnV tsn2_cs(const char *p) { return tsn2_sv(tsn2_iname(p)); }
// symbols: a unique, never-interned key string (pad 3: with a description, its contents; pad 4: description undefined)
static inline bool tsn2_issym(TsnV v) { return TSN2_TOP(v) == TSN2_SYM; }
static inline TsnStr2 *tsn2_sym(TsnV v) { return (TsnStr2 *)(uintptr_t)(v & 0x0000FFFFFFFFFFFFull); }
static inline TsnV tsn2_symv(TsnStr2 *s) { return (TSN2_SYM << 48) | (uint64_t)(uintptr_t)s; }
static inline bool tsn2_key_symbol(const TsnStr2 *k) { return k->pad == 3 || k->pad == 4; }
TSN2_FN void tsn2_throw_type(const char *fmt, const char *a);

// ---- output ----
TSN2_VAR char tsn2_obuf[1 << 16];
TSN2_VAR size_t tsn2_on;
// Only the JS thread appends. Publish the completed prefix for a terminating
// signal on any thread. Draining and reusing that prefix needs exclusive ownership.
TSN2_VAR bool tsn2_stdout_busy;
static inline bool tsn2_stdout_claim(void) { return !__atomic_test_and_set(&tsn2_stdout_busy, __ATOMIC_ACQUIRE); }
TSN2_FN bool tsn2_stdout_drain(const char *direct, size_t n) {
  if (!tsn2_stdout_claim()) return false;
  if (tsn2_on) fwrite(tsn2_obuf, 1, tsn2_on, stdout);
  if (n) fwrite(direct, 1, n, stdout);
  fflush(stdout);
  __atomic_store_n(&tsn2_on, 0, __ATOMIC_RELEASE);
  __atomic_clear(&tsn2_stdout_busy, __ATOMIC_RELEASE);
  return true;
}
TSN2_FN void tsn2_flush(void) { tsn2_stdout_drain(NULL, 0); }
TSN2_FN void tsn2_out(const char *p, size_t n) {
  if (n > sizeof tsn2_obuf) { tsn2_stdout_drain(p, n); return; }
  if (n > sizeof tsn2_obuf - tsn2_on && !tsn2_stdout_drain(NULL, 0)) return;
  size_t used = tsn2_on;
  memcpy(tsn2_obuf + used, p, n);
  __atomic_store_n(&tsn2_on, used + n, __ATOMIC_RELEASE);
}
TSN2_FN void tsn2_init_protos(void);
TSN2_FN void tsn2_init_exc(void);
struct TsnLoc2;
TSN2_VAR const struct TsnLoc2 *tsn2_new_loc;  // where the next Error is constructed: set by generated code before `new` (tsn2_exc.h)
TSN2_FN void tsn2_run_loop(void);
TSN2_VAR int tsn2_exit_code;
TSN2_VAR bool tsn2_pend;            // an exception is pending (tsn2_exc.h)
TSN2_VAR TsnV tsn2_exc_val;         // the pending exception
TSN2_FN void tsn2_fnlen_init(void);  // tsn2_fnlen.h
// Decide once, before any rest arrays can be placed in active frames.
// Counting permits unpredicted prototype writes, including @@iterator.
TSN2_VAR bool tsn2_cw_counting;
TSN2_FN void tsn2_start(int argc, char **argv) {
  (void)argc; (void)argv;
  const char *count = getenv("TSN2_CLOSED_COUNT");
  tsn2_cw_counting = count && *count == '1';
  tsn2_init_protos(); tsn2_init_exc(); tsn2_fnlen_init();
}
TSN2_FN void tsn2_gc_report(void); TSN2_FN void tsn2_exit_reports(void); TSN2_FN void tsn2_exit_reports_from(bool sig);   // tsn2_fncnt.h
// after the module bodies: the event loop (tsn2_async.h), then exit
TSN2_VAR int (*tsn2_exit_hook)(int code);
TSN2_VAR bool (*tsn2_uncaught_hook)(TsnV v, TsnV promise, int origin);  // node:process 'uncaughtException' / 'unhandledRejection' listeners (rt/tsn2_fdio.h)  // node:process 'beforeExit' / 'exit' and process.exitCode (rt/tsn2_fdio.h)
TSN2_FN void tsn2_tla_exit(void);   // tsn2_async.h: an unsettled top-level await exits with 13
TSN2_FN int tsn2_exit(void) { tsn2_run_loop(); tsn2_tla_exit(); if (tsn2_exit_hook) tsn2_exit_code = tsn2_exit_hook(tsn2_exit_code); tsn2_flush(); tsn2_exit_reports(); return tsn2_exit_code; }

// ---- Number::toString (ECMA-262 6.1.6.1.20, radix 10): shortest round-trip digits ----
#include "tsn_dtoa.h"   // Ryu (shared with v1)
TSN2_FN size_t tsn2_numfmt(double d, char *out) {
  if (d != d) { memcpy(out, "NaN", 3); return 3; }
  if (d == 0) { out[0] = '0'; return 1; }
  if (isinf(d)) { if (d < 0) { memcpy(out, "-Infinity", 9); return 9; } memcpy(out, "Infinity", 8); return 8; }
  size_t o = 0;
  if (d < 0) { out[o++] = '-'; d = -d; }
  if (d < 9007199254740992.0 && d == (double)(uint64_t)d) {   // integers below 2^53: their decimal digits are the shortest form
    static const char dig2[201] =
      "0001020304050607080910111213141516171819202122232425262728293031323334353637383940414243444546474849"
      "5051525354555657585960616263646566676869707172737475767778798081828384858687888990919293949596979899";
    uint64_t u = (uint64_t)d;
    if (u < 100) {
      if (u < 10) { out[o++] = (char)('0' + u); return o; }
      out[o++] = dig2[u * 2]; out[o++] = dig2[u * 2 + 1]; return o;
    }
    if (u < 10000) {
      uint32_t hi = (uint32_t)u / 100, lo = (uint32_t)u % 100;
      if (hi < 10) out[o++] = (char)('0' + hi);
      else { out[o++] = dig2[hi * 2]; out[o++] = dig2[hi * 2 + 1]; }
      out[o++] = dig2[lo * 2]; out[o++] = dig2[lo * 2 + 1];
      return o;
    }
    char t[20]; int k = 0;
    while (u >= 100) { uint32_t q = (uint32_t)(u % 100); u /= 100; t[k++] = dig2[q * 2 + 1]; t[k++] = dig2[q * 2]; }
    if (u < 10) out[o++] = (char)('0' + u);
    else { out[o++] = dig2[u * 2]; out[o++] = dig2[u * 2 + 1]; }
    while (k) out[o++] = t[--k];
    return o;
  }
  // a few decimals (12.25, 0.5, 3.14): n / 10^k is d for the smallest k <= 6 that works. Then n's digits with k decimals are the
  // shortest form (fewer decimals do not read back; more are more digits) and the only one of that length (10^-k is more than
  // d's spacing below 1e9). The division of two exact doubles is correctly rounded: it is what reading the text back gives.
  // One test at k = 6 decides it: when some k <= 6 works, n x 10^(6-k) / 10^6 is the same number, so k = 6 works too (d x 10^6
  // is within 0.13 of that integer below 1e9: the rounding finds it), and k is 6 less its trailing zeros. (One division, not up
  // to six, for the numbers that have more digits: 0.1 + 0.2, i * 3.14159.)
  if (d < 1e9 && d >= 1e-6) {
    double r = floor(d * 1e6 + 0.5);
    if (r / 1e6 == d) {
      uint64_t u = (uint64_t)r; int k = 6;
      while (u % 10 == 0) { u /= 10; k--; }   // (k stays >= 1: d is not an integer here)
      char t[24]; int m = 0;
      for (; u; u /= 10) t[m++] = (char)('0' + u % 10);
      if (m <= k) { out[o++] = '0'; out[o++] = '.'; for (int i = m; i < k; i++) out[o++] = '0'; while (m) out[o++] = t[--m]; return o; }
      while (m > k) out[o++] = t[--m];
      out[o++] = '.';
      while (m) out[o++] = t[--m];
      return o;
    }
  }
  int32_t E10; uint64_t M = tsn_d2d(d, &E10);   // the fewest digits whose decimal reads back as d, the closest of those: M x 10^E10
  char dig[24], t[24]; int k = 0;
  for (; M; M /= 10) t[k++] = (char)('0' + M % 10);
  for (int x = 0; x < k; x++) dig[x] = t[k - 1 - x];
  int n = k + E10;   // decimal point position
  while (k > 1 && dig[k - 1] == '0') k--;
  if (k <= n && n <= 21) { memcpy(out + o, dig, k); o += k; for (int i = k; i < n; i++) out[o++] = '0'; }
  else if (0 < n && n <= 21) { memcpy(out + o, dig, n); o += n; out[o++] = '.'; memcpy(out + o, dig + n, k - n); o += k - n; }
  else if (-6 < n && n <= 0) { out[o++] = '0'; out[o++] = '.'; for (int i = 0; i < -n; i++) out[o++] = '0'; memcpy(out + o, dig, k); o += k; }
  else {
    out[o++] = dig[0];
    if (k > 1) { out[o++] = '.'; memcpy(out + o, dig + 1, k - 1); o += k - 1; }
    o += (size_t)sprintf(out + o, "e%c%d", n - 1 >= 0 ? '+' : '-', abs(n - 1));
  }
  return o;
}

// ---- conversions ----
TSN2_FN TsnV tsn2_toprim_str(TsnV v);   // objects: ToPrimitive(hint string) then ToString (tsn2_lib.h)
TSN2_FN double tsn2_toprim_num(TsnV v); // objects: ToPrimitive(hint number) then ToNumber
TSN2_FN TsnStr2 *tsn2_numstr(double d) { char b[40]; size_t n = tsn2_numfmt(d, b); return tsn2_str1(b, n); }
TSN2_FN TsnV tsn2_tostr(TsnV v) {
  if (tsn2_isstr(v)) return v;
  if (tsn2_isbig(v)) return tsn2_big_tostr(tsn2_b(v));
  if (tsn2_isnum(v)) {
    double d = tsn2_d(v);
    if (d >= 0 && d < 100 && d == (int)d) {
      int u = (int)d;
      return tsn2_sv(u < 10 ? tsn2_str_unit((uint16_t)('0' + u)) : tsn2_str_int2((uint32_t)u));
    }
    return tsn2_sv(tsn2_numstr(d));
  }
  if (v == TSN2_UNDEF) return tsn2_cs("undefined");
  if (v == TSN2_NULL) return tsn2_cs("null");
  if (v == TSN2_TRUE) return tsn2_cs("true");
  if (v == TSN2_FALSE) return tsn2_cs("false");
  if (tsn2_issym(v)) { tsn2_throw_type_r("%s", "Cannot convert a Symbol value to a string"); return tsn2_cs(""); }
  return tsn2_toprim_str(v);
}
// WhiteSpace and LineTerminator code units (StringToNumber, String.prototype.trim)
static inline bool tsn2_is_jsws(uint16_t c) {
  if (c < 0x80) return c == ' ' || (c >= 9 && c <= 13);
  return c == 0xA0 || c == 0x1680 || (c >= 0x2000 && c <= 0x200A) || c == 0x2028 || c == 0x2029 || c == 0x202F || c == 0x205F || c == 0x3000 || c == 0xFEFF;
}
// ASCII white space (StringToBigInt over bytes; non-ASCII white space is mapped to ' ' first)
TSN2_FN bool tsn2_jsspace(unsigned char c) { return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\v' || c == '\f'; }
// StringToNumber (ECMA-262 7.1.4.1.1)
TSN2_FN double tsn2_strtonum(TsnStr2 *s0) {
  uint32_t o; TsnStr2 *s = tsn2_flat_at(s0, &o);   // (a substring node: in place)
  size_t a = o, b = o + s0->len;
  while (a < b && tsn2_is_jsws(tsn2_cu(s, (uint32_t)a))) a++;
  while (b > a && tsn2_is_jsws(tsn2_cu(s, (uint32_t)b - 1))) b--;
  if (a == b) return 0;
  size_t n = b - a;
  // Short decimals without an exponent ("255", "0.75", "-12.5"; what Number(match[1]) of a pattern usually gets): at most 15
  // digits make an integer below 2^53, a power of ten up to 10^22 is a double exactly, so the one division is the correctly
  // rounded value (strtod's; Clinger's fast path). Anything else: the general path below.
  if (s->kind == TSN2_S1 && n <= 16) {
    static const double p10[] = {1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15};
    const uint8_t *u = tsn2_s1p(s) + a, *e = u + n; bool neg = *u == '-';
    if (neg || *u == '+') u++;
    uint64_t m = 0; int nd = 0, nf = 0;
    while (u < e && (unsigned)(*u - '0') < 10) { m = m * 10 + (unsigned)(*u++ - '0'); nd++; }
    if (u < e && *u == '.') { u++; while (u < e && (unsigned)(*u - '0') < 10) { m = m * 10 + (unsigned)(*u++ - '0'); nd++; nf++; } }
    if (u == e && nd > 0 && nd <= 15) { double r = (double)m; if (nf) r /= p10[nf]; return neg ? -r : r; }
  }
  char sb[128]; char *tmp = n < sizeof sb ? sb : (char *)malloc(n + 1);
  for (size_t i = 0; i < n; i++) { uint16_t c = tsn2_cu(s, (uint32_t)(a + i)); if (c >= 0x80) { if (tmp != sb) free(tmp); return NAN; } tmp[i] = (char)c; }
  tmp[n] = 0;
  double r = NAN;
  if (n > 2 && tmp[0] == '0' && ((tmp[1] | 32) == 'x' || (tmp[1] | 32) == 'o' || (tmp[1] | 32) == 'b')) {
    int radix = (tmp[1] | 32) == 'x' ? 16 : (tmp[1] | 32) == 'o' ? 8 : 2; double acc = 0; bool ok = true;
    for (size_t i = 2; i < n; i++) {
      int c = tmp[i], d = c >= '0' && c <= '9' ? c - '0' : (c | 32) >= 'a' && (c | 32) <= 'z' ? (c | 32) - 'a' + 10 : 99;
      if (d >= radix) { ok = false; break; }
      acc = acc * radix + d;
    }
    r = ok ? acc : NAN;
  } else {
    const char *t = tmp; if (*t == '+' || *t == '-') t++;
    if (!strcmp(t, "Infinity")) r = tmp[0] == '-' ? -INFINITY : INFINITY;
    else {
      // StrUnsignedDecimalLiteral: digits [. digits] [e [+-] digits], at least one digit in the mantissa
      const char *c = t; int md = 0;
      while (*c >= '0' && *c <= '9') { c++; md++; }
      if (*c == '.') { c++; while (*c >= '0' && *c <= '9') { c++; md++; } }
      bool ok = md > 0;
      if (ok && (*c == 'e' || *c == 'E')) { c++; if (*c == '+' || *c == '-') c++; int ed = 0; while (*c >= '0' && *c <= '9') { c++; ed++; } ok = ed > 0; }
      if (ok && !*c) r = strtod(tmp, NULL);
    }
  }
  if (tmp != sb) free(tmp);
  return r;
}
static inline double tsn2_tonum_slow(TsnV v) {
  if (v == TSN2_UNDEF) return NAN;
  if (v == TSN2_NULL || v == TSN2_FALSE) return 0;
  if (v == TSN2_TRUE) return 1;
  if (tsn2_isstr(v)) return tsn2_strtonum(tsn2_s(v));
  if (tsn2_isbig(v)) { tsn2_throw_type_r("%s", "Cannot convert a BigInt value to a number"); return NAN; }
  if (tsn2_issym(v)) { tsn2_throw_type_r("%s", "Cannot convert a Symbol value to a number"); return NAN; }
  return tsn2_toprim_num(v);
}
static inline double tsn2_tonum(TsnV v) { return tsn2_isnum(v) ? tsn2_d(v) : tsn2_tonum_slow(v); }
static inline bool tsn2_truthy(TsnV v) {
  if (tsn2_isnum(v)) { double d = tsn2_d(v); return d != 0 && d == d; }
  if (tsn2_isstr(v)) return tsn2_s(v)->len != 0;
  if (tsn2_isbig(v)) return tsn2_b(v)->n != 0;
  return v == TSN2_TRUE || TSN2_TOP(v) > TSN2_STR;   // objects are truthy
}
static inline bool tsn2_nullish(TsnV v) { return v == TSN2_UNDEF || v == TSN2_NULL; }
TSN2_FN __attribute__((noinline, cold)) int32_t tsn2_toi32_slow(double d) {
  if (!(d == d) || isinf(d)) return 0;
  double m = fmod(trunc(d), 4294967296.0); if (m < 0) m += 4294967296.0;
  return (int32_t)(uint32_t)m;
}
static inline __attribute__((always_inline)) int32_t tsn2_toi32(double d) {
#if defined(__x86_64__) && defined(__GNUC__) && !defined(__clang__)
  // cvttsd2si: INT64_MIN when out of range; otherwise the low 32 bits are ToInt32. Plain C, not the builtin, so that gcc folds
  // int -> double -> int; it also folds constants, and makes those out of range INT64_MAX or INT64_MIN (no double is INT64_MAX).
  int64_t x = (int64_t)d;
  if (__builtin_expect((uint64_t)x - (uint64_t)INT64_MAX > 1, 1)) return (int32_t)x;
#else
  if (__builtin_expect(d > -9e18 && d < 9e18, 1)) return (int32_t)(int64_t)d;
#endif
  return tsn2_toi32_slow(d);
}
// ToIntegerOrInfinity
static inline double tsn2_toint(TsnV v) {
  double d = tsn2_tonum(v);
  if (__builtin_expect(d > -4503599627370496.0 && d < 4503599627370496.0, 1)) return (double)(int64_t)d;   // (trunc is a libc call)
  return d != d ? 0 : d;   // an integer already, or infinite
}
// through a volatile pointer: the C compiler must not fold pow(constant, constant) at compile time (correctly rounded),
// which can differ in the last bit from the library's pow that Node (V8's std::pow) uses at run time
TSN2_VAR double (*volatile tsn2_pow_fn)(double, double) TSN2_I(= pow);
static const double tsn2_p10[23] = {1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20, 1e21, 1e22};
// the cases below without the library call, out of line (each pow site stays one call, as before: pi .text):
// exponent ±0 is 1 for any base, NaN too (Number::exponentiate; colord's Math.pow(10, digits = 0)); 10 ** k for k = 1 .. 22
// is an exact double, so every correctly rounded pow (the C library's, which Node's Math.pow is) returns the table's
TSN2_FN __attribute__((noinline)) double tsn2_pow_lib(double a, double b) {
  if (b == 0) return 1.0;
  if (a == 10 && b >= 1 && b <= 22 && b == (int)b) return tsn2_p10[(int)b];
  return tsn2_canon(tsn2_pow_fn(a, b));
}
static inline double tsn2_pow(double a, double b) {
  if (b != b) return NAN;
  if ((a == 1 || a == -1) && isinf(b)) return NAN;
  if (b == 2) return a * a;   // V8: x ** 2 is x * x, x ** 0.5 is sqrt(x) (the spec's -0 / -Infinity cases kept)
  if (b == 0.5) return a == 0 ? 0.0 : isinf(a) ? INFINITY : sqrt(a);
  return tsn2_pow_lib(a, b);
}

// ---- operators ----
TSN2_FN TsnV tsn2_concat(TsnStr2 *a, TsnStr2 *b) { return tsn2_sv(tsn2_str_cat(a, b)); }
TSN2_FN TsnV tsn2_toprim(TsnV v, int hint);   // 0 default, 1 number, 2 string
TSN2_FN __attribute__((noinline)) TsnV tsn2_add_slow(TsnV a, TsnV b) {
  if (TSN2_TOP(a) > TSN2_STR) a = tsn2_toprim(a, 0);
  if (TSN2_TOP(b) > TSN2_STR) b = tsn2_toprim(b, 0);
  if (tsn2_isstr(a) || tsn2_isstr(b)) return tsn2_concat(tsn2_s(tsn2_tostr(a)), tsn2_s(tsn2_tostr(b)));
  if (tsn2_isbig(a) || tsn2_isbig(b)) { TSN2_BIGSTAT('+', a, b); return tsn2_big_bin('+', a, b); }
  return tsn2_numr(tsn2_tonum(a) + tsn2_tonum(b));
}
// `a + b`: two numbers and two strings inline, the rest out of line
static inline __attribute__((always_inline)) TsnV tsn2_add(TsnV a, TsnV b) {
  if (tsn2_isnum(a) && tsn2_isnum(b)) return tsn2_numr(tsn2_d(a) + tsn2_d(b));
  if (tsn2_isstr(a) && tsn2_isstr(b)) return tsn2_concat(tsn2_s(a), tsn2_s(b));
  return tsn2_add_slow(a, b);
}
// ToNumber of the other operand of a Number operation (a BigInt there: mixing types)
TSN2_FN __attribute__((noinline)) double tsn2_tonum_mix_slow(TsnV v) {
  if (tsn2_isbig(v)) { tsn2_throw_type_r("%s", "Cannot mix BigInt and other types, use explicit conversions"); return NAN; }
  return tsn2_tonum_slow(v);
}
static inline __attribute__((always_inline)) double tsn2_tonum_mix(TsnV v) { return __builtin_expect(tsn2_isnum(v), 1) ? tsn2_d(v) : tsn2_tonum_mix_slow(v); }
// the Number / BigInt operators on two values of unknown type (- * / % ** & | ^ << >>)
static inline __attribute__((always_inline)) double tsn2_num_op(char op, double x, double y) {
  switch (op) {
    case '-': return x - y;
    case '*': return x * y;
    case '/': return x / y;
    case '%': {
      // two integers of 0..2^63 and 1..2^53 (what index, time and hash arithmetic does): an integer division, not fmod's loop
      if (x >= 0 && y >= 1 && x < 9223372036854775808.0 && y <= 9007199254740992.0) { int64_t i = (int64_t)x, j = (int64_t)y; if ((double)i == x && (double)j == y && (i || !signbit(x))) return (i | j) >> 32 ? (double)(i % j) : (double)((uint32_t)i % (uint32_t)j); }
      return tsn2_canon(fmod(x, y));
    }
    case 'e': return tsn2_pow(x, y);
    case '&': return (double)(tsn2_toi32(x) & tsn2_toi32(y));
    case '|': return (double)(tsn2_toi32(x) | tsn2_toi32(y));
    case '^': return (double)(tsn2_toi32(x) ^ tsn2_toi32(y));
    case '<': return (double)(int32_t)((uint32_t)tsn2_toi32(x) << (tsn2_toi32(y) & 31));
    default: return (double)(tsn2_toi32(x) >> (tsn2_toi32(y) & 31));
  }
}
// (two numbers: the operation alone; anything else out of line)
TSN2_FN __attribute__((noinline)) TsnV tsn2_arith(char op, TsnV a, TsnV b) {
  TSN2_BIGSTAT(op, a, b);
#ifdef TSN2_BIG_STATS
#if defined(__x86_64__)
  if (tsn2_isbig(a) && tsn2_isbig(b)) { uint64_t t0 = __builtin_ia32_rdtsc(); TsnV v = tsn2_big_bin_s(op, a, b, tsn2_b(a), tsn2_b(b)); tsn2_bigstat_tsc[op & 127] += __builtin_ia32_rdtsc() - t0; if (v) return v; }
#else
  if (tsn2_isbig(a) && tsn2_isbig(b)) { uint64_t t0 = tsn2_gc_ns(); TsnV v = tsn2_big_bin_s(op, a, b, tsn2_b(a), tsn2_b(b)); tsn2_bigstat_tsc[op & 127] += tsn2_gc_ns() - t0; if (v) return v; }
#endif
#endif
  if (tsn2_isbig(a) && tsn2_isbig(b)) { TsnV v = tsn2_big_bin_s(op, a, b, tsn2_b(a), tsn2_b(b)); if (v) return v; }   // (the common BigInt cases: tsn2_big.h)
  if (TSN2_TOP(a) > TSN2_STR || TSN2_TOP(b) > TSN2_STR) {
    // an object: ToNumeric of the left operand, then of the right one (valueOf may give a BigInt)
    if (TSN2_TOP(a) > TSN2_STR) { a = tsn2_toprim(a, 1); if (tsn2_pend) return TSN2_UNDEF; }
    if (!tsn2_isbig(a)) { a = tsn2_numr(tsn2_tonum(a)); if (tsn2_pend) return TSN2_UNDEF; }
    if (TSN2_TOP(b) > TSN2_STR) { b = tsn2_toprim(b, 1); if (tsn2_pend) return TSN2_UNDEF; }
    if (tsn2_isbig(a) && tsn2_isbig(b)) { TsnV v = tsn2_big_bin_s(op, a, b, tsn2_b(a), tsn2_b(b)); if (v) return v; }
  }
  if (tsn2_isbig(a) || tsn2_isbig(b)) return tsn2_big_bin(op, a, b);
  return tsn2_numr(tsn2_num_op(op, tsn2_tonum(a), tsn2_tonum(b)));
}
#define TSN2_ARITH(name, op) TSN2_FN TsnV name(TsnV a, TsnV b) { if (__builtin_expect(tsn2_isnum(a) && tsn2_isnum(b), 1)) return tsn2_numr(tsn2_num_op(op, tsn2_d(a), tsn2_d(b))); return tsn2_arith(op, a, b); }
// (inline in loops, with an out-of-line twin: tsn2_cold.h)
#define TSN2_ARITH_I(name, op) static inline __attribute__((always_inline)) TsnV name(TsnV a, TsnV b) { if (__builtin_expect(tsn2_isnum(a) && tsn2_isnum(b), 1)) return tsn2_numr(tsn2_num_op(op, tsn2_d(a), tsn2_d(b))); return tsn2_arith(op, a, b); }
TSN2_ARITH_I(tsn2_sub_v, '-')
TSN2_ARITH_I(tsn2_mul_v, '*')
TSN2_ARITH(tsn2_div_v, '/')
TSN2_ARITH(tsn2_mod_v, '%')
TSN2_ARITH(tsn2_exp_v, 'e')
TSN2_ARITH_I(tsn2_band_v, '&')
TSN2_ARITH_I(tsn2_bor_v, '|')
TSN2_ARITH_I(tsn2_bxor_v, '^')
TSN2_ARITH_I(tsn2_shl_v, '<')
TSN2_ARITH_I(tsn2_shr_v, '>')
TSN2_FN __attribute__((noinline)) double tsn2_ushr_slow(TsnV a, TsnV b) {
  if (TSN2_TOP(a) > TSN2_STR) { a = tsn2_toprim(a, 1); if (tsn2_pend) return NAN; }
  if (TSN2_TOP(b) > TSN2_STR) { b = tsn2_toprim(b, 1); if (tsn2_pend) return NAN; }
  if (tsn2_isbig(a) && tsn2_isbig(b)) { tsn2_throw_type_r("%s", "BigInts have no unsigned right shift, use >> instead"); return NAN; }
  return (double)((uint32_t)tsn2_toi32(tsn2_tonum_mix(a)) >> (tsn2_toi32(tsn2_tonum_mix(b)) & 31));
}
// `a >>> b`: two numbers inline
static inline double tsn2_ushr_v(TsnV a, TsnV b) {
  if (__builtin_expect(tsn2_isnum(a) && tsn2_isnum(b), 1)) return (double)((uint32_t)tsn2_toi32(tsn2_d(a)) >> (tsn2_toi32(tsn2_d(b)) & 31));
  return tsn2_ushr_slow(a, b);
}
// ToPrimitive of an object operand of a unary Number / BigInt operator (valueOf may give a BigInt)
#define TSN2_UNPRIM(v) if (TSN2_TOP(v) > TSN2_STR && !tsn2_isbig(v)) { v = tsn2_toprim(v, 1); if (tsn2_pend) return TSN2_UNDEF; }
TSN2_FN TsnV tsn2_neg_v(TsnV v) { TSN2_UNPRIM(v) TSN2_BIGSTAT('n', v, v); return tsn2_isbig(v) ? tsn2_big_neg(tsn2_b(v)) : tsn2_numr(-tsn2_tonum(v)); }
TSN2_FN __attribute__((noinline)) TsnV tsn2_bitnot_slow(TsnV v) { TSN2_UNPRIM(v) TSN2_BIGSTAT('~', v, v); return tsn2_isbig(v) ? tsn2_big_not(tsn2_b(v)) : tsn2_num((double)~tsn2_toi32(tsn2_tonum(v))); }
static inline __attribute__((always_inline)) TsnV tsn2_bitnot_v(TsnV v) { return __builtin_expect(tsn2_isnum(v), 1) ? tsn2_num((double)~tsn2_toi32(tsn2_d(v))) : tsn2_bitnot_slow(v); }
TSN2_FN TsnV tsn2_tonumeric(TsnV v) { if (tsn2_isnum(v) || tsn2_isbig(v)) return v; TSN2_UNPRIM(v) return tsn2_isbig(v) ? v : tsn2_num(tsn2_tonum(v)); }
TSN2_FN TsnV tsn2_inc_v(TsnV v) { TSN2_BIGSTAT('i', v, v); return tsn2_isnum(v) ? tsn2_numr(tsn2_d(v) + 1) : tsn2_isbig(v) ? tsn2_big_step(tsn2_b(v), 1) : tsn2_numr(tsn2_tonum(v) + 1); }
TSN2_FN TsnV tsn2_dec_v(TsnV v) { TSN2_BIGSTAT('i', v, v); return tsn2_isnum(v) ? tsn2_numr(tsn2_d(v) - 1) : tsn2_isbig(v) ? tsn2_big_step(tsn2_b(v), -1) : tsn2_numr(tsn2_tonum(v) - 1); }
// IsLessThan: 1 true, 0 false, -1 undefined (NaN). Strings compare by UTF-16 code units.
TSN2_FN __attribute__((noinline)) int tsn2_cmp_lt(TsnV a, TsnV b) {
  if (__builtin_expect(tsn2_isnum(a) && tsn2_isnum(b), 1)) { double x = tsn2_d(a), y = tsn2_d(b); return x < y ? 1 : x >= y ? 0 : -1; }
  TSN2_BIGSTAT('L', a, b);
  if (tsn2_isbig(a) && tsn2_isbig(b)) return tsn2_big_cmp_v(tsn2_b(a), tsn2_b(b)) < 0;
  if (TSN2_TOP(a) > TSN2_STR) a = tsn2_toprim(a, 1);
  if (TSN2_TOP(b) > TSN2_STR) b = tsn2_toprim(b, 1);
  if (tsn2_isbig(a) || tsn2_isbig(b)) return tsn2_big_lt(a, b);
  if (tsn2_isstr(a) && tsn2_isstr(b)) return tsn2_str_cmp(tsn2_s(a), tsn2_s(b)) < 0;
  double x = tsn2_tonum(a), y = tsn2_tonum(b);
  if (x != x || y != y) return -1;
  return x < y;
}
static inline __attribute__((always_inline)) bool tsn2_lt(TsnV a, TsnV b) { return __builtin_expect(tsn2_isnum(a) && tsn2_isnum(b), 1) ? tsn2_d(a) < tsn2_d(b) : tsn2_cmp_lt(a, b) == 1; }
static inline __attribute__((always_inline)) bool tsn2_le(TsnV a, TsnV b) { return __builtin_expect(tsn2_isnum(a) && tsn2_isnum(b), 1) ? tsn2_d(a) <= tsn2_d(b) : tsn2_cmp_lt(b, a) == 0; }
// one operand a double the generated code boxed only for the operation (emit_c.rs `mixed`): its number test is gone
static inline __attribute__((always_inline)) bool tsn2_lt_dv(double x, TsnV b) { return __builtin_expect(tsn2_isnum(b), 1) ? x < tsn2_d(b) : tsn2_cmp_lt(tsn2_numr(x), b) == 1; }
static inline __attribute__((always_inline)) bool tsn2_lt_vd(TsnV a, double y) { return __builtin_expect(tsn2_isnum(a), 1) ? tsn2_d(a) < y : tsn2_cmp_lt(a, tsn2_numr(y)) == 1; }
static inline __attribute__((always_inline)) bool tsn2_le_dv(double x, TsnV b) { return __builtin_expect(tsn2_isnum(b), 1) ? x <= tsn2_d(b) : tsn2_cmp_lt(b, tsn2_numr(x)) == 0; }
static inline __attribute__((always_inline)) bool tsn2_le_vd(TsnV a, double y) { return __builtin_expect(tsn2_isnum(a), 1) ? tsn2_d(a) <= y : tsn2_cmp_lt(tsn2_numr(y), a) == 0; }
static inline __attribute__((always_inline)) bool tsn2_seq_dv(double x, TsnV b) { return tsn2_isnum(b) && x == tsn2_d(b); }
static inline __attribute__((always_inline)) TsnV tsn2_add_dv(double x, TsnV b) { return __builtin_expect(tsn2_isnum(b), 1) ? tsn2_numr(x + tsn2_d(b)) : tsn2_add_slow(tsn2_numr(x), b); }
static inline __attribute__((always_inline)) TsnV tsn2_add_vd(TsnV a, double y) { return __builtin_expect(tsn2_isnum(a), 1) ? tsn2_numr(tsn2_d(a) + y) : tsn2_add_slow(a, tsn2_numr(y)); }
TSN2_FN __attribute__((noinline)) bool tsn2_stricteq_slow(TsnV a, TsnV b) {
  if (tsn2_isstr(a) && tsn2_isstr(b)) return tsn2_str_eq(tsn2_s(a), tsn2_s(b));
  if (tsn2_isbig(a) && tsn2_isbig(b)) { TSN2_BIGSTAT('E', a, b); return tsn2_big_cmp_v(tsn2_b(a), tsn2_b(b)) == 0; }
  return a == b;
}
// `a === b`: numbers, the same value, strings of different lengths or both interned inline; the rest out of line
static inline __attribute__((always_inline)) bool tsn2_stricteq(TsnV a, TsnV b) {
  if (tsn2_isnum(a) && tsn2_isnum(b)) return tsn2_d(a) == tsn2_d(b);
  if (a == b) return true;   // (not two numbers: the same value)
  if (tsn2_isstr(a) && tsn2_isstr(b)) {
    TsnStr2 *x = tsn2_s(a), *y = tsn2_s(b);
    uint32_t n = x->len;
    if (n != y->len || (x->interned && y->interned)) return false;
    if (x->hash && y->hash && x->hash != y->hash) return false;
    if (__builtin_expect(x->kind == TSN2_S1 && y->kind == TSN2_S1, 1)) {
      if (n <= 16) return tsn2_mem_eq(x->b, y->b, n);
      if (x->b[0] != y->b[0]) return false;
    }
  } else if (!(tsn2_isbig(a) && tsn2_isbig(b))) return false;
  return tsn2_stricteq_slow(a, b);
}
// SameValueZero (Map / Set keys, Array.prototype.includes)
TSN2_FN bool tsn2_samevaluezero(TsnV a, TsnV b) {
  if (tsn2_isnum(a) && tsn2_isnum(b)) { double x = tsn2_d(a), y = tsn2_d(b); return x == y || (x != x && y != y); }
  return tsn2_stricteq(a, b);
}
static inline bool tsn2_isbool(TsnV v) { return v == TSN2_TRUE || v == TSN2_FALSE; }
TSN2_FN __attribute__((noinline)) bool tsn2_looseeq_slow(TsnV a, TsnV b) {
  if (tsn2_isnum(a) && tsn2_isnum(b)) return tsn2_d(a) == tsn2_d(b);
  if (tsn2_nullish(a) || tsn2_nullish(b)) return tsn2_nullish(a) && tsn2_nullish(b);
  bool oa = TSN2_TOP(a) > TSN2_STR && !tsn2_issym(a), ob = TSN2_TOP(b) > TSN2_STR && !tsn2_issym(b);
  if (oa && ob) return a == b;
  if (oa) a = tsn2_toprim(a, 0);
  if (ob) b = tsn2_toprim(b, 0);
  if ((oa || ob) && (tsn2_nullish(a) || tsn2_nullish(b))) return tsn2_nullish(a) && tsn2_nullish(b);
  if (tsn2_isbig(a) || tsn2_isbig(b)) { TSN2_BIGSTAT('Q', a, b); return tsn2_big_looseeq(a, b); }
  if (tsn2_issym(a) || tsn2_issym(b)) return a == b;
  if (tsn2_isstr(a) && tsn2_isstr(b)) return tsn2_str_eq(tsn2_s(a), tsn2_s(b));
  if (tsn2_isbool(a) && tsn2_isbool(b)) return a == b;
  return tsn2_tonum(a) == tsn2_tonum(b);
}
// `a == b`. Against a null or undefined gcc sees as a constant (`x == null`, `x != undefined`, optional chaining's and `??`'s
// test after lowering) it is the nullish test inline: null and undefined equal each other and nothing else (no ToPrimitive)
static inline __attribute__((always_inline)) bool tsn2_looseeq(TsnV a, TsnV b) {
  if (__builtin_constant_p(b) && tsn2_nullish(b)) return tsn2_nullish(a);
  if (__builtin_constant_p(a) && tsn2_nullish(a)) return tsn2_nullish(b);
  return __builtin_expect(tsn2_isnum(a) && tsn2_isnum(b), 1) ? tsn2_d(a) == tsn2_d(b) : tsn2_looseeq_slow(a, b); }

#include "tsn2_obj.h"
#include "tsn2_cat.h"   // a + b + c of strings
#include "tsn2_gc_impl.h"
#include "tsn2_fncnt.h"  // TSN_V2_FN_COUNT entry counters, exit reports
#include "tsn2_opt.h"
#include "tsn2_priv.h"  // private fields
#include "tsn2_littree.h"  // constant literal trees
#include "tsn2_pack.h"   // sections kept compressed in the file until read (split programs)
#include "tsn2_entry.h"  // shared [[Call]] entries of functions no loop runs (src/emit_c_entry.rs)
#include "tsn2_srcpos.h" // compressed source text, position tables
#include "tsn2_fnsrc.h"  // Function.prototype.toString source text

TSN2_FN TsnV tsn2_typeof(TsnV v) {
  static const char *const names[8] = { "function", "number", "string", "bigint", "undefined", "boolean", "symbol", "object" };
  static TsnV strs[8];   // interned (permanent) strings
  int i = tsn2_isnum(v) ? 1 : tsn2_isstr(v) ? 2 : tsn2_isobj(v) ? (tsn2_o(v)->hc->kind == TSN2_K_FUNC || (tsn2_o(v)->hc->kind == TSN2_K_PROXY && tsn2_iscallable(v)) ? 0 : 7) : tsn2_isbig(v) ? 3 : v == TSN2_UNDEF ? 4 : tsn2_isbool(v) ? 5 : tsn2_issym(v) ? 6 : 7;
  if (!strs[i]) strs[i] = tsn2_cs(names[i]);
  return strs[i];
}

#include "tsn2_lib.h"
#include "tsn2_inspect.h"
#include "tsn2_exc.h"
#include "tsn2_loop.h"
#include "tsn2_async.h"
#include "tsn2_lib2.h"   // after exc / async: it raises through the pending flag
#include "tsn2_types.h"   // TSN_V2_TYPES (src/types.rs)
#include "tsn2_stack.h"  // Error.stack frames (w-v2lib)
#include "tsn2_pic.h"    // receivers of the prototype-chain cache
#include "tsn2_acccnt.h" // TSN_V2_ACC_COUNT
#include "tsn2_assume.h" // TSN_V2_OPT=assume (src/assume.rs)
#include "tsn2_esc.h"    // TSN_V2_ESC_COUNT (escape census)
#include "tsn2_stk.h"    // objects on the C stack (TSN_V2_OPT=stack)
#include "tsn2_contract.h" // TSN_V2_CONTRACT (src/predict_contract.rs)
#include "tsn2_cold.h"   // out-of-line twins of inline fast paths
#endif
