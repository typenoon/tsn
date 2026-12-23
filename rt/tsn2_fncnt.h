// Function entry counters (TSN_V2_FN_COUNT=1 at build time, src/fncount.rs): every emitted function (module inits
// too) owns one TSN2_FNCNT entry in section tsn2_fncnt and bumps its 32-bit counter on entry. At exit, process.exit and
// SIGINT/SIGTERM/SIGHUP/SIGQUIT the runtime appends `<fn id>\t<count>\t<module>\t<name>\t<init order>\t<gc bytes>\t<malloc bytes>` per function to
// $TSN_V2_FN_COUNT_OUT (stderr when unset). Programs built without the flag have no entries and print nothing.
// The same exit points print the collector's statistics (TSN2_GC_STATS=1, tsn2_gc_impl.h) and the memory census
// (TSN2_HEAP_CENSUS=1, tsn2_census.h).
#ifndef TSN2_FNCNT_H
#define TSN2_FNCNT_H
#ifndef __APPLE__
#include <malloc.h>
#endif

// module inits also record, at their first entry, their order and the GC / malloc bytes allocated so far (the report
// attributes to each init the growth until the next init starts: tools/pi/fncount-report.py)
typedef struct TsnFnCnt2 { uint32_t n, seq; uint64_t id; const char *where; /* "module\tname" */ uint64_t gc0, m0; } TsnFnCnt2;
TSN2_SEC_BOUNDS(TsnFnCnt2, tsn2_fncnt);
TSN2_FN void tsn2_gc_report(void);
void tsn2_census_report(void);   // tsn2_census.h (the runtime unit)

TSN2_VAR uint32_t tsn2_fncnt_seq;
TSN2_FN void tsn2_fncnt_init(TsnFnCnt2 *e) {
  if (e->seq) return;
  e->seq = ++tsn2_fncnt_seq;
  e->gc0 = tsn2_gc.alloc_bytes + tsn2_gc.young_bytes + (size_t)(tsn2_gc.top - tsn2_gc.hole_start);
#if defined(__GLIBC__) && (__GLIBC__ > 2 || (__GLIBC__ == 2 && __GLIBC_MINOR__ >= 33))
  struct mallinfo2 m = mallinfo2(); e->m0 = m.uordblks + m.hblkhd;
#endif
}
TSN2_FN void tsn2_fncnt_dump(void) {
  if (!__start_tsn2_fncnt || __start_tsn2_fncnt == __stop_tsn2_fncnt) return;
  const char *p = getenv("TSN_V2_FN_COUNT_OUT");
  FILE *f = p && *p ? fopen(p, "a") : stderr;
  if (!f) return;
  for (TsnFnCnt2 *e = __start_tsn2_fncnt; e < __stop_tsn2_fncnt; e++)
    fprintf(f, "%016llx\t%u\t%s\t%u\t%llu\t%llu\n", (unsigned long long)e->id, e->n, e->where, e->seq, (unsigned long long)e->gc0, (unsigned long long)e->m0);
  if (f != stderr) fclose(f); else fflush(f);
}
// once per process: whichever exit point comes first
// (from a signal handler: no census, it collects)
TSN2_VAR bool tsn2_exit_reported;
TSN2_FN void tsn2_exit_reports_from(bool sig) {
  if (tsn2_exit_reported) return;
  tsn2_exit_reported = true;
  tsn2_gc_report();
  if (!sig) tsn2_census_report();
  tsn2_fncnt_dump();
}
TSN2_FN void tsn2_exit_reports(void) { tsn2_exit_reports_from(false); }
#include "tsn2_census.h"
#if TSN2_RT_UNIT && !defined(TSN2_EMBED)   // a registration: once per program (the runtime unit), tsn2_linkage.h
__attribute__((constructor)) TSN2_FN void tsn2_exit_reports_init(void) { atexit(tsn2_exit_reports); }
#endif
#endif
