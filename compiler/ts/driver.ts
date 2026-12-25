import { spawn, spawnSync } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import process from "node:process";
import { cacheKey, dependencyList, lookup, projectFiles, readText, snapshot, store } from "./cache.ts";
import { cacheDirectory, cCompiler, coreBinary, exitStatus, isFile, missingCompiler,
  missingRuntimeLibrary, stripExecutable, tsnHome } from "./env.ts";

const usage = `usage: tsn run [--watch] [--no-cache] [--release] [--cc-flag F]... [--backend c|forge] [--format json] [--max-errors N] [-v] <entry.ts | tsconfig.json | dir> [--] [args...]
       tsn build [--no-cache] [--release] [--strip] [--cc-flag F]... [--backend c|forge] [-v] <entry.ts | tsconfig.json | dir> -o <executable>
       tsn build --staticlib [--rust-bindings] <entry.ts> -o <library.a>  (C backend, also writes library.h and optionally library.rs)
  (default backend: forge, fast to build, where available; --release: the C backend, optimized by the C compiler)`;

const commonFlags = "  --cc-flag F pass F to the C compiler\n"
  + "  --backend B c or forge (the default where Forge is available: Forge object code, built with cargo feature `forge`)\n"
  + "  -v          say what the driver does\n";

type Backend = "c" | "forge";

interface Options {
  cache: boolean;
  verbose: boolean;
  watch: boolean;
  strip: boolean;
  forge: boolean;
  explicitBackend: boolean;
  project: string;
  output: string;
  ccFlags: string[];
  diagnostics: string[];
  programArgs: string[];
}

function parse(args: string[], run: boolean): Options {
  const opts: Options = {
    // A cached executable would skip the requested frontend check (src/driver.rs).
    cache: process.env.TSN_MODULE_GRAPH_CHECK === undefined,
    verbose: false, watch: false, strip: false, forge: false, explicitBackend: false,
    project: "", output: "", ccFlags: [], diagnostics: [], programArgs: [],
  };
  let release = false;
  let backend: Backend | undefined;
  for (let i = 0; i < args.length; i++) {
    const flag = args[i];
    if (run && opts.project) {
      opts.programArgs = args.slice(flag === "--" ? i + 1 : i);
      break;
    }
    if (flag === "--no-cache") opts.cache = false;
    else if (flag === "-v" || flag === "--verbose") opts.verbose = true;
    else if (flag === "--release") release = true;
    else if (run && (flag === "--watch" || flag === "-w")) opts.watch = true;
    else if (flag === "--strip") {
      if (run) throw new Error("--strip writes the executable: use `tsn build --strip <entry.ts> -o <executable>`");
      opts.strip = true;
    } else if (flag === "--backend" || flag.startsWith("--backend=")) {
      const value = flag === "--backend" ? args[++i] : flag.slice("--backend=".length);
      if (value !== "c" && value !== "forge") throw new Error("--backend needs c or forge");
      backend = value;
    } else if (flag === "--format" || flag === "--max-errors" || flag === "--color") {
      const value = args[++i];
      if (value === undefined) throw new Error(flag + " needs a value");
      opts.diagnostics.push(flag, value);
    } else if (flag === "--cc-flag") {
      const value = args[++i];
      if (value === undefined) throw new Error("--cc-flag needs a value");
      opts.ccFlags.push(value);
    } else if (!run && flag === "-o") {
      const value = args[++i];
      if (value === undefined) throw new Error("-o needs a file name");
      opts.output = value;
    } else if (!run && flag === "--") {
      continue;
    } else if (opts.project) throw new Error("unexpected argument " + flag);
    else if (flag.startsWith("-")) throw new Error("unknown option " + flag);
    else opts.project = flag;
  }
  if (!opts.project) throw new Error("missing entry file or tsconfig");
  if (release && backend === "forge") throw new Error("--release builds with the C backend (leave out --backend forge)");
  const supported = (process.platform === "linux" && (process.arch === "x64" || process.arch === "arm64"))
    || (process.platform === "darwin" && process.arch === "arm64");
  if (!supported && backend === "forge") {
    console.error("tsn: --backend=forge: not available on this platform yet (Linux x86_64 / arm64, macOS arm64 only); using the C backend");
  }
  opts.forge = supported && (backend === "forge" || (!backend && !release));
  opts.explicitBackend = backend !== undefined;
  return opts;
}

interface Build {
  status: number;
  deps: string[];
  executable: string;
  temporary: string;
}

interface Context {
  core: string;
  home: string;
  cache: string;
  project: string;
}

// The core's existing build command emits source and dependencies. Its Forge
// environment additionally asks it for an object file and the matching C glue.
function invokeCore(core: string, args: string[], env: NodeJS.ProcessEnv = process.env): number {
  const child = spawnSync(core, args, { stdio: "inherit", env });
  if (child.error) throw new Error(`cannot run ${core}: ${child.error.message}`);
  return child.status ?? 2;
}

export function buildCommand(args: string[]): number {
  // The core validates and publishes the archive and all companion files.
  // Never send this through the single-executable cache or rewrite its -o.
  if (args.includes("--staticlib") || args.includes("--rust-bindings")) {
    return invokeCore(coreBinary(), ["build", ...args]);
  }
  return args.includes("-o") && !args.includes("--emit-c")
    ? driver("build", args) : coreCommand("build", args);
}

export function coreCommand(command: string, args: string[]): number {
  if (command !== "build" || !args.includes("--emit-c")) return invokeCore(coreBinary(), [command, ...args]);
  const forwarded = ["build"];
  let output = process.env.TSN_OUT;
  for (let i = 0; i < args.length; i++) {
    const flag = args[i];
    if (flag === "--emit-c") continue;
    if (flag === "-o") {
      output = args[++i];
      if (output === undefined) throw new Error("-o needs a file name");
    } else {
      forwarded.push(flag);
    }
  }
  const env = output === undefined ? process.env : { ...process.env, TSN_OUT: output };
  return invokeCore(coreBinary(), forwarded, env);
}

function compile(opts: Options, context: Context, key: string, files: string[]): Build {
  const { core, home, cache, project } = context;
  const forge = opts.forge;
  // Retry through the C cache. The original key is shared with explicit Forge builds.
  const fallback = () => obtain({ ...opts, forge: false }, context, files);
  const missing = missingCompiler(forge);
  if (missing) throw new Error(missing);
  const started = Date.now();
  const before = snapshot(files);
  const tmpRoot = join(cache, "tmp");
  mkdirSync(tmpRoot, { recursive: true });
  const temporary = mkdtempSync(join(tmpRoot, "build-"));
  const c = join(temporary, "out.c");
  const object = join(temporary, "out.o");
  const depfile = join(temporary, "deps");
  const executable = join(temporary, "prog");
  let deps: string[] = [];
  let keep = false;
  try {
    const env = { ...process.env, TSN_HOME: home, TSN_OUT: c, TSN_DEPFILE: depfile,
      TSN_QUIET: "1", TSN_TELEMETRY_CHILD: "1", TSN_BACKEND: "c" };
    const forgeLink = join(home, "tools/forge/forge-cc.sh");
    if (forge) {
      const archive = spawnSync("bash", [join(home, "tools/forge/build-rt.sh"), "-DTSN2_CTR=1", "-DTSN2_GETM_PROTO=1"],
        { encoding: "utf8", env });
      if (archive.status !== 0) {
        if (opts.explicitBackend) throw new Error("--backend=forge: cannot build the runtime archive (tools/forge/build-rt.sh)");
        console.error("tsn: the Forge backend is not usable here (tools/forge/build-rt.sh failed); building with the C backend");
        return fallback();
      }
      Object.assign(env, { TSN_BACKEND: "forge", TSN_FORGE_OBJ: object, TSN_FORGE_RTSYMS: archive.stdout.trim() + ".syms",
        TSN_FORGE_EARLY: forgeLink, TSN_FORGE_EARLY_FLAGS: opts.ccFlags.join("\n") });
    }
    if (opts.verbose) console.error("tsn: compiling " + project);
    const status = invokeCore(core, ["build", ...opts.diagnostics, project], env);
    deps = dependencyList(depfile);
    if (status !== 0) return { status: status === 1 ? 1 : 2, deps, executable: "", temporary: "" };
    if (forge && !isFile(object)) {
      if (opts.explicitBackend) {
        throw new Error("--backend=forge: this tsn was built without the Forge backend (cargo feature `forge`)");
      }
      return fallback();
    }
    const missingLib = missingRuntimeLibrary(home, readText(c));
    if (missingLib) throw new Error(missingLib);

    if (opts.verbose) console.error(`tsn: linking (${forge ? "forge" : "C"} backend)`);
    const args = forge ? [forgeLink, c, object] : [join(home, "tools/v2-rtpgo-cc.sh"), c];
    const linked = spawnSync("bash", [...args, executable, ...opts.ccFlags], { stdio: "inherit", env });
    if (linked.error) throw new Error(`cannot run the C compiler driver (bash ${join(home, "tools")}): ${linked.error.message}`);
    if (linked.status !== 0) {
      if (forge && !opts.explicitBackend) {
        console.error("tsn: the Forge backend could not link the program (tools/forge/forge-cc.sh); building with the C backend");
        return fallback();
      }
      const cc = cCompiler(forge);
      if (spawnSync(cc, ["--version"]).status !== 0) {
        throw new Error(`the C compiler \`${cc}\` does not work on this machine (\`${cc} --version\` fails): fix the C toolchain\n     (e.g. reinstall gcc / build-essential or Apple's command line tools) and run the command again.`);
      }
      keep = true;
      throw new Error(`the C compiler failed on the generated code (a tsn bug: please report it with the program); generated C kept at ${c}`);
    }
    const output = key ? store(cache, key, deps, files, executable, started, before) : executable;
    keep = output === executable;
    return { status: 0, deps, executable: output, temporary: keep ? temporary : "" };
  } finally {
    if (!keep) rmSync(temporary, { recursive: true, force: true });
  }
}

function obtain(opts: Options, context: Context, files: string[]): Build {
  const key = opts.cache ? cacheKey(context.home, context.core, context.project, opts.forge, opts.ccFlags) : "";
  const cached = key ? lookup(context.cache, key, files) : undefined;
  if (cached) {
    if (opts.verbose) console.error(`tsn: up to date (${cached.executable})`);
    return { status: 0, deps: cached.deps, executable: cached.executable, temporary: "" };
  }
  return compile(opts, context, key, files);
}

function clean(build: Build): void {
  if (build.temporary) rmSync(build.temporary, { recursive: true, force: true });
}

function watch(opts: Options, context: Context): number {
  let child: ChildProcess | undefined;
  let files: string[] = [];
  let previous = "";
  let rebuilding = false;

  function note(message: string): void {
    console.error(process.stderr.isTTY ? `\x1b[2m[tsn] ${message}\x1b[0m` : `[tsn] ${message}`);
  }

  function start(): void {
    const project = projectFiles(context.project);
    files = project;
    try {
      const build = obtain(opts, context, project);
      files = project.concat(build.deps);
      if (build.status === 0) {
        const program = spawn(build.executable, opts.programArgs, { stdio: "inherit" });
        child = program;
        program.once("error", (error) => note(`cannot run ${build.executable}: ${error.message}`));
        program.once("close", (code: number | null) => {
          clean(build);
          if (child === program) {
            child = undefined;
            note(`exited with ${code === null ? "a signal" : "code " + code}; waiting for changes`);
          }
        });
      } else {
        note("build failed; waiting for changes");
      }
    } catch (error) {
      note((error as Error).message);
      note("build failed; waiting for changes");
    }
    previous = snapshot(files);
  }

  start();
  setInterval(() => {
    if (rebuilding || snapshot(files) === previous) return;
    rebuilding = true;
    setTimeout(() => {
      const program = child;
      child = undefined;
      const rebuild = () => {
        note("change detected; rebuilding");
        start();
        rebuilding = false;
      };
      if (!program) {
        rebuild();
        return;
      }
      const force = setTimeout(() => program.kill("SIGKILL"), 2000);
      program.once("close", () => {
        clearTimeout(force);
        rebuild();
      });
      program.kill("SIGTERM");
    }, 100);
  }, 200);
  return 0;
}

export function driver(command: string, args: string[]): number {
  const run = command === "run";
  if (args.length === 0 || args[0] === "--help" || args[0] === "-h") {
    const watched = run ? "  --watch     rebuild and rerun when a source file changes\n" : "";
    const buildFlags = run ? "" : "  --rust-bindings  generate Rust declarations beside the --staticlib C header\n"
      + "  --strip     strip the executable after linking (needs `strip`; the smallest binaries)\n";
    console.log(usage + "\n\n" + watched + "  --no-cache  always rebuild\n"
      + "  --release   the C backend, optimized by the C compiler (slower to build, smaller and faster to run)\n"
      + buildFlags + commonFlags + "Cache: $TSN_CACHE_DIR or ~/.cache/tsn (executables by content fingerprint; at most 64 kept)");
    return args.length === 0 ? 2 : 0;
  }
  let opts: Options;
  try {
    opts = parse(args, run);
  } catch (error) {
    console.error(`tsn: ${(error as Error).message}\n${usage}`);
    return 2;
  }
  const core = coreBinary();
  const home = tsnHome(core);
  let project = resolve(opts.project);
  const stat = statSync(project, { throwIfNoEntry: false });
  if (stat?.isDirectory()) {
    project = join(project, "tsconfig.json");
    if (!isFile(project)) throw new Error(opts.project + ": no tsconfig.json in this directory");
  } else if (!stat?.isFile()) {
    throw new Error(opts.project + ": no such file");
  }
  project = realpathSync(project);

  const context = { core, home, cache: cacheDirectory(), project };
  if (opts.watch) return watch(opts, context);
  const build = obtain(opts, context, projectFiles(project));
  try {
    if (build.status !== 0) return build.status;
    if (run) {
      const child = spawnSync(build.executable, opts.programArgs, { stdio: "inherit" });
      if (child.error) throw new Error(`cannot run ${build.executable}: ${child.error.message}`);
      return exitStatus(child.status, child.signal);
    }
    copyFileSync(build.executable, opts.output);
    chmodSync(opts.output, statSync(build.executable).mode & 0o777);
    if (opts.strip) stripExecutable(opts.output);
    if (opts.verbose) console.error("tsn: wrote " + opts.output);
    return 0;
  } finally {
    clean(build);
  }
}
