# WebAssembly split builds

## Linux integration test

From the source root, with Node 24, Python 3.9+, GCC, GNU Make and binutils installed, run

```sh
TSN="$PWD/target/release/tsn" TSN_HOME="$PWD" python3 tools/wasm/test-split.py
```

This forces small groups in two Wasm programs, builds the generated Makefiles
and compares their output to Node under normal and stressed GC. It also checks a
relocatable link followed by a static archive link,
the [manifest](../../docs/guide/cli.md#compiling-webassembly-modules-in-parallel),
equal-size modules, aliases, invalid inputs, the file count limit, unchanged
output timestamps, cleanup when switching back to one file per module and
relinking when an external module is removed.

## Rapier 3D split-build regression

Run this opt-in test with a local, unchanged npm tarball of
`@dimforge/rapier3d-compat` version `0.21.0`. It can take several minutes to
compile the single-file baseline. The script does no downloading or package
installation. It verifies the archive SHA-256 before reading the two files it
uses. No package code or Wasm binary is stored in this repository.

Use Node 24, Python 3.9 or newer and Clang with ThinLTO. On Linux, supply a
matching `ld.lld`. On macOS, use Apple Clang and its native linker. If invoking Xcode’s toolchain
directly, set `export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"`. Point
`TSN` to a tsn binary with split Wasm support and `TSN_HOME` to its matching
source or installed tree containing `lib/`, `rt/` and `tools/v2-libs.sh`.

From the repository root, with the compiler already built, run

```sh
export TSN="$PWD/target/release/tsn" TSN_HOME="$PWD"
# For versioned LLVM packages on Linux, also set e.g. CC=clang-19 LLD=ld.lld-19.
python3 tools/wasm/rapier.py --jobs 4 /path/to/rapier3d-compat-0.21.0.tgz
```

Add `--quick` to test the default split mode alone. The defaults are
`CC=clang`, `LLD=ld.lld` on Linux and four concurrent C compilers. The job
count also sets LLD's thread and ThinLTO limits. The Apple linker uses its
own concurrency settings.

### What's checked

The two Node controls use the published package API in `reference.cjs` and
the direct Wasm API in `fall.ts`. Both drop 200 cubes on a floor over 180
steps. Seven snapshots check the sum of quantized heights, a checksum of the
Float32 bit patterns of all three position components and the number of
components read. The controls must agree with each other and the expected
output digest. The raw test implements only the Wasm host calls it needs,
including a deterministic clock for profiling. The compiled run uses that
same raw test with the external module supplied via `TSN_V2_WASM`.

Each mode gets a separate temporary directory, object files and ThinLTO
cache. First the benchmark leaves `TSN_V2_WASM_PART_BYTES` unset to test the
default. Then it sets the variable to `0` for one Wasm translation unit.
The test checks module identity, size, source, status, file list and the
expected split in `wasm.json`. Every executable must match Node both normally
and with `TSN2_GC_STRESS=17`.

The benchmark prints one JSON record per build. A successful run ends with
`{"result": "pass"}`. Within each mode, three builds use the same flags and
headers.

- `cold` starts with empty build caches. Operating-system file caches are
  left alone.
- `unchanged` emits again and checks that every C file kept its contents and
  modification time. All objects and the executable are reused.
- `host_edit` appends a visible print to the host script. The harness must
  recompile changed host units, reuse every Wasm object, relink with the
  warm ThinLTO cache and produce the extra output.

Times are wall seconds. `emit_s` is the tsn command. `host_cc_s` covers the
host and runtime, followed separately by `wasm_cc_s` for the Wasm files.
`link_s` includes the whole-program ThinLTO backend. `build_s` also includes
the manifest and file checks, but excludes execution. The C object reuse
policy in this harness compares content and timestamps within one invocation.
The measurements describe one native host build per case. Repeat on the same
machine to assess timing variability. They do not measure game frame times
or include packaging for a device.
