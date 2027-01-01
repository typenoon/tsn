# TSNS v1 frontend snapshot

The opt-in Cargo example loads a tsconfig through the pinned tsrs compiler and checker. It writes one binary snapshot per process. Project syntax and semantic errors are data, so an editor or resolver can still walk a broken project. Configuration and I/O errors fail the command. The production compiler and CLI have no dependency on this example.

```sh
cargo run --locked --profile gate --example snapshot -- \
    tests/snapshot/project/tsconfig.json target/project.bin
```

A resolver can consume the specifier list without reading source text or traversing nodes.

```ts
import { readFileSync } from "node:fs";
import { readSnapshot } from "./compiler/ts/snapshot.ts";

const snapshot = readSnapshot(readFileSync("target/project.bin"));
for (let id = 0; id < snapshot.fileCount; id++) {
  const from = snapshot.string(snapshot.file(id).path);
  for (const spec of snapshot.specifiers(id)) {
    console.log(from, spec.loader, spec.text, spec.kind, spec.node);
  }
}
```

The encoder starts with `npm::specifiers`. This preserves duplicate sites, JS require aliases, dynamic imports, top-level imports and re-exports in discovery order. Declaration-level type-only imports and exports are skipped. For `.cts` files the encoder then appends unshadowed literal calls to `require` for known built-ins and local JSON paths. A local parameter named `require` does not introduce edges. The loader is `"require"` for CommonJS calls and `"import"` for the other three kinds. The target is the file ID of the **checker's** resolved source declaration when it occurs in the snapshot. Runtime package and built-in targets can differ from this checker target.

Static TypeScript package subpaths use extension and directory probing in bundler mode and for files emitted as CommonJS. This applies only to packages without an exports map. An `exports` target remains exact and uses the existing import conditions. Dynamic imports and native ES module files retain Node’s exact subpath lookup. The frontend marks eligible sites with `probeSubpath` so both graph consumers can distinguish static and dynamic references to the same spelling.

## Wire layout

All fields are little-endian unsigned 32-bit words. Tables are contiguous without padding. Each ID is a zero-based table index local to this snapshot. Optional fields use `NONE = 0xffffffff`. Counts and the total byte length must fit below that value. All source ranges are half-open UTF-8 byte offsets into the original tsrs text, including leading trivia where tsrs includes it. They cannot be applied directly to JavaScript string indices.

| Section in order | Words per row | Fields in order |
|---|---:|---|
| Header | 10 | ASCII `TSNS`, version 1, total bytes, file count, node count, specifier count, diagnostic count, type count, symbol count, string count |
| Files | 6 | path string ID, source string ID, root node ID, node count, first specifier ID, specifier count |
| Nodes | 9 | file ID, tsrs kind, start, end, first child ID, child count, optional text string ID, optional type ID, optional symbol ID |
| Specifiers | 4 | literal node ID, kind (0 import, 1 export, 2 dynamic, 3 require), site flags (bit 0 JSON, bit 1 text, bit 2 TypeScript subpath probing), optional target file ID |
| Diagnostics | 6 | optional file ID, start, end, category (0 warning, 1 error, 2 suggestion, 3 message), TS code, localized message string ID |
| Types | 1 | checker display string ID |
| String offsets | 1 | One offset per string plus a terminal offset, relative to the start of the UTF-8 pool |
| UTF-8 pool | | Concatenated bytes, no terminators |

Files exclude declarations and default libraries. Absolute tsrs filenames sort by UTF-8 bytes. Each file starts with its SourceFile node. Breadth-first traversal of `for_each_child` assigns contiguous IDs to each ordered child list. A zero-length range may start at the end of a table. Missing positions use `NONE` for both bounds. The wire IDs follow `tsrs_ast::Kind` from revision `ec71d3e`. The 7.1.2 encoder reserves the removed `ImmediateKeyword` slot (139) and maps later kinds back to their v1 IDs. Review the mapping before upgrading tsrs. Incompatible wire changes require a new version. Text is available for identifiers, private identifiers, numeric, bigint, string and regexp literals, and template segments.

Identifier nodes carry the result of `get_type_at_location` and an optional `get_symbol_at_location_exported` identity. Types and symbols are numbered on first encounter by checker identity. Distinct types may print alike. Symbols have no separate payload in v1. Strings are interned on first use. Addresses and map iteration order never enter the wire format. Determinism assumes the same paths, options, inputs and tsrs revision.

The reader owns a private byte copy, validates section extents before walking the tables, decodes UTF-8 with fatal errors and checks references, spans, tree structure and ID ranges before returning. Fixed-width records are read on demand. Structural checks cannot verify the semantic truth of types or resolution. The buffer contains full source text and paths.

## Verification

Run `tools/test-snapshot.sh` with Node 24, `tsc`, a matching stage0 compiler and runtime, and Node declarations. Set `STAGE0`, `TSN_HOME`, `TSN_TYPE_ROOTS`, `NODE`, `TSC` or `SNAPSHOT_BIN` to override defaults. A prebuilt `SNAPSHOT_BIN` skips Cargo. Extra positional arguments are additional tsconfig paths.

The script checks strict TS, compares two independent encodes, then compares every decoded table and string with a Rust dump of the original in-memory records. Both Node and a tsn-built executable run the same checks. The fixture exercises diagnostics, imports, UTF-8 and checker identities. It rejects every truncated prefix, malformed header and table fields, invalid UTF-8 and trailing data. The second project is `compiler/ts` itself.

## Remaining bridge work

- Extract the encoder into a static library. Specify a request schema, status codes, panic containment and ownership for `tsn_tsrs_check` and `tsn_tsrs_free`. Keep the output allocation alive through all reads. Establish safe arena and checker teardown across repeated requests.
- Integrate the production driver’s configuration, discovery and diagnostic policy. The example uses one tsrs program, with no tsn-specific reloads. It records per-file syntax and semantic diagnostics, omitting related-information trees and global or configuration diagnostics.
- Extend the schema before lowering HIR. v1 lacks named child roles, full node flags, symbol declarations and structural types.
- Measure encoding and validation on large projects. Evaluate a borrowed view with an explicit lifetime before removing the reader’s defensive copy.

## Opt-in runtime module graph

Set `TSN_MODULE_GRAPH_DIR` to an existing output directory when running `tsn check`. The compiler writes `snapshot.bin` from its final frontend program after discovery and reloading, and `rust.ndjson` from the same package and built-in tables used in lowering. The TypeScript command computes its own edges from the snapshot and the live filesystem.

```sh
export TSN_LIB="$PWD/lib" TSN_NO_TELEMETRY=1
mkdir -p target/graph
TSN_MODULE_GRAPH_DIR="$PWD/target/graph" target/release/tsn check path/to/main.ts
node compiler/ts/graph.ts target/graph/snapshot.bin "$TSN_LIB/node"
# Or build and run the same TypeScript command natively.
target/release/tsn build compiler/ts/graph.ts -o target/tsn-graph
target/tsn-graph target/graph/snapshot.bin "$TSN_LIB/node"
```

Each line is a JSON array with the importer, literal start and end byte offsets, site kind, specifier, target kind, and target path or `null`. Site kinds are `import`, `export`, `dynamic` and `require`. Target kinds are `checker`, `builtin`, `esm`, `cjs`, `json`, `text`, `native-addon`, `unknown-builtin` and `unresolved`. Source paths are the compiler's loaded names. Asset paths come from the runtime resolver. Repeated sites remain distinct, including those sharing a runtime table entry.

Run `tools/test-module-graph.sh` with a current Rust compiler build, the matching runtime, Node 24, `tsc`, and Python 3. Install the TypeScript parser with `npm ci --prefix tools/node-compat`. The test checks strict TypeScript and compares the complete ordered edge lists from Rust, Node, and the tsn-built executable on the same filesystem. It covers local TypeScript, declaration-level type erasure, re-exports, npm and nested dependencies, conditional package imports, CommonJS, built-ins, JSON, text, native addon targets and unresolved dynamic sites. Additional project paths can be passed as arguments.

The three resolvers can agree even if the frontend dropped a request. To check their input, the test saves the live request in a private temporary directory. [An independent parser check](../tools/fv/check_module_sites.mjs) rereads each listed file from disk with TypeScript. Each top-level static import or re-export with a source must have exactly one corresponding site in declaration order, including duplicates. Entire `import type` and `export type` declarations are excluded. Individual type specifiers do not exclude the enclosing declaration.

A second ordered list covers one-argument `import()` calls with string literals or templates without substitutions. Parentheses, type assertions, `satisfies` and non-null assertions around the argument preserve its identity. An import in type position contributes no call. For both lists the check compares the kind, loader, decoded specifier and UTF-8 byte range of the literal including leading trivia.

This test assumes the listed files are available and unchanged. It cannot detect a missing file in the list or reconstruct virtual sources. It does not cover `require`, computed specifiers, import options, target selection or implicit dependencies. The parser runs only in the test suite.

This phase covers explicit literal resolution across the loaded program on POSIX. Rust still discovers and loads the source set and performs module evaluation ordering, implicit global and bootstrap dependencies, reachability, and computed imports. The graph records candidate edges before those steps and before runtime failure handling. Keep the snapshot and filesystem together during comparison. The compiler continues to lower using Rust resolution with the opt-in flag unset.

### Check a live build with the native TypeScript resolver

Build the helper once with a matching tsn installation, then set `TSN_MODULE_GRAPH_CHECK` to its executable path for the build being checked.

```sh
mkdir -p target
unset TSN_MODULE_GRAPH_CHECK TSN_MODULE_GRAPH_DIR
tsn build compiler/ts/graph.ts -o target/tsn-graph
TSN_MODULE_GRAPH_CHECK="$PWD/target/tsn-graph" tsn build tests/cases-multi/cjs_m01_nested_dep/main.ts -o target/app
```

The check runs after the final program, module order and dynamic dependencies are known, before HIR lowering. It also runs for direct C emission and other commands that prepare HIR. A requested check disables executable cache lookup and storage in the build/run driver. With the variable unset, builds keep normal caching and skip the protocol. Set the variable only for commands you want to check. An empty value is an invalid helper path.

Use a trusted executable. The compiler launches it directly with a cleared environment, without invoking a nested build or a shell. The helper has the caller's filesystem permissions. Its arguments are `--check-v2` and the built-in module directory. The private stdin pipe carries a JSON object with three arrays, `files`, `deps` and `plans`. The records in `files` follow the same order as the reference. Each record contains a path, the presence of top-level ES module syntax, two Boolean facts (`runtime` and `decorated`), and literal sites with byte spans, kind, loader, specifier, site flags and checker fallback index. Paths and specifiers can be sensitive. The check omits source bodies, type strings, diagnostics and the per-site answers being compared. It writes no graph files. The separate `TSN_MODULE_GRAPH_DIR` export still contains full source text if explicitly enabled.

The native helper uses the same TypeScript resolution code as the snapshot command against the live filesystem. Its stdout must contain the ordered, compact JSON edge arrays above and a `TSN-GRAPH/2 <count>` line, followed by one `TSN-SCC/1` line, a pair of `TSN-ORDER/1` and `TSN-EVENTS/1` lines per plan and a final `TSN-EXPOSED/1` line. Each line ends with LF. The compiler compares every field, including duplicate sites. A missing helper, nonzero exit, missing or extra output, incorrect count or first differing field fails the build before emission. A mismatch identifies the edge ordinal, importer, byte range, site kind, Rust target kind and differing field. Helper output and stderr are excluded from diagnostics. The helper also refuses a runtime module containing a decorator after transforms. Regenerate the helper with the matching core. The live protocol requires both facts even for files with no edges. The standalone snapshot command still compares literal edges only.

Rust supplies runtime membership and the presence of decorator nodes in the final tree. A declaration or type-only dependency can appear in the checker without running. The TypeScript helper applies `mayEmit` to each record before returning any edges. Rust separately inspects every module about to enter lowering, even if the helper is disabled or incorrectly allows the build. Either veto prevents emission. The policy check in `tools/fv/check_emit_policy.py` covers the Boolean decision and its composition over a list. It assumes correct frontend facts and does not prove discovery, transforms, or backend correctness.

Each virtual JavaScript file created by decorator lowering also carries an optional `emit` record in the live request. Its `source` is the original TypeScript path, `format` is `esm`, `cjs` or null for normal format detection, and `imports` pairs each literal specifier with its original local checker target. The helper maps those sources to the emitted paths in this request, then resolves the remaining sites against the filesystem with the virtual outputs visible. This record leaves the binary snapshot format unchanged.

### Module initialization and early reads

The second array, `deps`, describes the static dependencies of the modules selected for emission. Each row lists numeric indices into **this array**. These indices are independent of the paths and indices in `files`. Rust supplies the resolved adjacency, including built-in global providers. A dynamic import or a CommonJS load of an ES module starts its own evaluation plan. Its call site adds no static edge.

The native TypeScript helper computes strongly connected components with two iterative traversals. It appends one space and one canonical unsigned decimal rank per vertex to `TSN-SCC/1`, in row order. For an empty graph the line contains just the marker. Ranks must be smaller than the number of vertices. The compiler checks that ranks never decrease along an edge and that every vertex can reach and be reached from its rank's representative within that rank. These checks allow different numberings of independent components. Invalid answers abort the build. The checked build uses the returned partition directly. A standalone Rust build computes its own partition with Tarjan's algorithm.

The third array, `plans`, gives the ordered `roots` and a Boolean `skipStartup` for each walk. The first plan walks the startup roots. Each later plan walks one literal or computed import target or one ES module loaded by CommonJS. Dynamic imports skip the startup closure. A synchronous `require` can occur during startup and needs the full walk with per-module guards. Plans are independent of previous lazy walks. Failed loads without a module have no plan.

The helper visits each new vertex in dependency order and appends it on return. A `TSN-ORDER/1` line contains a space and a canonical unsigned decimal index per visited vertex, in that postorder. An empty plan still requires a line containing just the marker. In checked builds Rust numbers the vertices by filename and keeps the expected orders private. It compares all plans exactly before using them to identify early reads. The helper checks traversal of the supplied graph. Rust still selects roots, dependencies and their order. The check does not establish when a caller invokes a dynamic load.

Each order is immediately followed by `TSN-EVENTS/1`. Every module contributes two space-separated fields. `+at:member` marks its first entry and `-at:member` marks successful completion of the entire component. Both numbers use canonical unsigned decimal. `at` counts body positions passed in a fresh successful walk and `member` indexes this plan's postorder, starting at zero. An empty plan has only the marker. Ties are significant. For example, with A importing B, the order B, A can arise from either of these walks.

| Roots | Events |
| --- | --- |
| B, A | `+0:0 -1:0 +1:1 -2:1` |
| A | `+0:1 +0:0 -1:0 -2:1` |

Only in the second walk is A active while B runs. TypeScript records entries by component and commits all members in reverse entry order when the first member finishes. Rust uses a single pending stack. It compares the complete schedule byte for byte and keeps the selected events for lowering. Plans are checked even when no events will be emitted.

For requests with plans, the helper ends with `TSN-EXPOSED/1`, one space and one bit per vertex in `deps` order, even for an empty set of exposed vertices. Within each plan, it marks the closed interval of each edge to the same or a later postorder position. A bit is 1 if any plan marks that vertex. Rust checks the bits independently using component spans on each verified plan. The checked build uses the returned bits to protect early reads. Rebuild older helpers before enabling the check.

When synchronous evaluation throws, each module already entered on this walk that depends on the failure must retain the same reason. A later import can start at a different member of a cycle. For example, let A import B then X, and B import A then Y. If the walk from A fails in Y, a subsequent import of B must report that same failure before running X. Importing X directly can still run it.

Rust uses the component ranks and the ordered dependency rows to recover entry and completion events for a lazy plan. It checks for a cached failure on entry to each member of a multi-module cycle. Members stay pending until the whole component finishes, including members whose own bodies have returned. For an acyclic caller the same dependency prefix always leads back to the failure. Modules with their own initialization guard also remember throws, including `throw undefined`. The reachability test in `src/module_components.rs` checks the pending set at every entry and body on all four-vertex graphs without self-loops in fixed edge order. This test covers serial evaluation of synchronous modules. It does not model reentrant loads or top-level await.

For synchronous CommonJS loads of ES modules, the compiler also tracks entry and completion during startup and lazy evaluation. When the body of U runs on a fresh walk, X is active exactly when it has already been entered and has a path to U, counting the path of length zero. This includes singletons waiting for a dependency and members whose own bodies have returned while their component is pending. A separate three-vertex test checks this rule with multiple roots and selected subsets of modules.

A synchronous require of an active ES module throws `ERR_REQUIRE_CYCLE_MODULE` before any new body runs. The link check also looks for an active dependency of a fresh target. It stops descending at a previously evaluated module, including a failed one. Evaluation replays that failure at its turn, after any earlier siblings. A rejected link leaves the fresh target available for a later load. Ordinary CommonJS cycles can still see partial exports. The graph checks cover activity intervals. Runtime tests separately exercise mixed module loading, error identity and retry. These checks do not prove asynchronous or arbitrary reentrant behavior.

Consider A importing B and then C. If B imports a hoisted function from A that reads C, B can call it before C initializes. This can happen even when C has no imports. For each evaluation plan the compiler marks the spans between members of the same component in depth-first postorder, plus self-loops. These spans include C. They determine which lexical bindings need initialization checks and which modules must run in order. An early read of `var` sees `undefined`. An early read of a lexical binding throws a `ReferenceError`, subject to [D1](deviations.md) for pure definitions in actual cycles. Acyclic modules inside a span remain in runtime order even with D1 enabled.

The [proof obligations](../tools/fv/scc.md) cover the certificate and the span rule under explicit graph and traversal assumptions. They do not prove source resolution or code generation. The TypeScript tests independently compare all 66,067 directed graphs on up to four vertices against transitive closure.

`tools/test-module-graph.sh` exercises both protocols, linked builds with a warm executable cache, incorrect native answers, missing and failed helpers, and empty graphs.

## Rebuild the driver and graph checker

The Linux x86-64 job of the manual CI workflow runs the following checks. Use Node 24.22.2 for the built-in inventory, Python 3.11 or later, TypeScript, the Node declarations, and a Forge-enabled stage 0 with matching runtime libraries. From a checkout prepared as in CI, run

```sh
export STAGE0="$PWD/target/release/tsn" TSN_HOME="$PWD" TSN_LIB="$PWD/lib"
export TSN_TYPE_ROOTS="$PWD/node_modules/@types"
export TSC="$PWD/tools/node-compat/node_modules/typescript/bin/tsc"
export TSN_BOOTSTRAP_DIR="$PWD/target/checked-bootstrap"
bash tools/fv/check_edge_policy.sh
python3 -B compiler/ts/tests/resolve-diff.py --tsn "$STAGE0"
bash tools/test-snapshot.sh
bash tools/test-module-graph.sh
bash tools/bootstrap-stage1.sh --graph
cmp "$TSN_BOOTSTRAP_DIR/stage2.c" "$TSN_BOOTSTRAP_DIR/release/stage2.c"
cmp "$TSN_BOOTSTRAP_DIR/graph2.c" "$TSN_BOOTSTRAP_DIR/release/graph2.c"
```

In graph mode, stage 0 builds a native checker from `compiler/ts/graph.ts`. On each backend, the previous driver builds the next TypeScript driver, which then builds a new checker. The preceding checker must validate both builds. Every checked build must report a nonempty graph and a verified partition. Linked builds must use the requested linker. Stage 2 and stage 3 must agree byte for byte within each backend on the two executables and their C output. A repeated build with a deliberately incorrect checker must fail without writing its requested executable. Both the Rust and TypeScript drivers bypass the executable cache when a check is requested.

The two drivers still use the same Rust compiler core and tsrs frontend. Matching builds establish reproducibility with that toolchain. A shared error in the input facts could survive comparison, so the module tests also assert specific expected edges, including the three `require` calls of the `.cts` service.

### What the proof covers

Before building the first checker, `--graph` runs `tools/fv/verify_edge_policy.py` on the actual `compiler/ts/edge-policy.ts` source. The checker accepts only a sequence of guarded literal returns and a default return. It rejects unknown syntax and unreachable rules. A bit represents one assignment to the six Boolean parameters. The checker computes the assignments reaching each return and compares the six disjoint result sets with a separately written contract over all 64 inputs.

The policy selects which source owns an edge. A supported `require` consults the runtime table before built-ins. An import checks built-ins first, treats an unknown dynamic `node:` specifier separately, then tries the runtime table and checker. A table entry that records failure still owns the answer. The proof assumes accurate inputs, including whether the site permits `require`. It does not cover site discovery, filesystem lookups, type checking, native code generation or the runtime. The separate execution test compares the table against Node and both native backends, including GC stress runs.
