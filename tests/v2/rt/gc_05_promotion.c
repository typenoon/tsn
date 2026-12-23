// The promotion cursor is shared with direct old-space allocations. Keep a large
// run intact while smaller size classes fit, and reuse a retired cursor tail.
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
  char *small = hole(160), *medium = hole(320), *large = hole(512);
  char *hi = tsn2_gc.hi;
  char *first = old(161);
  assert(first == medium);
  tsn2_gc_verify();

  // Place a raw block in the same cursor, leaving exactly 1 KiB.
  char *copy = tsn2_promo_alloc(31);
  assert(copy == first + 161 * 8);
  TsnGcHdr2 *hd = (TsnGcHdr2 *)(void *)copy;
  hd->words = 30; hd->kind = TSN2_GK_RAW; hd->mark = tsn2_gc.epoch; hd->aux = 0;
  memset(copy + 8, 42, 30 * 8);
  tsn2_gc_verify();

  char *second = old(160);
  assert(second == small && tsn2_gc.big[0] == copy + 31 * 8);
  char *third = old(128);
  assert(third == copy + 31 * 8 && !tsn2_gc.big[0]);
  assert(tsn2_gc.big[tsn2_bin(512)] == large && tsn2_gc.hi == hi);
  assert(copy[31 * 8 - 1] == 42);
  tsn2_gc_verify();

  // With no larger competitor, keep looking inside a partially fitting bin.
  char *fourth = old(512);
  assert(fourth == large);
  char *partial = hole(129);
  hole(160);
  char *fifth = old(129);
  assert(fifth == partial);
  tsn2_gc_verify();
  puts("promotion order and cursor intact");
  return 0;
}
