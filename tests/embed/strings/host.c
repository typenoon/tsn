#include "libstrings.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

/* Byte lengths exclude the implicit trailing NUL in C string literals. */
#define ID "tile\0abcdefghijklmnop"
#define TITLE "\xe6\xb0\xb4" "0123456789abcdefgh" "\xf0\x9f\x98\x80"
#define LABEL TITLE ":" ID
static const uint8_t *expected;
static size_t expected_size;
static unsigned echoes, frames;
static int fail;

static int see_string(void *ctx, const uint8_t *value, size_t n) {
    (void)ctx;
    assert(n == expected_size && (!n || !memcmp(value, expected, n)));
    ++echoes;
    return 0;
}

static int see_frame(void *ctx, const uint8_t *id, size_t n,
                     const uint16_t *data, size_t count,
                     const uint8_t *title, size_t tn,
                     const uint8_t *label, size_t ln, uint8_t *out) {
    (void)ctx;
    assert(n == sizeof ID - 1 && !memcmp(id, ID, n));
    assert(count == 2 && data[0] == 300 && data[1] == 400);
    assert(tn == sizeof TITLE - 1 && !memcmp(title, TITLE, tn));
    assert(ln == sizeof LABEL - 1 && !memcmp(label, LABEL, ln));
    ++frames;
    *out = 1;
    return fail;
}

static void check(const uint8_t *p, size_t n, double units) {
    const unsigned before = echoes;
    expected = p;
    expected_size = n;
    double length = -1;
    assert(tsn_export_echo(p, n, &length) == TSN_OK);
    assert(length == units && echoes == before + 1);
}

static void reject(const uint8_t *p, size_t n) {
    const unsigned before = echoes;
    double length = -1;
    assert(tsn_export_echo(p, n, &length) == TSN_ERR_ARGUMENT);
    assert(length == -1 && echoes == before && strstr(tsn_embed_last_error(), "UTF-8"));
}

int main(void) {
    const tsn_host host = { .host_seeString = see_string, .host_seeFrame = see_frame };
    assert(tsn_embed_init(&host) == TSN_OK);
    check(NULL, 0, 0);
    /* Deliberately omit a C terminator and include a NUL in the payload. */
    const uint8_t bytes[] = {'a', 0, 'b'};
    check(bytes, sizeof bytes, 3);
    check((const uint8_t *)"caf\xc3\xa9", 5, 4);
    check((const uint8_t *)"\xef\xbb\xbf" TITLE, 3 + sizeof TITLE - 1, 22);
    check((const uint8_t *)"\xf4\x8f\xbf\xbf", 4, 2);

    /* A non-BMP character takes four ABI bytes and two JS code units. */
    double length = -1;
    assert(tsn_export_mixedLength((const uint8_t *)"\xf0\x9f\x98\x80", 4, &length) == TSN_OK && length == 2);
    assert(tsn_export_fromScript(&length) == TSN_OK && length == 3);

    reject(NULL, 1);
    reject(bytes, SIZE_MAX);
    reject(bytes, (1u << 29) - 23);
    reject((const uint8_t *)"\x80", 1);
    reject((const uint8_t *)"\xc0\x80", 2);
    reject((const uint8_t *)"\xe0\x80\x80", 3);
    reject((const uint8_t *)"\xed\xa0\x80", 3);
    reject((const uint8_t *)"\xf0\x90\x80", 3);
    reject((const uint8_t *)"\xf4\x90\x80\x80", 4);
    assert(tsn_export_badCast() == TSN_ERR_EXCEPTION && echoes == 5);
    expected = (const uint8_t *)"\xef\xbf\xbd" "A" "\xef\xbf\xbd\xf0\x9f\x98\x80";
    expected_size = 11;
    assert(tsn_export_broken() == TSN_OK && echoes == 6);

    uint8_t key[] = "<<" ID ">>", title[] = "<<" TITLE ">>";
    uint16_t data[] = {0, 300, 400, 0};
    assert(tsn_export_save(key, sizeof key - 1, data, 4, title, sizeof title - 1) == TSN_OK);
    memset(key, 0, sizeof key);
    memset(title, 0, sizeof title);
    memset(data, 0, sizeof data);
    assert(tsn_export_save(key, sizeof key - 1, data, 4, (const uint8_t *)"\xff", 1) == TSN_ERR_ARGUMENT);
    uint8_t ok = 0;
    fail = 7;
    assert(tsn_export_replay(&ok) == TSN_ERR_EXCEPTION && ok == 0 && frames == 1);
    assert(strstr(tsn_embed_last_error(), "seeFrame"));
    fail = 0;
    for (unsigned i = 0; i < 16; ++i) {
        ok = 0;
        assert(tsn_export_replay(&ok) == TSN_OK && ok == 1 && frames == i + 2);
    }
    assert(tsn_embed_close() == TSN_OK);
    puts("embedding strings passed");
    return 0;
}
