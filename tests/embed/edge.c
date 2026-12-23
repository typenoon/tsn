/* Build the companion module with tsn build --staticlib edge.ts -o libedge.a.
 * Also run this test under TSN2_GC_STRESS=1 to stress subview lifetimes. */
#include "libedge.h"
#include <math.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(expr) do { \
    if (!(expr)) { \
        fprintf(stderr, "edge.c:%d: %s failed\n", __LINE__, #expr); \
        exit(1); \
    } \
} while (0)

static struct {
    unsigned bytes, words, floats, echoes, errors, nested;
    uint8_t enabled;
} calls;

static int verify_bytes(void *ctx, const uint8_t *u, size_t nu,
                        const uint8_t *c, size_t nc, const int8_t *i, size_t ni,
                        uint8_t *out) {
    CHECK(ctx == &calls && out);
    CHECK(nu == 2 && nc == 2 && ni == 2 && u && c && i);
    CHECK(u[0] == 0 && u[1] == UINT8_MAX);
    CHECK(c[0] == UINT8_MAX && c[1] == 0);
    CHECK(i[0] == INT8_MIN && i[1] == INT8_MAX);
    ++calls.bytes;
    *out = 1;
    return 0;
}

static int verify_words(void *ctx, const uint16_t *u, size_t nu,
                        const int16_t *i, size_t ni, const uint32_t *w, size_t nw,
                        const int32_t *s, size_t ns, uint8_t *out) {
    CHECK(ctx == &calls && out);
    CHECK(nu == 2 && ni == 2 && nw == 2 && ns == 2 && u && i && w && s);
    CHECK(u[0] == UINT16_MAX && u[1] == 257);
    CHECK(i[0] == INT16_MIN && i[1] == INT16_MAX);
    CHECK(w[0] == UINT32_MAX && w[1] == UINT32_C(0x80000001));
    CHECK(s[0] == INT32_MIN && s[1] == INT32_MAX);
    ++calls.words;
    *out = 1;
    return 0;
}

static int verify_floats(void *ctx, const float *f, size_t nf,
                         const double *d, size_t nd, uint8_t *out) {
    CHECK(ctx == &calls && out);
    CHECK(nf == 2 && nd == 2 && f && d);
    CHECK(f[0] == -1.25f && f[1] == 0.125f);
    CHECK(d[0] == 0.0 && signbit(d[0]) && d[1] == 4294967296.5);
    ++calls.floats;
    *out = 1;
    return 0;
}

static int echo_handle(void *ctx, uint32_t id, uint8_t enabled, uint32_t *out) {
    CHECK(ctx == &calls && out);
    ++calls.echoes;
    calls.enabled = enabled;
    *out = id;
    return 0;
}

static int fail_host(void *ctx, double *out) {
    CHECK(ctx == &calls && out);
    ++calls.errors;
    *out = 42;
    return 73;
}

static void rejected_calls(void) {
    double value;
    int pending;
    CHECK(tsn_export_ping(41, &value) == TSN_ERR_STATE);
    CHECK(tsn_embed_step(&pending) == TSN_ERR_STATE);
    CHECK(tsn_embed_close() == TSN_ERR_STATE);
}

static int try_reentry(void *ctx, uint8_t *out) {
    CHECK(ctx == &calls && out);
    ++calls.nested;
    rejected_calls();
    *out = 1;
    return 0;
}

static void *wrong_thread(void *arg) {
    (void)arg;
    rejected_calls();
    return NULL;
}

static void ping(void) {
    double value = 0;
    CHECK(tsn_export_ping(41, &value) == 0 && value == 42);
}

static void recover(void) {
    const char *error = tsn_embed_last_error();
    CHECK(error && *error);
    ping();
}

static void check_views(void) {
    uint8_t u[] = {7, 0, UINT8_MAX, 6}, c[] = {1, 23, 45, 6};
    int8_t i[] = {7, INT8_MIN, INT8_MAX, 6};
    uint16_t u16[] = {7, UINT16_MAX, 257, 6};
    int16_t i16[] = {7, INT16_MIN, INT16_MAX, 6};
    uint32_t u32[] = {7, 8, UINT32_MAX, UINT32_C(0x80000001), 6};
    int32_t i32[] = {7, INT32_MIN, INT32_MAX, 6};
    float f[] = {7, -1.25f, 0.125f, 6};
    double d[] = {7, -0.0, 4294967296.5, 6};

    CHECK(tsn_export_saveBytes(u, 4, c, 4, i, 4) == 0);
    CHECK(c[1] == 23 && c[2] == 45);
    CHECK(tsn_export_saveWords(u16, 4, i16, 4, u32, 5, i32, 4) == 0);
    CHECK(tsn_export_saveFloats(f, 4, d, 4) == 0);
    /* Invalid later arguments must prevent the TS function from running. */
    CHECK(tsn_export_saveFloats(f, 2, NULL, 4) == TSN_ERR_ARGUMENT);
    recover();
    double length = -1;
    CHECK(tsn_export_viewLength(NULL, 0, &length) == 0 && length == 0);
    CHECK(tsn_export_viewLength(d, SIZE_MAX, &length) == TSN_ERR_ARGUMENT);
    recover();

    memset(u, 0, sizeof u);
    memset(c, 0, sizeof c);
    memset(i, 0, sizeof i);
    memset(u16, 0, sizeof u16);
    memset(i16, 0, sizeof i16);
    memset(u32, 0, sizeof u32);
    memset(i32, 0, sizeof i32);
    memset(f, 0, sizeof f);
    memset(d, 0, sizeof d);
    for (unsigned frame = 1; frame <= 4; ++frame) {
        double sum;
        int pending = -1;
        uint8_t ok = 0;
        CHECK(tsn_export_pressure(&sum) == 0 && sum == 2080);
        CHECK(tsn_embed_step(&pending) == 0 && pending == 0);
        CHECK(tsn_export_readViews(&ok) == 0 && ok == 1);
        CHECK(calls.bytes == frame && calls.words == frame && calls.floats == frame);
    }
    uint8_t ignored;
    CHECK(tsn_export_wrongKind(&ignored) == TSN_ERR_EXCEPTION && calls.bytes == 4);
    recover();
}

static void check_handles(void) {
    uint32_t id;
    CHECK(tsn_export_roundTrip(UINT32_MAX, 1, &id) == 0 && id == UINT32_MAX);
    CHECK(calls.echoes == 1 && calls.enabled == 1);
    CHECK(tsn_export_roundTrip(0, 0, &id) == 0 && id == 0);
    CHECK(calls.echoes == 2 && calls.enabled == 0);
    CHECK(tsn_export_roundTrip(0, 2, &id) == TSN_ERR_ARGUMENT && calls.echoes == 2);
    recover();
    const double invalid[] = {-1.0, 0.5, 4294967296.0, NAN, INFINITY};
    for (size_t j = 0; j < sizeof invalid / sizeof *invalid; ++j) {
        CHECK(tsn_export_toHandle(invalid[j], &id) == TSN_ERR_RESULT);
        recover();
        CHECK(tsn_export_passHandle(invalid[j], &id) == TSN_ERR_EXCEPTION);
        CHECK(calls.echoes == 2);
        recover();
    }
}

int main(void) {
    const tsn_host host = {
        .userdata = &calls,
        .host_verifyBytes = verify_bytes,
        .host_verifyWords = verify_words,
        .host_verifyFloats = verify_floats,
        .host_echoHandle = echo_handle,
        .host_failHost = fail_host,
        .host_tryReentry = try_reentry,
    };
    rejected_calls();
    tsn_host incomplete = host;
    incomplete.host_failHost = NULL;
    CHECK(tsn_embed_init(&incomplete) == TSN_ERR_ARGUMENT);
    CHECK(tsn_embed_init(&host) == 0);
    CHECK(tsn_embed_init(&host) == TSN_ERR_STATE);
    ping();
    check_views();
    check_handles();

    CHECK(tsn_export_ping(41, NULL) == TSN_ERR_ARGUMENT);
    recover();
    double n;
    CHECK(tsn_export_hostError(&n) == TSN_ERR_EXCEPTION && calls.errors == 1);
    recover();
    CHECK(tsn_export_scriptError() == TSN_ERR_EXCEPTION);
    recover();

    uint8_t ok = 0;
    CHECK(tsn_export_reenter(&ok) == 0 && ok == 1 && calls.nested == 1);
    ping();
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, wrong_thread, NULL) == 0);
    CHECK(pthread_join(thread, NULL) == 0);
    ping();

    CHECK(tsn_embed_close() == 0);
    rejected_calls();
    CHECK(tsn_embed_init(&host) == TSN_ERR_STATE);
    puts("embedding edge cases passed");
    return 0;
}
