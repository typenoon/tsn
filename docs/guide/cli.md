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

> **Cache note.** The cache records the files the build read. A new file that changes how an import resolves goes unnoticed until one of the recorded files changes. For example, adding `./a.ts` next to an `./a/index.ts` that was being used has no effect until then. Pass `--no-cache` once in that case (`src/driver.rs`, module comment).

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
