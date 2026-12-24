# Calling TypeScript from a native host

`tsn build --staticlib` turns a TypeScript entry and its dependencies into a native
archive with a generated C header. The host owns `main`, input, rendering and
the schedule. The module keeps its state across calls. This experimental
interface has been tested on Linux x86-64. Rebuild callers against the header
from the same build whenever the interface or compiler changes.

## Try it

In a directory with a working TypeScript project, save this as `game.ts`.

```ts
type TsnHandle = number
declare function draw(surface: TsnHandle, xy: Float32Array): void

const position = new Float32Array([10, 20])

export function frame(surface: TsnHandle, right: boolean): number {
    if (right) position[0] += 1
    draw(surface, position)
    return position[0]
}
```

Save the host as `host.c`.

```c
#include "libgame.h"
#include <stdio.h>

static int draw(void *ctx, uint32_t surface, const float *xy, size_t count) {
    (void)ctx;
    if (surface != 1 || count != 2) return 1;
    printf("(%g, %g)\n", xy[0], xy[1]);
    return 0;
}

int main(void) {
    tsn_host host = { .host_draw = draw };
    if (tsn_embed_init(&host)) {
        fprintf(stderr, "%s\n", tsn_embed_last_error());
        return 1;
    }
    int status = TSN_OK;
    for (int i = 0; i < 3; ++i) {
        double x;
        int pending;
        status = tsn_export_frame(1, i != 0, &x);
        if (!status) status = tsn_embed_step(&pending);
        if (status) {
            fprintf(stderr, "%s\n", tsn_embed_last_error());
            break;
        }
    }
    int close_status = tsn_embed_close();
    return status || close_status;
}
```

```sh
tsn build --staticlib game.ts -o libgame.a
cc -std=c11 -ffp-contract=off host.c libgame.a -lm -ldl -pthread -o host
./host
```

Expect `(10, 20)`, `(11, 20)` and `(12, 20)` on separate lines. The compiler
uses the C backend at `-O2`, a native compiler and `ar`. Run with `-v` for
link flags. For a faster development build, pass `--cc-flag -O0`. Choose a
dedicated output name. The driver checks the sibling header and links a
probe before replacing the output pair. It never runs that probe.

The [Rust example](../examples/embed/host.rs) mirrors the generated layout
with `#[repr(C)]` and `extern "C"`. From the repository root, run

```sh
examples/embed/run.sh DDWWDAS
```

This sends one scripted key per frame. TypeScript updates the position and
calls Rust to draw a sprite in a 160 × 96 CPU framebuffer. The example saves
the last frame in `frame.ppm` in the working directory. It needs `rustc` and
a matching `tsn` on `PATH` (or set `TSN` to an absolute executable path).
It requires no display or GPU.

Run `tsn audit --staticlib game.ts` to analyze the same exports without
building the archive. The compiler uses the argument types enforced by the
C wrappers together with any calls from TypeScript.

## Memory and latency

The static library starts with a 1 MiB allocation budget for the young
generation. It adapts automatically. At collection time the runtime estimates
pressure from the budget and the number of completed host calls that allocated
since the last collection. An empty event loop step does not count.

- At roughly 4 KiB or less per allocating call, the budget halves toward 1 MiB.
- Between 4 and 8 KiB it stays steady.
- Above 8 KiB, or during a long call with no intervening returns, minor
  collections can grow the budget as in a standalone program.

This heuristic trades collection frequency against memory and occasional
pauses. It sets neither a memory limit nor a frame deadline. To hold the
budget fixed, set `TSN2_GC_NURSERY` before startup, for example
`TSN2_GC_NURSERY=2M ./host`. Standalone executables keep their existing
defaults.

## What crosses the boundary

Use a `.ts` or `.mts` entry. Directly export each function the host should
call. Declare callbacks as top-level, unexported `declare function` statements
in the entry. Their names must be distinct from built-in globals. The compiler
registers them on the global object before user modules execute, so initialization
can already call them. Use a small entry to wrap other modules.

- Use fixed, named, synchronous functions with explicit parameter and result
  annotations. Names start with an ASCII letter and contain at most 80 ASCII
  letters, digits or underscores. Use plain parameters and one signature.
- Keep generics, overloads, default values, rest parameters, re-exports,
  classes and async functions behind that interface. Type aliases and
  interfaces may be exported. Module initialization must be synchronous.
  The decorator transform, Forge, `--strip` and dependencies that need
  additional native archives such as net or ICU are unsupported here.
- Use the generated declarations, including their order. Exports are named
  `tsn_export_NAME`. A callback is `host_NAME` in `tsn_host`, takes `userdata`
  first, and returns zero on success. A nonzero callback status raises a
  TypeScript exception. A Rust panic or a C++ exception must be caught inside
  the callback.

| TypeScript | C argument | Result |
| --- | --- | --- |
| `number` | `double` | `double *out` |
| `boolean` | `uint8_t`, either 0 or 1 | `uint8_t *out` |
| local `type TsnHandle = number` | `uint32_t` | `uint32_t *out` |
| `void` | unavailable | no output parameter |
| numeric typed array | `const T *data, size_t count` | unavailable |

The host maintains its own resource table. Handles must be integers in
`[0, 4294967295]`. TypeScript sees a numeric ID. Validate the ID and the
resource lifetime in every callback. Never put a pointer into a handle.

Arrays support `Int8Array`, `Uint8Array`, `Uint8ClampedArray`, `Int16Array`,
`Uint16Array`, `Int32Array`, `Uint32Array`, `Float32Array` and `Float64Array`.
Use the corresponding fixed-width C integers, `float` and `double`. Both
unsigned byte views use `uint8_t`. Lengths count elements.

* Host → TypeScript copies the input to an owned typed array. Supply readable,
  aligned storage of the declared size, below 4 GiB. The input pointer may be
  null for an empty array. TypeScript can retain or modify the copy.
* TypeScript → host lends the exact subview, including its byte offset, only
  during the synchronous callback. Copy data needed after return. Respect the
  view length even if the buffer is larger. Shared or detached storage is
  rejected. Exported functions and queued closures stay reachable across GC.

## Lifetime and scheduling

Link one module per process. Use a single host thread. The collector scans
the active runtime stack and writable static data of the linked image,
including host globals. Do not concurrently mutate that static storage.

1. Call `tsn_embed_init(&host)` once, or pass `NULL` if there are no callbacks.
   The table is copied. Its function pointers and `userdata` must remain valid
   until close. A missing required callback is rejected before startup and
   may be corrected. A module that throws during initialization is closed.
2. Call exported functions on the initializing thread. Provide an output
   pointer for each non-void result. Read the result only on success. The
   host may make many calls between turns. Calls from a callback, other
   threads or outside the active lifetime are rejected.
3. Call `tsn_embed_step(&pending)` when the host is ready to run queued work.
   Each call dispatches up to 1,024 jobs across microtasks, next ticks, due
   timers and immediates. It does not sleep for future timers. A nonzero
   `pending` signals queued or referenced work, possibly a future timer.
   Schedule another turn from the host loop. Avoid busy-waiting on this flag.
   A single callback can still block. There is no wall-clock deadline.
4. Call `tsn_embed_close()` to discard pending work, release the GC mappings
   and invalidate the interface. No exit listeners run. Some intern tables and
   native caches live until process exit. Reinitialization is unsupported.

`TSN_OK` is zero. Errors distinguish state, invalid arguments, TypeScript
exceptions (including unhandled promise rejections), and invalid results.
Read `tsn_embed_last_error()` immediately on the same thread. Its diagnostic
buffer holds at most 1,023 bytes and changes on later calls. After an export
or step throws, the host may continue. Earlier side effects remain visible.

Use trusted scripts. Embedding provides no sandbox or crash isolation.
Fatal runtime failures such as out-of-memory errors can still terminate the
process. Async descriptor polling, child watchers, signal handlers, terminal
mode changes and `process.exit` are unsupported. The embedder supplies its
own I/O and graphics integrations.

Run `tests/embed/run.sh` for C host tests with normal and forced GC, or
`tests/embed/run.sh --cc-flag -O0 --cc-flag -DTSN2_VERIFY` for a checked build.
