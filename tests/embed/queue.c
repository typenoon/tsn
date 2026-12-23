/* Build queue.ts with --staticlib -o libqueue.a. Run with and without GC stress. */
#define _POSIX_C_SOURCE 200809L
#include "libqueue.h"
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define CHECK(test) do { \
    if (!(test)) { \
        fprintf(stderr, "queue.c:%d: %s failed (%s)\n", __LINE__, #test, tsn_embed_last_error()); \
        return 1; \
    } \
} while (0)

static unsigned count;
static int record(void *ctx, double value) {
    (void)ctx;
    ++count;
    return value == (count <= 1100 ? count + 7 : count - 1100) ? 0 : 1;
}

int main(void) {
    tsn_host host = { .host_recordEvent = record };
    int pending = -1;
    double result = 0;
    CHECK(tsn_embed_init(&host) == TSN_OK);
    CHECK(tsn_embed_step(&pending) == TSN_OK && !pending);

    CHECK(tsn_export_fillQueue(7) == TSN_OK && count == 0);
    CHECK(tsn_embed_step(&pending) == TSN_OK && pending && count == 1024);
    CHECK(tsn_export_pressure(&result) == TSN_OK && result == 32);
    CHECK(tsn_embed_step(&pending) == TSN_OK && !pending && count == 1100);

    CHECK(tsn_export_microFailure() == TSN_OK);
    CHECK(tsn_embed_step(&pending) == TSN_ERR_EXCEPTION && count == 1100);
    CHECK(strstr(tsn_embed_last_error(), "micro failure"));
    CHECK(tsn_embed_step(&pending) == TSN_OK && !pending && count == 1101);
    CHECK(!*tsn_embed_last_error());

    CHECK(tsn_export_rejection() == TSN_OK);
    CHECK(tsn_embed_step(&pending) == TSN_ERR_EXCEPTION && count == 1102);
    CHECK(strstr(tsn_embed_last_error(), "unhandled failure"));
    CHECK(tsn_embed_step(&pending) == TSN_OK && !pending && count == 1102);

    CHECK(tsn_export_timerFailure() == TSN_OK);
    /* Let both timers become due before the host hands control to JS. */
    struct timespec delay = { .tv_nsec = 20000000 };
    while (nanosleep(&delay, &delay) < 0) CHECK(errno == EINTR);
    CHECK(tsn_embed_step(&pending) == TSN_ERR_EXCEPTION && count == 1102);
    CHECK(strstr(tsn_embed_last_error(), "timer failure"));
    CHECK(tsn_embed_step(&pending) == TSN_OK && !pending && count == 1103);

    /* A blocked pump would sleep for a minute. Close must discard both queues. */
    CHECK(tsn_export_future() == TSN_OK);
    alarm(5);
    CHECK(tsn_embed_step(&pending) == TSN_OK && pending && count == 1103);
    CHECK(tsn_export_fillQueue(0) == TSN_OK);
    CHECK(tsn_embed_close() == TSN_OK && count == 1103);
    alarm(0);
    CHECK(tsn_embed_step(&pending) == TSN_ERR_STATE);
    CHECK(tsn_export_microFailure() == TSN_ERR_STATE);
    CHECK(tsn_embed_close() == TSN_ERR_STATE);
    CHECK(tsn_embed_init(&host) == TSN_ERR_STATE);
    puts("EMBED_QUEUE_OK");
    return 0;
}
