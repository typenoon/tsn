<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-banner-dark.svg">
    <img alt="tsn — TypeScript compiled ahead-of-time to native executables" src="docs/assets/hero-banner-light.svg" width="100%">
  </picture>
</p>

<p align="center">
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#use-with-ai-coding-agents-skills">Agent Skills</a> ·
  <a href="#design-philosophy">Design Philosophy</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="docs/guide/README.md">Docs</a>
</p>

Write expressive TypeScript — without paying the JavaScript VM runtime tax or rewriting your application in a systems language.

`tsn` is a static subset of TypeScript and an ahead-of-time compiler written in Rust. Its front end is [tsrs 7.1.2](https://github.com/oxc-project/tsrs/releases/tag/v7.1.2), the Rust port of the TypeScript 7.1 checker. By default `tsn run` / `tsn build` compiles straight to native machine code in-process via the zero-LLVM [0xtlt/forge](https://github.com/0xtlt/forge) backend for sub-second to few-second builds, while `--release` lowers whole-program typed IR to portable C (`gcc`/`clang -O2`) for maximum runtime speed and smallest binaries.

---

## Why tsn?

- **Fast zero-LLVM native builds.** Default `tsn build` (powered by `0xtlt/forge`, precompiled runtime headers, and parallel content-cached hot units) compiles `hello.ts` in **0.36 s** (`13 ms` cached re-run), `marked` in **0.43 s** warm (`2.68 s` cold), and `oxipng-ts` in **2.30 s** cached (**4.07 s** cold) with near-`--release` runtime speed.
- **Sub-MB, sub-ms native executables — with PIE/ASLR kept on.** `tsn build --release --strip hello.ts -o hello` emits a **0.61 MB** (Debian) / **0.77 MB** (Ubuntu 26.04) stripped Hello World PIE binary (**86× smaller** than Bun 1.5 canary AoT's 66.0 MB, **32× smaller** than `bun --trim`'s 24.7 MB on the same host) that boots in **0.87 ms** (**5.9× faster** than Bun AoT, **48× faster** than Node 24).
- **Runtime on unchanged npm libraries.** With tsn built from the [v0.4.1 tag](https://github.com/typenoon/tsn/commit/aaf80ee4), native binaries ran faster than Node on [all 28 libraries](#library-timings) and faster than Bun on 22. Including startup, tsn took **0.65× Node's time** and **0.83× Bun's time** by geometric mean.
- **Compiles real-world Node projects as they are — with zero-config `node:*`.** Prebuilt releases bundle `@types/node` so standalone ESM `.ts` scripts (`import.meta.url`, top-level `await`, `node:fs`/`node:http`/`node:sqlite`) work in an empty directory with zero `tsconfig.json`. `tsn` compiles unmodified **OpenCode v2.5.1 Server** (198K LOC, Effect 4.1, Drizzle ORM, 77 SQLite migrations, 986 npm pkgs) with **0 source edits** (`3.46×` faster boot & `−36%` peak RSS vs Node 24, `2.76×` faster boot vs Bun 1.5, **10/10** REST + SQLite parity) and unmodified [`pi` coding agent](bench/results/pitable-2026-12-13.txt) (**40/40** e2e parity, **0.10×** CPU time, **0.31×** peak RSS vs Node).
- **Built for both humans and AI coding agents.** Deterministic JSON diagnostics (`tsn check --format json`), static specialization auditing (`tsn audit --format json`, zero `gcc`), built-in `tsn explain TSNxxxx` rewrite guides, and two installable [Agent Skills](skills/).

---

## Benchmarks

Every chart below is generated from committed raw result files in [bench/results/](bench/results/). All programs must match Node's stdout (and output files) byte for byte.

### 1. Overview: Native Speed, Bartlett Nursery GC, Forge Builds & Sub-MB PIE ([v030-2026-12-14.txt](bench/results/v030-2026-12-14.txt))

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/bench-overview-dark.svg">
  <img alt="tsn native benchmarks vs Node 24 and Bun 1.5 AoT" src="docs/assets/bench-overview-light.svg" width="100%">
</picture>

- **Setup:** Same-host Linux x86_64 comparison of `tsn`, Node v24.22.2, and Bun 1.5.0-canary.1 AoT (`bun build --compile --aot` & `--trim`). Panels 1 & 2 show `tsn --release` (C `-O2`); Panel 3 shows default zero-LLVM Forge dev builds; Panel 4 shows `--release --strip` PIE binaries. 100% byte-identical output verified on every workload (including 8/8 PNG SHA-256 parity on `oxipng-ts`).
- **Highlights & honest trade-offs:** `tsn --release` beats Node 24 on **7/7** tested npm packages (**1.36×–3.37×**), beats Bun AoT on unmodified `oxipng-ts` (**4.78 s** vs `7.94 s`, **−40%**) and `minisearch` (**−8%**), and compiles `noble-curves` (**3.37× Node**) where Bun AoT fails; Bun AoT currently remains faster on `marked` (+12%), `valibot` (+12%), `date-fns` (+28%), and `htmlparser2` (+36%). Peak RSS is lower than both Node 24 and Bun AoT across every tested npm/CLI workload (`0.25×–0.56× Node`), and stripped PIE Hello World is **0.61 MB** (Debian) / **0.77 MB** (Ubuntu) with **0.87 ms** cold start.

### 2. Zero-Edit Production Server: OpenCode v2.5.1 (198K LOC, 986 npm pkgs) ([opencode-2026-12-14.txt](bench/results/opencode-2026-12-14.txt))

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/bench-opencode-dark.svg">
  <img alt="Unmodified OpenCode v2.5.1 server benchmark: tsn vs Bun 1.5 vs Node 24" src="docs/assets/bench-opencode-light.svg" width="100%">
</picture>

- **Setup:** 100% unmodified `anomalyco/opencode` v2.5.1 (`197,936` TS LOC server closure: Effect 4.1 + Drizzle ORM + 77 SQLite migrations + 986 npm packages; **0 source edits**, **0 `node_modules` shims**), compiled directly from source with `tsn` (default Forge backend `--strip`, `98.8%` direct Forge codegen across `90,078` functions; `TSN_NO_TYPECHECK=1` solely for 4 upstream `allowJs` directives in `npm-config.ts`). Node 24.22 required pre-bundling into a 30 MB ESM bundle because raw Node cannot load OpenCode's `.js`→`.ts` and `.md`/`.txt` imports.
- **Highlights:** **198.3 ms** cold boot including all 77 SQLite migrations (**3.46× faster** than Node 24 `687.0 ms`, **2.76× faster** than Bun 1.5 `547.8 ms`), **168.5 MiB** idle RSS (**−59.8%** vs Node 24 `418.7 MiB`), **412.7 MiB** warm peak RSS (**−36.2%** vs Node 24 `646.8 MiB`, **−16.6%** vs Bun `495.1 MiB`), **10/10** exact REST + SQLite endpoint parity, and verified live end-to-end with DeepSeek HTTPS SSE streaming + autonomous coding-agent `read` → `edit` → `bash` bug-fix loop. *(Honest caveat: on ZFS disk, `POST /api/session` SQLite fsync currently measures `12.9 ms` on `tsn` vs `~1.9 ms` on Bun/Node.)*

<a id="library-timings"></a>
### 3. Runtime on 28 unchanged npm libraries

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/bench-libs-dark.svg">
  <img alt="tsn ran faster than Node on all 28 libraries and faster than Bun on 22. Lower elapsed time is better." src="docs/assets/bench-libs-light.svg" width="100%">
</picture>

We built tsn from the v0.4.1 tag (`aaf80ee4`) and ran it on the same dedicated Linux x86-64 host as an earlier build (`cb3b11e7`). The table shows elapsed milliseconds. The Node and Bun columns come from the v0.4.1 run.

| Library | [Earlier tsn](bench/results/libtable-2026-12-14-cb3b11e7-repeat.txt) | [tsn v0.4.1](bench/results/libtable-2026-12-14-v041.txt) | Change | Node | Bun |
| --- | ---: | ---: | ---: | ---: | ---: |
| fflate | 9,469 | 9,561 | +1.0% | 13,123 | 13,626 |
| p-queue | 761 | 720 | −5.4% | 828 | 705 |
| valibot | 266 | 266 | 0.0% | 295 | 218 |
| MiniSearch | 5,464 | 5,307 | −2.9% | 6,624 | 5,313 |
| jsonc-parser | 155 | 152 | −1.9% | 258 | 231 |

**Times vary between runs.** On p-queue, tsn went from 761 to 720 ms, Node from 811 to 828 ms and Bun from 712 to 705 ms. Across all 41 programs, elapsed time fell by 0.95% for tsn, 0.45% for Node and 1.31% for Bun by geometric mean. These separate runs cannot isolate the effect of compiler changes.

The benchmark uses the C backend at `-O2` with `RTPGO=0`. Each column reports the shortest elapsed time of five fresh processes, including startup. Node 24.22.2 and Bun 1.4.4 run the same bundle. The runner compares the final stdout of tsn and Bun byte for byte with Node. Long-running loops can rank differently.

[Explore all 41 programs](https://tsn.build/#libraries) · [Raw timings](bench/results/libtable-2026-12-14-v041.txt) · [Runner](tools/v2-libbench.sh)

The full suite also includes `strbench` and 12 variants. It measured **0.66× Node time** (40 faster, one tie at 321 ms on `fuse.js-hinted`) and **0.83× Bun time** (32 faster, nine slower). Three variants (`valibot-ago`, `ufo-ago`, `path-to-regexp-ago`) repeated their original inputs because hint files were absent. We use the 28 library trees verified by `tools/libs-pristine.py check` for the headline. All counts and geometric means use the original milliseconds.

**[Eight application workloads](bench/workloads/)** use a compiler built from the v0.4.1 tag (`aaf80ee4`). Including startup, tsn had a lower median than both Node and Bun on 7 of 8 workloads. After warm-up, tsn took less time than Node on 6 of 8 workloads and less than Bun on 4 of 8. The warm telemetry result was close (61.96 ms for tsn and 62.16 ms for Node). For 2,880 document edits, the warm medians were 28.77 ms for tsn, 32.04 ms for Node and 22.69 ms for Bun.

Recompute the medians from the [raw timings](bench/results/workloads-2026-12-14-v041.txt) with `python3 bench/workloads/report.py`. The [v0.4.1 release notes](https://github.com/typenoon/tsn/releases/tag/v0.4.1) separately compare the official v0.3.0 and v0.4.1 packages.

### 4. Real-world HTTP JSON + SQLite + Valibot API ([realworld-http-2026-12-13.txt](bench/results/realworld-http-2026-12-13.txt))

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/bench-http-dark.svg">
  <img alt="Real-world HTTP JSON + SQLite + Valibot API benchmark: tsn vs Bun vs Node.js vs Go" src="docs/assets/bench-http-light.svg" width="100%">
</picture>

- **Setup:** Identical, unmodified TypeScript service using `node:http` + `node:sqlite` (5,000 rows) + `valibot` across `tsn`, Node 24.22.2, Bun 1.4.4, and `bun build --compile` (plus Go reference for cold start); byte-identical JSON verified on all 7 routes, `hey` 2 s warmup + 10 s sustained load, `0` non-200 responses.
- **Highlights:** **40.7k req/s** on 20-row SQLite JSON (**2.08× Node**, **+38% vs Bun**), **79.8k req/s** on streaming `POST` + Valibot (**+32% vs Node**, **+18% vs Bun**), **3.98 ms** cold start to first HTTP 200 (≈ Go `3.95 ms`, **48× faster than Node**), **11.5 MiB** steady RSS (**17× less than Node**), and a **10.6 MB** stripped binary (**10.3× smaller** than `bun --compile`).

### 5. Real-world Node app: the `pi` coding agent ([pitable-2026-12-13.txt](bench/results/pitable-2026-12-13.txt))

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/bench-pi-dark.svg">
  <img alt="pi coding agent benchmark: tsn vs Bun vs Node.js" src="docs/assets/bench-pi-light.svg" width="100%">
</picture>

- **Setup:** Unmodified `pi-mono` (`e9134c2f9`), `-O2` split build (`67.8 MB` stripped, `.text 48.0 MB`), median per-process metrics.
- **Full 4-workload geomean:** **0.10× time / 0.31× peak RSS** vs Node, **0.22× time / 0.46× RSS** vs Bun, **0.26× time / 0.60× RSS** vs `bun build --compile` (`121.5 MB`), with **40/40** exact e2e output parity.

[Install the current native build of pi](https://tsn.build/pi) on Linux or Apple silicon. This experimental distribution uses Forge and runs without Node.js. External JS/TS extensions are unsupported.

### 6. Unmodified npm CLIs & production agent daemon ([CLIs](bench/results/realworld-clis-2026-12-13.txt) · [Daemon](bench/results/realworld-daemon-2026-12-13.txt))

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/bench-realworld-dark.svg">
  <img alt="Real-world npm CLIs and production TypeScript daemon benchmark: tsn vs Bun vs Node.js" src="docs/assets/bench-realworld-light.svg" width="100%">
</picture>

- **Unmodified npm CLIs (byte-identical to Node, plain `-O2`, no PGO):** Geomean **0.68× wall**, **0.37× total CPU**, and **0.44× peak RSS** vs Node across `prettier@3.10.2`, a 150-page `marked` + `highlight.js` + `minisearch` + `yaml` static docs generator (**2.0× faster**, **14.5 MB** binary), and `terser@5.51.4`. *(Honest caveat: `terser` wall time is `1.80×` Node because Node/Bun spread GC+JIT across ~2 cores while `tsn` currently runs single-threaded; `tsn` still uses slightly less total CPU `0.96×` and RSS `0.77×`.)*
- **Production TypeScript Agent Daemon (~4,700 source files, 188 npm packages, unmodified):** **55× faster** cold `--version` (`20 ms` vs `1,110 ms`), **3.9× less RSS** (`140 MB` vs `540 MB`, **8.7× less anonymous RSS**) under sustained 400 lines/s streaming load, and **0.51× RSS** (`291 MB` vs `576 MB`) with **0.60×–0.65× total CPU** across a 200-turn soak (`0` runtime errors).

---

## Quick Start

### One-line install

```bash
curl -fsSL https://tsn.build/install.sh | sh
```

The installer fetches a prebuilt archive for **Linux (x86_64 / arm64)** or **macOS Apple Silicon (arm64)** from GitHub Releases (bundling `@types/node` so single-file `node:*` ES modules work in an empty directory with zero config, or falling back to building from source with `git`, Rust `edition = "2024"`, and `gcc`/`clang`) into `~/.tsn` and places the `tsn` launcher in `~/.local/bin`.

<details>
<summary>Build manually from source</summary>

Building from source requires Rust 1.100 or later and `gcc`. `Cargo.toml` pulls the `tsrs_*` front-end crates from `https://github.com/oxc-project/tsrs.git` automatically.

```bash
git clone https://github.com/typenoon/tsn && cd tsn
cargo build --release --features forge

# Optional static runtime libraries (linked only when your program uses Intl, fetch, node:tls, or node:sqlite)
(cd icu && cargo build --release)
(cd net && cargo build --release)
```

</details>

### Compile and run your first native program

Create `hello.ts`:

```ts
function fib(n: number): number {
  return n <= 1 ? n : fib(n - 1) + fib(n - 2);
}

console.log(`fib(30) = ${fib(30)}`);
```

Run or compile to a standalone binary:

```bash
tsn run hello.ts                            # fast Forge compile, content-cached, run
tsn build hello.ts -o hello && ./hello      # fast standalone native executable (Forge)
tsn build --release --strip hello.ts -o hello  # C -O2 + stripped smallest PIE binary
```

By default `tsn run` and `tsn build` use the zero-LLVM [Forge](https://github.com/0xtlt/forge) backend on Linux x86_64 / arm64 and macOS arm64, compiling most functions straight to machine code in-process while hot loops compile in parallel cached C units. `--release` (or `--backend c`) generates C for every function and optimizes with `gcc`/`clang -O2` for maximum peak throughput and smallest binaries.

To call a TypeScript module from C, C++ or Rust, use `tsn build --staticlib entry.ts -o libapp.a`.
This experimental mode writes `libapp.h` and lets the host run the event loop.
Add `--rust-bindings` to generate `libapp.rs` from the same TypeScript declarations.
Both interfaces accept UTF-8 strings and numeric typed arrays as arguments.
See [embedding](docs/embedding.md) and the [Rust frame example](examples/embed).

Inspect diagnostics, performance specialization, or generated C:

```bash
tsn check hello.ts            # full type check & static pipeline without invoking gcc
tsn audit hello.ts            # static type-specialization & deopt audit (< 2s, no gcc)
tsn audit --temps --all hello.ts  # show which numeric temporaries can use local slots
tsn explain --list            # list every TSNxxxx diagnostic code
tsn explain TSN1003           # show why a code exists and how to rewrite it
TSN_OUT=out.c tsn build hello.ts
```

---

## Use with AI Coding Agents (Skills)

`tsn` ships two [Agent Skills](skills/) and a compact LLM reference ([docs/llms.txt](docs/llms.txt)) so coding agents (Claude Code, Codex, Cursor, Antigravity, etc.) can check, port, audit, and optimize TypeScript projects automatically:

```bash
npx skills add typenoon/tsn
```

- **[`skills/tsn/SKILL.md`](skills/tsn/SKILL.md)** — check, port, and build TypeScript/Node projects with `tsn check --format json`, `tsn explain`, and exact compiler fixes.
- **[`skills/tsn-perf/SKILL.md`](skills/tsn-perf/SKILL.md)** — compiler-guided performance tuning using `tsn audit --format json`, native profiling, and strictly idiomatic TypeScript refactoring (never uglifying TS to work around a missing compiler pass — with owner consent, agents file a minimal anonymized `tsn report --category perf` to our team instead).

---

## Design Philosophy

### Keep TypeScript's ergonomics — fix the runtime cost in the compiler

Teams rarely rewrite a working TypeScript application in Rust or Go because TypeScript couldn't express their logic. For application code, CLIs, backend services, and AI-assisted development, TypeScript's structural type system, calling conventions, and npm ecosystem are hard to beat — both humans and coding agents move fastest in it.

The reason people pay the rewrite tax is almost always **the JavaScript runtime**: multi-hundred-millisecond cold starts, high memory overhead, JIT warm-up, and 100+ MB "single-file" executables that ship an entire V8 or JavaScriptCore engine alongside your script. Moving high-level application logic into a systems language just to escape a JS VM trades away expressiveness and adds cognitive overhead where it does not belong. Systems languages shine for kernels, databases, and compilers — which is why `tsn` itself is written in Rust.

**`tsn` aims for near-Go performance and simplicity, with TypeScript's full expressive power and none of Rust's noise.** Keep TypeScript's expressiveness and ecosystem, and solve the runtime footprint at the compiler layer. Real-world TypeScript programs are overwhelmingly static: carve away only the small dynamic corner of JavaScript that blocks ahead-of-time reasoning (`eval`, arbitrary runtime code loading, mutating built-in prototypes after startup), keep the real TypeScript type checker inside the compiler, and compile everyday TypeScript into small, fast, Go-class native executables for CLIs, daemons, agents, and backend services.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-dark.svg">
  <img alt="tsn ahead-of-time compilation pipeline" src="docs/assets/architecture-light.svg" width="100%">
</picture>

Four engineering principles — plus one cultural one — follow from this thesis:

1. **TypeScript first.** Instead of erasing TypeScript types before execution, `tsn` treats the real TypeScript checker (`tsrs`) as a first-class compiler input. Ahead-of-time native compilation is the foundation, and static modules are evaluated at compile time into static data (`src/modeval.rs`). See [docs/design-v2-ir.md](docs/design-v2-ir.md) §10.
2. **Closed world.** The compiler sees the entire program and every npm dependency at build time. That enables whole-program analysis, devirtualization, dead-code elimination, and sealed built-in prototypes and globals — while keeping explicit, documented escape hatches where real libraries need them. See [Language & Semantics](docs/language/README.md).
3. **One object model, unboxed on hot paths.** Every heap object starts with a hidden-class pointer (`rt/tsn2_obj.h`). Static types and whole-program facts erase dynamic checks, specialize generics, and unbox numbers/structs/TypedArrays on hot paths, with entry contracts guarding dynamic boundaries. See [docs/design-v2-ir.md](docs/design-v2-ir.md) §1 and §11.
4. **A small, pay-as-you-go runtime.** Every executable links only the runtime subsystems and prototype methods your program actually uses (on-demand per-method stripping leaves out unused built-ins and Unicode tables while keeping PIE/ASLR enabled), paired with a **Bartlett page-tiled adaptive copying nursery (1–64 MiB) + dense old-space generational garbage collector** ([docs/design-v2-ir.md](docs/design-v2-ir.md) §8). Heavier subsystems (`Intl` via `icu/`, TLS/HTTP/SQLite via `net/`) are linked only when imported.
5. **Move fast.** Language toolchains stall when legacy weight makes fundamental fixes untouchable. `tsn` is built to iterate rapidly — driven by real-world codebases, automated gates, and AI-assisted compiler engineering — so missing features, performance bottlenecks, and design improvements land in days, not years.

---

## Roadmap

`tsn` is under active development. Where we are taking the compiler, runtime, and ecosystem next:

### Compiler & Runtime
- **Dedicated native backend (`0xtlt/forge`):** Default zero-LLVM native codegen is shipped across Linux x86_64/arm64 and macOS arm64; ongoing work speeds up very large (200K+ LOC) builds, raises Forge coverage toward 100%, removes remaining C glue, and tightens GC safepoint/stack-map integration.
- **Agent-Guided Optimization (AGO) & `tsn audit`:** Expand static specialization auditing and external optimization hints ([docs/ago-v2.md](docs/ago-v2.md)) so AI coding agents can profile real applications and guide specialization without modifying upstream libraries.
- **Self-hosting (bootstrapping):** Begin compiling parts of the `tsn` toolchain with `tsn` itself, dogfooding the compiler on a real, complex codebase.
- **Lightweight de-dynamicizing JIT:** Add a small, targeted JIT layer specifically to specialize residual dynamic sites at runtime — keeping AOT as the core without pulling in a full JS VM.
- **Ergonomic multithreading:** Explore practical, safe multithreading and concurrency models for native TypeScript services — scaling cleanly across cores without forcing shared-memory footguns or heavyweight VM isolates.
- **Portability:** Expand prebuilt Linux (x86_64 & arm64) and macOS arm64 releases to Windows.

### Compatibility, Ecosystem & Production
- **Broader TypeScript & Node compatibility:** Continue closing gaps across TypeScript features and Node built-ins wherever it fits cleanly within the static-first, closed-world philosophy.
- **Production dogfooding:** Run and ship `tsn` inside real production services and developer tools, letting real workloads dictate what gets fixed and optimized next.

### Long-Term Horizon
- **A separate superset language built on `tsn` (without ever forking `tsn` from TypeScript):** `tsn` itself will stay strictly aligned with standard TypeScript so your code never locks you out of the TypeScript ecosystem. Over time, we may explore a distinct superset language layered on top of `tsn` — much like Hack grew alongside PHP — for capabilities that go beyond JavaScript's heritage, while keeping `tsn` itself faithful to TypeScript.

### Scope & Phase-1 Non-Goals
- **Target sweet spot (Go-class native performance, TypeScript ergonomics):** CLI tools, developer tooling, AI agents, daemons, backend services, and container/edge binaries — anywhere Go's single-binary deployment, millisecond startup, and low memory shine, but you want TypeScript's type system and ergonomics.
- **Not a Phase-1 goal (browser frontend & WebAssembly):** Browsers already ship a built-in JavaScript engine, so compiling frontend code to native or targeting WebAssembly has far less leverage early on and is intentionally out of scope for Phase 1.

---

## Documentation

| Guide | What it covers |
|---|---|
| **[User Guide](docs/guide/README.md)** | Building, CLI (`run`, `build`, `check`, `audit`, `explain`), `tsconfig.json`, debugging, AGO hints |
| **[Language & Semantics](docs/language/README.md)** | Closed-world rules, Node parity, and intentional deviations |
| **[Node compatibility](docs/node-compat.md)** | Inventory of missing modules, exports and runtime limitations, plus the workflow for porting upstream tests |
| **[Diagnostic Codes](docs/unsupported.md)** | Every `TSNxxxx` code with before/after rewrites (same text as `tsn explain`) |
| **[Architecture Overview](docs/architecture/README.md)** | Map of the HIR → MIR → LIR → Forge/C pipeline, object model, and GC |
| **[Agent Skills](skills/) & [llms.txt](docs/llms.txt)** | Machine-friendly reference and performance workflow for AI coding agents |
| **[Contributing Guide](docs/contributing/README.md)** | Running tests, pristine benchmark rules, and code conventions |

---

## Telemetry

To catch compiler bugs quickly, prioritize unsupported features, and guide automated compiler optimizations, the `tsn` CLI sends lightweight, **completely anonymous** compiler-health telemetry in the background (zero added latency; failures are silently ignored).

- **What is sent:** `tsn` version, OS/arch, subcommand (`run`/`build`/`check`/`audit`/`explain`), build duration, outcome (`ok`, `type_err`, `unsupported`, `cc_err`, `ice`), cache hit, CI flag, static error codes (`TSNxxxx`/`TSxxxx` numbers only), optional built-in link sets (`http`, `sqlite`, `icu`, `net`, etc.), compiler-internal panic location (`src/…:line`), and a local random UUIDv4.
- **What is NEVER sent:** Source code, file paths, project/package/symbol names, error message text, user code patterns, environment variables, or IP addresses.
- **How to disable:** Set `TSN_NO_TELEMETRY=1` or `DO_NOT_TRACK=1`. Events are batched server-side before storage; both the client ([src/telemetry.rs](src/telemetry.rs)) and the ingest endpoint ([functions/api/telemetry.ts](functions/api/telemetry.ts)) are open source.
- **Explicit bug & perf feedback (`tsn report`):** With owner consent, humans and AI coding agents can preview and submit a minimal sanitized repro with `tsn report --category bug|unsupported|perf --title "..." --repro repro.ts --dry-run` (see [functions/api/feedback.ts](functions/api/feedback.ts)).

---

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for third-party components and licenses.
