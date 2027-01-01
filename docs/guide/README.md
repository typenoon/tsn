# User Guide

This guide covers building tsn, compiling and running programs, `tsconfig.json`, debugging, and common errors.

## Sections

- **[Installation & building](#installation--building)** (this page)
- **[CLI & build modes](cli.md)**: `tsn run`, `tsn build`, `tsn check`, `tsn explain`, split builds
- **[`tsconfig.json`](tsconfig.md)**: how the project is found, the entry, defaults, CommonJS and `.d.ts` + JS packages
- **[Debugging & verification](debugging.md)**: runtime type checks (`TSN_V2_TYPES`), proof checks, GC stress, profiling
- **[Common errors & diagnostics](errors.md)**: `TS` vs `TSN` codes, runtime "not supported" errors, closed-world errors
- **[Writing AGO hints](../ago-agent.md)**: hint files for agent-guided optimization (format: [ago-v2.md](../ago-v2.md))

---

## Installation & building

### Requirements

- **Rust 1.100 or later.** The tsrs crates require this version.
- **gcc.** Both the tsn driver and `tools/v2-rtpgo-cc.sh` call `gcc`. The runtime ships with a profile (`rt/prof/`). Only the gcc release that wrote that profile can read it; any other release still builds the program, as one file without the profile (`tools/v2-rtpgo-cc.sh`, header comment).
- **tsrs** front-end crates (fetched automatically by Cargo from `https://github.com/oxc-project/tsrs.git`).
- **Node.js** is only needed for the test suites, which compare each program's output with Node (`tools/v2-try.sh`). The tables in `bench/results/` were made with Node v24.22.2.
- **Memory.** `cargo build --release` optimizes the whole compiler and front-end crates, which requires roughly 4+ GiB of available RAM.

### Building the compiler

```bash
git clone https://github.com/typenoon/tsn && cd tsn
cargo build --release
```

This writes `target/release/tsn`.

`Cargo.toml` also defines a `gate` profile. It builds the tsn crate at `opt-level = 0`, with incremental compilation, and keeps the dependencies at `opt-level = 3`. It rebuilds much faster than `--release` and emits byte-identical C. Benchmarks and published binaries use `--release`.

```bash
cargo build --profile gate
```

### Optional static libraries (`icu/`, `net/`)

Some programs need extra static libraries. Each one is a Rust crate with `crate-type = ["staticlib"]`, built in its own directory (`tools/v2-libs.sh`):

| Library | Needed by | Build | Output |
|---|---|---|---|
| ICU | `Intl.Segmenter`, `NumberFormat`, `Locale`, `Collator`, … | `cd icu && cargo build --release` | `icu/target/release/libtsn_icu.a` |
| net | `node:tls`, `node:https`, `fetch` / `Response` / `Headers`, `node:sqlite` | `cd net && cargo build --release` | `net/target/release/libtsn_net.a` |

`tools/v2-libs.sh out.c` prints the libraries and linker flags that a given generated C file needs.

`TSN_ICU_LOCALES=en,zh` when building `icu/` keeps only those languages' segmentation dictionaries, much like Node's `small-icu`. The default includes all supported dictionaries (`icu/build.rs`).

### Where tsn finds its files

- **`TSN_HOME`** is the tsn installation directory, which holds `rt/`, `lib/` and `tools/`. When it is unset, tsn takes the first ancestor of its own executable that contains `rt/tsn2.h` (`src/driver.rs`, `tsn_home`).
- **`TSN_LIB`** overrides the built-in TypeScript library directory (`lib/`). When unset, tsn finds `lib/` relative to its executable or `TSN_HOME` (`src/nodelib.rs`).
- **`TSN_CACHE_DIR`** is the executable cache used by `tsn run` / `tsn build -o`. When it is unset, the cache is `$XDG_CACHE_HOME/tsn`, else `~/.cache/tsn`. It keeps at most 64 executables (`src/driver.rs`, `cache_dir`).
- **`TSN_V2_CACHE`** is the per-function C emission cache directory. When it is unset or empty, per-function caching is off (`src/units.rs`).
