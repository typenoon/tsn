#include "libparams.h"
#include <assert.h>

int main(void) {
    assert(tsn_embed_init(NULL) == TSN_OK);
    float x[] = {1, 2};
    double result;
    assert(tsn_export_update(x, 2, x, 2, 1, 0.5, 1, &result) == TSN_OK);
    assert(result == 27 && x[1] == 2);
    x[1] = 4;
    assert(tsn_export_update(x, 2, x, 2, 1, 1, 0, &result) == TSN_OK);
    assert(result == 36.5 && x[1] == 4);

    const uint32_t words[] = {UINT32_MAX, 1};
    assert(tsn_export_sum(words, 2, &result) == TSN_OK && result == 4294967296.0);
    assert(tsn_export_fromScript(&result) == TSN_OK && result == 3.75);
    uint8_t ok;
    assert(tsn_export_args(NULL, 0, 0.5, &ok) == TSN_OK && ok);
    assert(tsn_embed_close() == TSN_OK);
    return 0;
}
