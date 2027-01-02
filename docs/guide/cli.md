# CLI & build modes

tsn has a one-command driver (`tsn run`, `tsn build … -o`) and a lower-level mode that only writes C (`tsn build <project>` without `-o`).

## Commands

```text
tsn run   [options] <entry.ts | tsconfig.json | dir> [--] [args...]
tsn build [options] <entry.ts | tsconfig.json | dir> -o <executable>
tsn build <entry.ts | tsconfig.json | dir>                  # write the C only ($TSN_OUT, default out.c)
tsn check [--format json] <entry.ts | tsconfig.json | dir>
tsn audit [--staticlib] [--temps] [--all] [--format json] <entry.ts | tsconfig.json | dir>
tsn explain <TSNxxxx | --list>
```

Sources: `USAGE` and `main` in `src/driver.rs`, and the dispatch at the top of `main_inner` in `src/main.rs`. For the project argument, see [tsconfig.md](tsconfig.md#what-the-project-argument-can-be).

---

## `tsn run` and `tsn build -o`

`tsn run` compiles the project to C, compiles and links the C with `tools/v2-rtpgo-cc.sh`, caches the executable by a content fingerprint, and runs it. `tools/v2-rtpgo-cc.sh` links the prebuilt, profile-optimized runtime unit when `rt/prof/` has a profile matching the program's runtime configuration and GCC version; otherwise it compiles the program as one file (`src/driver.rs`). A later `tsn run` with no change finds the cached executable and starts it at once.

| Option | Meaning |
|---|---|
| `-o <file>` | (`build`) Write the executable instead of running it. |
| `--watch`, `-w` | (`run`) Rebuild and rerun when a source file changes. |
| `--no-cache` | Always rebuild. |
| `--release` | The C backend, optimized by the C compiler: slower to build, smaller and faster to run. |
| `--strip` | (`build`) Strip the executable after linking (`strip -x` on macOS, `strip` on Linux). A missing `strip` is a warning: the executable is complete, only larger. |
| `--backend c\|forge` | The code generator. The default is Forge where it is available (Linux x86_64/arm64, macOS arm64); `--release` always builds with the C backend. |
| `--cc-flag <F>` | Pass `F` to the C compiler. Can be repeated. |
| `--format json` | Diagnostics as JSON. |
| `--max-errors <N>` | Print at most N diagnostics. The default is 200, and 0 means no limit (`src/diag/mod.rs`). |
| `--color always` | Force colored diagnostics. Any other value turns color off. By default, color is on for a terminal when `NO_COLOR` is unset (`src/diag/mod.rs`). |
| `-v`, `--verbose` | Say what the driver does (cache hit, build, link) on stderr. |

Everything after the entry belongs to the program, and a leading `--` is dropped:

```bash
tsn run app.ts -- --port 8080
```

> **Module resolution and the cache.** The compiler records package manifests and paths it tried before selecting a module. For example, if `./a` resolves to `./a/index.ts`, adding `./a.ts` triggers a rebuild. The same dependency list drives `--watch`. Adding an unrelated file in that directory does not invalidate this lookup.

---

## Split builds (`TSN_V2_SPLIT`)

`TSN_V2_SPLIT=<dir>` writes the program as multiple C translation units instead of one file. The C compiler then runs in parallel, and an edit recompiles only the units whose text changed (`src/emit_c_split.rs`, module comment):

- There is one unit per source module. A module whose C is over 4 MiB (`SPLIT_BYTES`) is split into 2^n parts by a hash of each function's id.
- `main.c` holds `main` and the static string intern table. The runtime is one more unit (`rt/tsn2_rt.c`), compiled once.
- A generated `Makefile` compiles changed units in parallel and links `prog`. Files are only rewritten when their text changes.

```bash
TSN_V2_SPLIT=build/units tsn build tsconfig.json
make -C build/units -j RT="$PWD/rt" LIBS="$(tools/v2-libs.sh build/units/main.c)"
./build/units/prog
```

Split builds link non-PIE by default on Linux x86-64 so that start-up performs no relocations. `TSN_V2_PIE=1` builds a PIE instead (`src/emit_c_split.rs`, `makefile`; [design-v2-ir.md](../design-v2-ir.md) §10.1).

### Compiling WebAssembly modules in parallel

When a program uses the WebAssembly runtime, tsn finds embedded byte constants and reads any files listed in `TSN_V2_WASM` (separated by `:`). Supply the same bytes at runtime. From the source tree, with a matching compiler on `PATH`, run

```bash
TSN_V2_WASM=physics.wasm TSN_V2_SPLIT=build/c TSN_OUT=build/main.c tsn build app.ts
make -C build/c -j4 RT="$PWD/rt" CFLAGS="-O2 -ffp-contract=off" LIBS="$(bash tools/v2-libs.sh build/c/main.c)"
```

In split mode tsn groups whole Wasm functions in order. A group closes when its generated bodies reach `TSN_V2_WASM_PART_BYTES` (default `1000000`). This is a soft target. A single function may exceed it, declarations and tables add space, and each module has at most 256 C files. Small modules stay in one file. Set the variable to `0` for one C file per Wasm module. It has no effect on a single-file build.

The split directory includes `wasm.json`. Read it after a successful build to identify every module and its C files. The top-level object has `version: 1` and a `modules` array, empty when there are no modules. Identical bytes share one entry even when loaded from several paths.

| Field | Meaning |
| --- | --- |
| `id`, `hash`, `bytes` | Generated symbol prefix, the two 64-bit runtime hashes concatenated as 32 lowercase hex digits, and the original byte count. Use the hash for matching only. It provides no integrity guarantee. |
| `sources` | Array of `{kind, path}` pairs. A `file` path is the argument supplied to `TSN_V2_WASM`. An `inline` path identifies a source file containing a byte constant. Paths can be absolute. |
| `files` | C basenames relative to the split directory. The first file owns registration. Link every file once, including the registration object if you build a static archive. |
| `status`, `reason` | `ok` has a null reason. `simd`, `unsupported` and `invalid` have a diagnostic string. An invalid inline candidate is recorded for runtime validation. Invalid external input fails the build. |

The generated Makefile already includes these files. A custom build can use the lists directly. Keep each registration object in the final link even when there are no direct calls to it. An unchanged module can reuse its objects across host edits with the same flags and headers. Changing its bytes changes the names of all its parts. See the [split-output and Rapier tests](../../tools/wasm/README.md).

### Cross-compiling split C for Android arm64

Generate fresh C and use the matching `rt/` headers. The C target selects ELF or Mach-O section names. The generated Makefile still has host defaults, so clear the host linker and post-processing flags. For a program with no extra native dependencies, set `ANDROID_NDK_BIN` to the NDK LLVM toolchain's absolute `bin` path and run from the tsn source tree.

```bash
TSN_V2_PIE=1 TSN_V2_SPLIT=build/android tsn build app.ts
make -C build/android -j RT="$PWD/rt" CC="$ANDROID_NDK_BIN/aarch64-linux-android29-clang" \
  PIE= PIELD= PACK= FRAMES= ORDERLD= ALIGN= DEBUGSPLIT=: \
  CFLAGS="-O1 -ffp-contract=off -fPIE -ffunction-sections -fdata-sections" \
  LDFLAGS="-pie -Wl,--gc-sections"
```

Link the split units and runtime into the same ELF image. Android scans its readable, writable load segments for static references, including cached regular expressions. This works without `TSN2_EMBED`, which is for single-unit archives. NDK r27 Clang retains the registration tables under `--gc-sections`. With older compilers lacking `retain`, pass `-Wl,-z,nostart-stop-gc` to lld or use linker script `KEEP` rules.

Run `tools/test-split-elf.sh` with `ANDROID_NDK_BIN` and `qemu-aarch64` to check the PIE's section bounds and exercise the same objects with static Bionic under GC stress. With no NDK configured, the test runs the scanner on Linux with the usual start symbol hidden.

### Training a split build

Two optional profiles address different decisions. Clang IR PGO optimizes the emitted C and runtime. A tsn dispatch profile selects specific property reads and method calls during C emission, even inside callbacks. Both are off by default. Keep the same sources, build paths, compiler versions and target for training and use. Record a representative short run, then measure later frames and a second scene with the same profile. Check outputs, elapsed time and code size.

The following Bash commands use the [stereo traversal](../../bench/frame-dispatch/README.md) from the source tree on Linux. For LLVM PGO use a matched Clang, compiler-rt and `llvm-profdata`. For dispatch feedback alone you can set `cc=gcc` on Linux and skip the LLVM steps. For Android, set `ANDROID_NDK_BIN` as above, copy each executable to the device before running it and copy each profile back to the host before using it. The example uses no additional native libraries.

```bash
export TSN_V2_PIE=1
project=bench/frame-dispatch/main.ts
cc=clang
profdata=llvm-profdata
if [[ -n ${ANDROID_NDK_BIN:-} ]]; then
  cc="$ANDROID_NDK_BIN/aarch64-linux-android29-clang"
  profdata="$ANDROID_NDK_BIN/llvm-profdata"
fi
emit_split() {
  TSN_V2_SPLIT="$1" TSN_OUT="$1/main.c" tsn build "$project"
}
build_split() {
  make -C "$1" -j4 RT="$PWD/rt" CC="$cc" \
    PIE= PIELD= PACK= FRAMES= ORDERLD= ALIGN= DEBUGSPLIT=: \
    CFLAGS="-O2 -fPIC -fvisibility=hidden -ffp-contract=off -fno-strict-aliasing -ffunction-sections -fdata-sections" \
    LDFLAGS="-pie -Wl,--gc-sections" "${@:2}"
}
emit_split build/plain
build_split build/plain
```

**Clang IR PGO** uses the same split directory for both builds. `LLVMGEN=1` instruments all application units and the runtime and links the profile runtime. Wait for normal exit. Use a fresh output filename for each run. Merge multiple raw files by passing all of them to the same merge command. Keep zero counts, including for cold functions.

```bash
emit_split build/llvm
build_split build/llvm LLVMGEN=1
LLVM_PROFILE_FILE="$PWD/train.profraw" ./build/llvm/prog train
"$profdata" merge -o train.profdata train.profraw
build_split build/llvm LLVMPROF="$PWD/train.profdata"
./build/llvm/prog holdout
./build/llvm/prog mixed
```

The Makefile checks the profile content when deciding whether to reuse objects. Do not mix `LLVMGEN` or `LLVMPROF` with the GCC runtime-only `RTGEN` or `RTPROF` options. Retrain if Clang reports a stale or missing profile.

For an external host, add the `objects` make target to each invocation, e.g. `build_split build/llvm LLVMGEN=1 objects`. When compiling manually, pass the flags in `rt.defs` to the runtime as well as the application, including `-DTSN2_DP_TRAIN=1` during dispatch training. The response file `objects.rsp` lists the generated objects and exactly one runtime object, relative to the split directory. At the final training link pass `-fprofile-generate` through the target Clang driver to bring in compiler-rt. Omit it at the optimized link. Keep any host-specific entry point handling in both builds.

**Dispatch feedback** is independent of the LLVM data. Set `TSN_V2_DISPATCH=generate` only for the training emission. Set `TSN_V2_DISPATCH_OUT` on the training process to write the profile at normal exit. A host that stays alive can call `void tsn2_dp_dump(void)` between frames in the training build to write the counts so far.

```bash
TSN_V2_DISPATCH=generate emit_split build/count
build_split build/count
TSN_V2_DISPATCH_OUT="$PWD/sites.txt" ./build/count/prog train
TSN_V2_DISPATCH="$PWD/sites.txt" emit_split build/sites
build_split build/sites
bench/frame-dispatch/check.sh ./build/plain/prog ./build/sites/prog
```

The compiler selects up to 256 sites with at least 1,024 observations each and a conservative dominance estimate of at least 90%. It checks the current inline cache's first receiver layout and storage kind, the prototype epoch where needed, and the actual function entry for calls. The original operation handles misses. The profile stores numeric site and declaration IDs, never addresses or slot offsets. In these two emission modes tsn bypasses its function cache. The optimized program has no counters. Use `TSN_V2_STATS=dispatch` during re-emission to see the selected sites, including the property key and target ID. Kinds 1, 2 and 3 probe an inline slot, overflow slot or prototype cache entry respectively. Kind 4 tests a method already loaded before argument evaluation.

To combine the two, emit `build/sites` with the dispatch profile first. Then repeat the LLVM training and use steps in that directory with a fresh raw file and merged data. Regenerating C between those two steps invalidates LLVM's training. Run `tools/test-split-pgo.sh` and `tools/test-split-dispatch.sh` with `TSN` set to an absolute compiler path to exercise each workflow. Both tests also accept `ANDROID_NDK_BIN` and `QEMU_AARCH64`.

---

## Compiling the C yourself

`tsn build <project>` without `-o` writes the C to `$TSN_OUT`, `out.c` by default:

```bash
TSN_OUT=out.c tsn build tsconfig.json
tools/v2-rtpgo-cc.sh out.c prog     # what the driver does; extra gcc flags may follow
```

When there is no matching runtime profile, the script runs `gcc -O2 -w -I rt -o prog out.c <libs> -lm`, where `<libs>` is what `tools/v2-libs.sh out.c` prints. `V2_RTPGO=0` forces that one-file build.

---

## `tsn check`

`tsn check` runs the full compiler pipeline (type check, lowering, whole-program prediction and lowering checks, reporting every error) without writing C or running a C compiler (`src/main.rs`).

```bash
tsn check tsconfig.json
tsn check --format json tsconfig.json
```
Use `tsn check --strict-runtime --format json tsconfig.json` to fail a build on known missing direct calls in project TypeScript. The default severity for these calls is a warning. A warning includes a source span, a stable code and a link to the explanation. The existing `Worker` constructor error remains an error in both modes.

- [TSN2040](../unsupported.md#tsn2040) covers direct calls and constructor calls to named, namespace and default imports from Node modules whose implementation immediately reports an unsupported operation.
- [TSN2041](../unsupported.md#tsn2041) covers direct calls such as `Array.fromAsync(items)` and `new ArrayBuffer(16).transfer()` for entries in the [runtime inventory](../../src/diag/builtin_gaps.txt). The checker resolves the binding, so a local object called `Array` does not trigger a warning.

Reading a property, using `typeof` or making an optional call such as `Array.fromAsync?.(items)` does not trigger these checks. A direct call inside a conditional, a `try` block or an unused function can still trigger one. This check does not follow arbitrary aliases, prove reachability, model polyfills, analyze every dependency or validate each overload. Keep a test that actually runs the intended path.

---

## `tsn explain`

Each tsn diagnostic has a stable `TSNxxxx` code. The explanations are [docs/unsupported.md](../unsupported.md), built into the binary (`src/diag/catalog.rs`).

```bash
tsn explain --list
tsn explain TSN2001
```

## Checking temporary allocations

Use `tsn audit --temps --all entry.ts` to see temporary storage decisions
alongside the regular audit findings. Add `--staticlib` for an exported
library entry, or `--format json` for machine-readable locations. The audit
runs without a linker. For example, save this as `entry.ts` and run
`tsn audit --staticlib --temps --all entry.ts`.

```ts
function make(x: number) {
  const a = new Float32Array(2);
  a[0] = x;
  return a;
}
function advance(a: Float32Array) { a[0] += 1; return a; }
function read(a: Float32Array) { return a[0] + a[1]; }
export function query(x: number): number { return read(advance(make(x))); }
```

When the compiler inlines these helpers into `query`, it can check every use
of `a`. Finding `TSNP005` with category `temp-elided` points to the
allocation. Each call gets private local slots, every execution initializes
them, and each Float32 store rounds before the next read. If you save
`a` in a module variable, the `temp-retained` finding points to that write
and names the allocation. When only a control-flow edge shows the escape,
the finding points to the allocation itself.

This pass considers small dense numeric arrays, numeric record literals and
built-in Float32Array and Float64Array allocations with constant lengths.
It handles up to eight slots per object and 32 per function. Keys must name
existing, fixed slots. The checker declines to replace a reference that can
escape through a closure, exception, unexamined call or unchecked control-flow argument.
It infers lifetimes from visible code. A host type signature provides no
borrowing guarantee, and this pass does not remove `subarray` views.

A numeric array can also use its own `length` and fixed keys such as
`"1"`. Writing the length or accessing `"01"` prevents replacement.

The checker also recognizes an optional record returned by a helper:

```ts
function parse(s: string) {
  if (!s) return null;
  return { text: s, width: s.length };
}
export function display(s: string) {
  const part = parse(s);
  if (!part) return "-";
  const { text, width } = part;
  return width + ":" + text;
}
```

The allocation can disappear after inlining if every field read requires
the guard to succeed. Its fields can contain strings or references. The
checker rejects an observable record identity, a write to the record, a
second producer or an unguarded read. The fields retain their original
identity. A reference obtained from a field may outlive the wrapper.

On the C backend, a dense literal such as `for (const x of [a, b])`
can occupy frame storage alongside its iterator. Audit reports this as
`IterArray`. The iterator must be local and the prototype must be intact.
This decision is made after the MIR scalar site count printed by
`TSN_V2_STATS=1`. See [guarded lifetimes](../../tools/fv/guarded.md).

For a local `new Set()` used only by built-in `has(key)` and `add(key)`
calls whose `add` results are ignored, both backends can keep the first
key in the frame. A second distinct key creates an ordinary table.
Look for `LocalSet` with category `temp-guarded`. Set `TSN_V2_LOCAL_SET=0`
to disable this optimization for comparison. See the [conditions and
correctness argument](../../tools/fv/local_set.md).

Only candidates considered by this pass have a decision. Other optimizations
can already have removed a site. Inlined copies can have different outcomes.
To compare fresh builds, set `TSN_V2_NO_TEMP=1` for one run and leave it
unset for the other. `TSN_V2_STATS=1` reports static site counts. Measure
runtime allocations separately. See the [local correctness argument and
assumptions](../../tools/fv/temps.md) and run
`python3 tools/fv/check_temps.py /path/to/tsn` to check the diagnostics.
