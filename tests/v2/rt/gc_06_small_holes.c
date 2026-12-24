// Direct old-space allocation uses the same free lists and allocator as promotion.
#include "tsn2.h"
#include "tsn2_node.h"
#include <assert.h>

static char *hole(size_t g) {
  char *p = tsn2_top_take(g);
  tsn2_free_put(p, g);
  return p;
}

static char *old(size_t g) {
  return (char *)tsn2_alloc_old(TSN2_GK_RAW, (g - 1) * 8, true) - 8;
}

int main(int argc, char **argv) {
  (void)argc; (void)argv;
  tsn2_gc_init();
  // Cross the 4 MiB split threshold with real free blocks.
  const size_t count = (4u << 20) / (127 * 8) + 1;
  for (size_t i = 0; i < count; i++) hole(127);
  char *shorter = hole(63);
  char *source = hole(64);
  char *guard = hole(16);
  char *live = old(16);
  assert(live == guard);
  memset(live + 8, 42, 15 * 8);
  char *hi = tsn2_gc.hi;

  // A 63-granule block leaves only four granules. Cross the bitmap word
  // boundary to leave exactly five in the 64-granule block.
  char *first = old(59);
  assert(first == source);
  assert(tsn2_gc.bucket[63] == shorter && !tsn2_gc.bucket[64]);
  assert(tsn2_gc.bucket[5] == first + 59 * 8);
  assert(tsn2_gc.smallg == count * 127 + 63 + 5);
  tsn2_gc_verify();

  char *tail = old(5);
  assert(tail == first + 59 * 8 && tail + 40 == guard);
  for (size_t i = 8; i < 16 * 8; i++) assert(guard[i] == 42);
  size_t base = count * 127 + 63;
  assert(tsn2_gc.smallg == base && tsn2_gc.hi == hi);

  // A four-granule request can use 9 = 4 + 5, leaving the 8 intact.
  char *eight = hole(8), *nine = hole(9);
  char *small = old(4);
  assert(small == nine && tsn2_gc.bucket[8] == eight);
  char *rest = old(5), *whole = old(8);
  assert(rest == nine + 4 * 8 && whole == eight && tsn2_gc.smallg == base);

  // Reuse every size from 40 to 120 bytes, clearing its bit only on the last pop.
  for (size_t g = 5; g <= 15; g++) {
    char *a = hole(g), *b = hole(g);
    char *p = old(g);
    assert(p == a || p == b);
    assert(tsn2_gc.smallg == base + g && (tsn2_gc.bktmap[0] & (1ull << g)));
    char *q = old(g);
    assert(q == (p == a ? b : a));
    assert(tsn2_gc.smallg == base && !tsn2_gc.bucket[g]);
    assert(!(tsn2_gc.bktmap[0] & (1ull << g)));
  }
  tsn2_gc_verify();
  puts("small promotion holes reused");
  return 0;
}
