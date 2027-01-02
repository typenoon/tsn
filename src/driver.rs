//! The one-command driver: `tsn run`, `tsn build -o`, `--watch`.
//!
//! `tsn run [options] <entry.ts | tsconfig.json | dir> [--] [program args...]` compiles, links and runs a program in one step.
//! `tsn build [options] <entry.ts | tsconfig.json | dir> -o <executable>` writes the executable instead of running it.
//!
//! Pipeline: the project is compiled by this same executable in a child process (`tsn build <tsconfig>` with TSN_OUT pointing into
//! the cache), the C is compiled and linked with the runtime (tools/v2-rtpgo-cc.sh), and the executable is stored in the cache
//! under a fingerprint of everything that determines it:
//!   * the content of every source file the compiler loaded for the program (the entry's import closure, tsn's own lib/ sources it
//!     pulled in, declaration files, JSON modules: the list comes from the compiler itself, TSN_DEPFILE),
//!   * the tsn version (crate version + this executable's size/mtime + the runtime headers under rt/ and the linked static libraries),
//!   * the compile options (the tsconfig text, the driver options, every TSN_* environment variable).
//! A second `tsn run` with nothing changed re-hashes the recorded source files and executes the cached binary directly (no
//! compiler, no C compiler). Going back to an earlier version of the sources hits its cached binary again.
//! The manifest records file and directory probes from both module resolvers. For example, an import of ./a resolved to
//! ./a/index.ts remains valid only until a higher-priority file such as ./a.ts appears.
//!
//! A source entry is turned into a generated tsconfig in the cache: it extends the nearest `tsconfig.json` above the entry when
//! there is one (so the project's compiler options apply), otherwise it uses tsn's own defaults: `strict`, `target: esnext` and the
//! ES module options (`module: esnext`, `moduleResolution: bundler`, `moduleDetection: force`), so a standalone TS script is an ES
//! module — `import.meta.url` and top-level `await` type-check and run with no tsconfig.json at all (as in Node 24, which
//! autodetects ESM for such a file). Node's CommonJS wrapper names
//! (`__dirname`, `__filename`) do not exist in TypeScript entries (TSN1010). JavaScript entries use Node's module format rules.
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

/// 128-bit FNV-1a: stable across versions and platforms (the cache keys must not depend on a randomly seeded hasher).
pub struct Fnv(u128);
impl Fnv {
    pub fn new() -> Fnv {
        Fnv(0x6c62272e07bb014262b821756295c58d)
    }
    pub fn bytes(&mut self, b: &[u8]) -> &mut Fnv {
        const P: u128 = 0x0000000001000000000000000000013B;
        for &x in b {
            self.0 ^= x as u128;
            self.0 = self.0.wrapping_mul(P);
        }
        self
    }
    /// A length-prefixed field (so that ("ab","c") and ("a","bc") differ).
    pub fn field(&mut self, b: &[u8]) -> &mut Fnv {
        self.bytes(&(b.len() as u64).to_le_bytes());
        self.bytes(b)
    }
    pub fn fold64(&self) -> u64 {
        (self.0 >> 64) as u64 ^ self.0 as u64
    }
    pub fn hex(&self) -> String {
        format!("{:032x}", self.0)
    }
}

pub fn hash_bytes(b: &[u8]) -> String {
    Fnv::new().bytes(b).hex()
}

#[path = "embed_archive.rs"]
mod embed_archive;

#[derive(Clone)]
struct Opts {
    staticlib: bool,
    rust_bindings: bool,
    cache: bool,
    watch: bool,
    out: Option<String>,
    /// extra options for the C compiler (`--cc-flag X`, repeatable)
    cc_flags: Vec<String>,
    /// print what the driver does (cache hit / build / link) on stderr
    verbose: bool,
    /// diagnostic options handed to the compiler (`--format`, `--max-errors`, `--color`)
    diag_args: Vec<String>,
    /// the Forge backend: the functions Forge covers compiled by Forge (src/emit_forge.rs), the rest as C (feature `forge`).
    /// The default where Forge is wired up (`FORGE_PLATFORM`), except for `--release`; `--backend c|forge` chooses.
    forge: bool,
    /// `--backend` given: a Forge failure is an error, not a fallback to C
    forge_explicit: bool,
    /// `--strip`: run `strip` on the executable `tsn build -o` writes (a smaller binary; the README's headline sizes)
    strip: bool,
    project: String,
    prog_args: Vec<String>,
}

const USAGE: &str = "usage: tsn run [--watch] [--no-cache] [--release] [--cc-flag F]... [--backend c|forge] [--format json] [--max-errors N] [-v] <entry.ts | tsconfig.json | dir> [--] [args...]\n       tsn build [--no-cache] [--release] [--strip] [--cc-flag F]... [--backend c|forge] [-v] <entry.ts | tsconfig.json | dir> -o <executable>\n       tsn build --staticlib [--rust-bindings] <entry.ts> -o <library.a>  (C backend, also writes library.h and optionally library.rs)\n  (default backend: forge, fast to build, where available; --release: the C backend, optimized by the C compiler)";

/// Forge's object code is wired up for Linux x86_64 / arm64 and macOS arm64 (src/emit_forge.rs `triple`;
/// tools/forge/forge-cc.sh); elsewhere the C backend builds the program
const FORGE_PLATFORM: bool = cfg!(feature = "forge") && cfg!(any(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")), all(target_os = "macos", target_arch = "aarch64")));

fn parse(args: &[String], is_run: bool) -> Result<Opts, String> {
    let mut o = Opts { staticlib: false, rust_bindings: false, cache: true, watch: false, out: None, cc_flags: vec![], verbose: false, diag_args: vec![], forge: false, forge_explicit: false, strip: false, project: String::new(), prog_args: vec![] };
    let (mut backend, mut release) = (None, false);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if !o.project.is_empty() && is_run {
            // everything after the entry belongs to the program (an optional `--` separator is dropped)
            o.prog_args = args[i..].to_vec();
            if o.prog_args.first().is_some_and(|x| x == "--") {
                o.prog_args.remove(0);
            }
            break;
        }
        match a {
            "--watch" | "-w" if is_run => o.watch = true,
            "--no-cache" => o.cache = false,
            "--staticlib" if !is_run => o.staticlib = true,
            "--rust-bindings" => o.rust_bindings = true,
            "-v" | "--verbose" => o.verbose = true,
            "--release" => release = true,
            // (`tsn build -o` writes the executable; `tsn run` has no file of the user's to strip: the cached binary stays as it is)
            "--strip" if !is_run => o.strip = true,
            "--strip" => return Err("--strip writes the executable: use `tsn build --strip <entry.ts> -o <executable>`".into()),
            "--backend=c" => backend = Some(false),
            "--backend=forge" => backend = Some(true),
            "--backend" => {
                i += 1;
                match args.get(i).map(String::as_str) {
                    Some("c") => backend = Some(false),
                    Some("forge") => backend = Some(true),
                    _ => return Err("--backend needs c or forge".into()),
                }
            }
            "--format" | "--max-errors" | "--color" => {
                i += 1;
                o.diag_args.push(a.to_string());
                o.diag_args.push(args.get(i).ok_or(format!("{a} needs a value"))?.clone());
            }
            "--cc-flag" => {
                i += 1;
                o.cc_flags.push(args.get(i).ok_or("--cc-flag needs a value")?.clone());
            }
            "-o" if !is_run => {
                i += 1;
                o.out = Some(args.get(i).ok_or("-o needs a file name")?.clone());
            }
            "--" if !is_run => {}
            _ if a.starts_with('-') && o.project.is_empty() => return Err(format!("unknown option {a}")),
            _ if o.project.is_empty() => o.project = a.to_string(),
            _ => return Err(format!("unexpected argument {a}")),
        }
        i += 1;
    }
    if o.rust_bindings && !o.staticlib {
        return Err("--rust-bindings requires `tsn build --staticlib`".into());
    }
    if o.project.is_empty() {
        return Err("missing entry file or tsconfig".into());
    }
    if !is_run && o.out.is_none() {
        return Err("missing -o output".into());
    }
    if o.staticlib {
        if backend == Some(true) || o.strip {
            return Err("--staticlib requires the C backend and cannot use --strip".into());
        }
        if !crate::embed::is_entry(&o.project) {
            return Err("--staticlib requires a .ts or .mts entry file".into());
        }
        if !o.out.as_ref().is_some_and(|s| s.ends_with(".a")) {
            return Err("--staticlib requires -o <library.a>".into());
        }
        o.cache = false;
        backend = Some(false);
    }
    if release && backend == Some(true) {
        return Err("--release builds with the C backend (leave out --backend forge)".into());
    }
    o.forge_explicit = backend.is_some();
    o.forge = backend.unwrap_or(!release && FORGE_PLATFORM);
    if o.forge && cfg!(feature = "forge") && !FORGE_PLATFORM {
        eprintln!("tsn: --backend=forge: not available on this platform yet (Linux x86_64 / arm64, macOS arm64 only); using the C backend");
        o.forge = false;
    }
    Ok(o)
}

/// The tsn installation directory (holds rt/ and tools/): TSN_HOME, else the first ancestor of this executable that has rt/tsn2.h.
pub fn tsn_home() -> Option<PathBuf> {
    if let Ok(h) = std::env::var("TSN_HOME") {
        return Some(PathBuf::from(h));
    }
    let exe = std::env::current_exe().ok()?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let mut d = exe.parent();
    while let Some(p) = d {
        if p.join("rt/tsn2.h").is_file() {
            return Some(p.to_path_buf());
        }
        d = p.parent();
    }
    None
}

/// The cache directory: TSN_CACHE_DIR, else $XDG_CACHE_HOME/tsn, else ~/.cache/tsn.
pub(crate) fn cache_dir() -> PathBuf {
    if let Ok(d) = std::env::var("TSN_CACHE_DIR") {
        return PathBuf::from(d);
    }
    if let Ok(d) = std::env::var("XDG_CACHE_HOME")
        && !d.is_empty()
    {
        return PathBuf::from(d).join("tsn");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".cache/tsn")
}

fn stamp(h: &mut Fnv, p: &Path) {
    h.field(p.to_string_lossy().as_bytes());
    if let Ok(m) = std::fs::metadata(p) {
        h.bytes(&m.len().to_le_bytes());
        if let Ok(t) = m.modified()
            && let Ok(d) = t.duration_since(SystemTime::UNIX_EPOCH)
        {
            h.bytes(&d.as_nanos().to_le_bytes());
        }
    }
}

/// What "the tsn version" means for the cache: crate version, this executable, the runtime (rt/), the link scripts and libraries.
fn version_key(home: &Path) -> String {
    let mut h = Fnv::new();
    h.field(env!("CARGO_PKG_VERSION").as_bytes());
    if let Ok(e) = std::env::current_exe() {
        stamp(&mut h, &e);
    }
    for dir in ["rt", "rt/prof"] {
        let mut v: Vec<PathBuf> = std::fs::read_dir(home.join(dir)).map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file()).collect()).unwrap_or_default();
        v.sort();
        for p in v {
            stamp(&mut h, &p);
        }
    }
    for f in ["tools/v2-rtpgo-cc.sh", "tools/v2-libs.sh", "tools/forge/build-rt.sh", "tools/forge/forge-cc.sh", "net/target/release/libtsn_net.a", "icu/target/release/libtsn_icu.a"] {
        stamp(&mut h, &home.join(f));
    }
    h.hex()
}

fn abs(p: &str) -> PathBuf {
    let p = Path::new(p);
    let a = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    a.canonicalize().unwrap_or(a)
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The type root holding the Node type definitions bundled with this installation (`<tsn home>/types/node_modules/@types`,
/// put there by tools/package-release.sh; not in git), if it has `@types/node`. `home`: the installation (tsn_home()).
fn bundled_types_root_at(home: &Path) -> Option<PathBuf> {
    let d = home.join("types/node_modules/@types");
    d.join("node/index.d.ts").is_file().then_some(d)
}

/// Whether the generated tsconfig takes the bundled Node types: whenever the project picks no type roots of its own and nothing
/// above the entry already provides `@types/node` (a project's own copy always wins: it is found by the scan, so "node" is then in
/// `types`). A project that names `types` itself keeps its own list: the bundled root only makes `"types": ["node"]` resolvable
/// instead of a TS2591 that asks the user to add what the project already set (the `types` list still decides what is included, so
/// a project with, say, `"types": ["jest"]` is unaffected by the extra root).
fn want_bundled_node(own_roots: bool, types: &[String]) -> bool {
    !own_roots && !types.iter().any(|t| t == "\"node\"")
}

/// Source arguments handled by both the executable driver and the compiler's direct build/check path.
pub fn is_entry_name(name: &str) -> bool {
    crate::npm::is_js_name(name) || [".ts", ".mts", ".cts", ".tsx"].iter().any(|ext| name.ends_with(ext))
}

/// The text of the generated tsconfig for a source entry: it extends `base` (the nearest `tsconfig.json` above the entry) when
/// there is one, else the defaults (strict, esnext, ES module: see the module comment). `roots` / `types` are the type roots and
/// inclusion list found for the entry (the project's `node_modules/@types` chain, the bundled Node types); the project's own
/// `typeRoots` or `types` are never written over.
fn generated_config(base: Option<&Path>, name: &str, own_roots: bool, own_types: bool, roots: &[String], types: &[String]) -> String {
    // An explicit JS entry must be loaded even when the nearest project excludes JS. Inherit its checkJs setting.
    let allow_js = if crate::npm::is_js_name(name) { ", \"allowJs\": true" } else { "" };
    let mut type_roots = if own_roots || roots.is_empty() { String::new() } else { format!(", \"typeRoots\": [{}]", roots.join(", ")) };
    if !own_types && !own_roots && !types.is_empty() {
        type_roots.push_str(&format!(", \"types\": [{}]", types.join(", ")));
    }
    match base {
        Some(b) => format!(
            "{{ \"extends\": {}, \"compilerOptions\": {{ \"noEmit\": true{allow_js}{type_roots} }}, \"files\": [{}], \"include\": [] }}\n",
            json_str(&b.to_string_lossy()),
            json_str(name)
        ),
        None => format!(
            "{{ \"compilerOptions\": {{ \"strict\": true, \"target\": \"esnext\", \"module\": \"esnext\", \"moduleResolution\": \"bundler\", \"moduleDetection\": \"force\", \"allowImportingTsExtensions\": true, \"noEmit\": true{allow_js}{type_roots} }}, \"files\": [{}] }}\n",
            json_str(name)
        ),
    }
}

pub(crate) fn nearest_config(p: &Path) -> Option<PathBuf> {
    let mut d = p.parent();
    while let Some(dir) = d {
        let c = dir.join("tsconfig.json");
        if c.is_file() {
            return Some(c);
        }
        // Stop at the project boundary (package.json or .git) so an unrelated ancestor
        // tsconfig (e.g. /tmp/tsconfig.json) is never picked up silently.
        if dir.join("package.json").is_file() || dir.join(".git").exists() {
            break;
        }
        d = dir.parent();
    }
    None
}

/// The tsconfig to compile: a tsconfig file or directory as given; for a source entry a generated one in the cache
/// (extending the nearest tsconfig.json above the entry, else the default options). Returns its absolute path.
pub fn project_config(arg: &str) -> Result<PathBuf, String> {
    let p = abs(arg);
    if p.is_dir() {
        let c = p.join("tsconfig.json");
        return if c.is_file() { Ok(c) } else { Err(format!("{}: no tsconfig.json in this directory", arg)) };
    }
    if !p.is_file() {
        return Err(format!("{arg}: no such file"));
    }
    let name = p.to_string_lossy().to_string();
    if !is_entry_name(&name) {
        return Ok(p); // a tsconfig file
    }
    let base = nearest_config(&p);
    // The generated tsconfig lives in the cache, so the automatic `node_modules/@types` lookup (relative to the tsconfig's directory)
    // would not see the project's: name them explicitly (unless the project's tsconfig sets typeRoots itself).
    let from = base.as_ref().and_then(|b| b.parent()).or(p.parent()).map(|d| d.to_path_buf()).unwrap_or_default();
    let mut roots = vec![];
    let mut types: Vec<String> = vec![];
    let mut d = Some(from.as_path());
    while let Some(dir) = d {
        let t = dir.join("node_modules/@types");
        if t.is_dir() {
            roots.push(json_str(&t.to_string_lossy()));
            // tsc's automatic inclusion: every package under a type root (named explicitly: the lookup is not relative to us)
            let mut names: Vec<String> = std::fs::read_dir(&t).map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| !n.starts_with('.')).collect()).unwrap_or_default();
            names.sort();
            for n in names {
                let q = json_str(&n);
                if !types.contains(&q) {
                    types.push(q);
                }
            }
        }
        d = dir.parent();
    }
    let own_roots = base.as_ref().is_some_and(|b| std::fs::read_to_string(b).unwrap_or_default().contains("\"typeRoots\""));
    let own_types = base.as_ref().is_some_and(|b| std::fs::read_to_string(b).unwrap_or_default().contains("\"types\""));
    // A fresh directory (no package.json, no node_modules) has no `node_modules/@types/node`: the release ships one under
    // <tsn home>/types so that `node:fs`, `process`, `Buffer` & co. type-check with no setup at all. Appended last, so a
    // project's own @types/node (found by the scan above: "node" is then in `types`) always wins; a project with only e.g.
    // @types/jest gets both.
    if want_bundled_node(own_roots, &types)
        && let Some(r) = tsn_home().and_then(|h| bundled_types_root_at(&h))
    {
        roots.push(json_str(&r.to_string_lossy()));
        types.push(json_str("node"));
    }
    let text = generated_config(base.as_deref(), &name, own_roots, own_types, &roots, &types);
    let dir = cache_dir().join("entry");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{}.tsconfig.json", &hash_bytes(text.as_bytes())[..20]));
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        write_atomic(&path, text.as_bytes())?;
    }
    Ok(path)
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, data).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The options part of the fingerprint: tsconfig text (and the base it extends), driver options, TSN_* environment.
fn options_key(o: &Opts, config: &Path, watched: &mut Vec<PathBuf>) -> String {
    let mut h = Fnv::new();
    let mut c = Some(config.to_path_buf());
    // the tsconfig and the chain it extends (only the generated one and its base: deeper `extends` chains are hashed by text too when
    // they name a relative file, best effort)
    let mut n = 0;
    while let Some(p) = c.take()
        && n < 8
    {
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        h.field(p.to_string_lossy().as_bytes()).field(text.as_bytes());
        if let Some(i) = text.find("\"extends\"") {
            let rest = &text[i + 9..];
            if let Some(q1) = rest.find('"') {
                let rest = &rest[q1 + 1..];
                if let Some(q2) = rest.find('"') {
                    let e = &rest[..q2];
                    let ep = if Path::new(e).is_absolute() { PathBuf::from(e) } else { p.parent().unwrap_or(Path::new("/")).join(e) };
                    if ep.is_file() {
                        c = Some(ep);
                    }
                }
            }
        }
        if o.watch { watched.push(p); }
        n += 1;
    }
    for f in &o.cc_flags {
        h.field(f.as_bytes());
    }
    if o.forge {
        h.field(b"backend=forge");
    }
    let mut env: Vec<(String, String)> = std::env::vars().filter(|(k, _)| k.starts_with("TSN_") && !matches!(k.as_str(), "TSN_CACHE_DIR" | "TSN_HOME")).collect();
    env.sort();
    for (k, v) in env {
        h.field(k.as_bytes()).field(v.as_bytes());
    }
    h.hex()
}

// Module resolution and generated outputs rely on higher-priority paths staying absent.
// Source paths are absolute. Explicit Wasm inputs may also be relative. Keep this format in sync with compiler/ts/cache.ts.
fn absent_file(dep: &Path) -> Option<&Path> {
    dep.to_str()?.strip_prefix("!absent:").map(Path::new)
}

// A directory can be probed as a file before looking up its contents.
// Only its kind matters here. Directory contents have separate dependencies.
fn directory_dep(dep: &Path) -> Option<&Path> {
    dep.to_str()?.strip_prefix("!dir:").map(Path::new)
}

// Real paths decide module identity and the base directory for nested imports.
// Include declaration files and suffixed JSON lookups as well as runtime sources.
fn path_sensitive(name: &str) -> bool {
    is_entry_name(name) || name.ends_with(".json") || name.ends_with(".json.node")
}

/// The fingerprint of a program: version + options + the content of every dependency (None if a dependency is gone).
fn fingerprint(version: &str, options: &str, deps: &[PathBuf]) -> Option<String> {
    let mut h = Fnv::new();
    h.field(version.as_bytes()).field(options.as_bytes());
    for d in deps {
        if let Some(path) = absent_file(d) {
            if path.exists() { return None; }
            h.field(d.to_string_lossy().as_bytes());
            continue;
        }
        if let Some(path) = directory_dep(d) {
            if !path.is_dir() { return None; }
            h.field(d.to_string_lossy().as_bytes());
            continue;
        }
        let text = std::fs::read(d).ok()?;
        let name = d.to_string_lossy();
        h.field(name.as_bytes()).field(hash_bytes(&text).as_bytes());
        // Equal bytes can name different modules after a link is retargeted.
        // Match compiler/ts/cache.ts, including symlinks in parent directories.
        if path_sensitive(&name) {
            let target = d.canonicalize().ok()?;
            if target != *d {
                h.field(b"json-realpath").field(target.as_os_str().as_encoded_bytes());
            }
        }
    }
    Some(h.hex())
}

fn read_deps(path: &Path) -> Option<Vec<PathBuf>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut v: Vec<PathBuf> = text.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect();
    v.sort();
    v.dedup();
    Some(v)
}

struct Ctx {
    home: PathBuf,
    config: PathBuf,
    watched_configs: Vec<PathBuf>,
    version: String,
    options: String,
    /// cache/run/<key>.deps: the dependency list of the last successful build of this project with these options
    manifest: PathBuf,
}

fn ctx(o: &Opts) -> Result<Ctx, String> {
    let home = tsn_home().ok_or("cannot find the tsn installation (rt/tsn2.h above the tsn executable); set TSN_HOME")?;
    let config = project_config(&o.project)?;
    let version = version_key(&home);
    Ok(cache_context(o, home, config, version))
}

fn cache_context(o: &Opts, home: PathBuf, config: PathBuf, version: String) -> Ctx {
    let mut watched_configs = Vec::new();
    let options = options_key(o, &config, &mut watched_configs);
    let key = Fnv::new().field(config.to_string_lossy().as_bytes()).field(version.as_bytes()).field(options.as_bytes()).hex();
    let manifest = cache_dir().join("run").join(format!("{key}.deps"));
    Ctx { home, config, watched_configs, version, options, manifest }
}

/// Reuse the exact manifest that validated the executable for watch mode.
/// A concurrent successful build can replace it before a second read.
fn cached(c: &Ctx) -> Option<(PathBuf, Vec<PathBuf>)> {
    let deps = read_deps(&c.manifest)?;
    if deps.is_empty() { return None; }
    let fp = fingerprint(&c.version, &c.options, &deps)?;
    let bin = cache_dir().join("bin").join(&fp);
    bin.is_file().then_some((bin, deps))
}

/// Outcome of a build: the executable (in the cache, or a temp path when the sources changed during the build) and the files to watch.
struct Built {
    exe: PathBuf,
    deps: Vec<PathBuf>,
    cache_hit: bool,
    libs: Vec<String>,
}

struct BuildErr {
    code: i32,
    deps: Vec<PathBuf>,
    outcome: String,
    diags: Vec<String>,
    ice_loc: Option<String>,
}

/// The C compiler the link scripts run (tools/v2-rtpgo-cc.sh, tools/forge/forge-cc.sh): `TSN_FORGE_CC` for the Forge backend (a
/// cross compiler for a `TSN_FORGE_TRIPLE` build), `CC` for the C backend on macOS, `gcc` on Linux.
fn c_compiler(forge: bool) -> String {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    if forge {
        if let Some(cc) = env("TSN_FORGE_CC") {
            return cc;
        }
        return if cfg!(target_os = "macos") { "cc".into() } else { "gcc".into() };
    }
    if cfg!(target_os = "macos") { env("CC").unwrap_or_else(|| "clang".into()) } else { "gcc".into() }
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

/// The program `prog` can be run: a path (with a `/`) as given, else the first name match in $PATH.
fn find_prog(prog: &str) -> Option<PathBuf> {
    if prog.contains('/') {
        let p = PathBuf::from(prog);
        return (p.is_file() && is_executable(&p)).then_some(p);
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).map(|d| d.join(prog)).find(|p| p.is_file() && is_executable(p))
}

/// Whether the compiler runs at all (`<cc> --version`): a missing or broken toolchain is an environment problem, told apart from a
/// C compiler that rejects the generated code (which would be a tsn bug).
fn compiler_runs(cc: &str) -> bool {
    Command::new(cc).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// Whether a library the program's link set names is shipped with this installation but missing from it (a partial install).
/// `tsn2-link: icu` / `icuseg` is `icu/`, `net` / `sqlite` is `net/` (tools/v2-libs.sh); a cross build (`TSN_FORGE_TRIPLE`) keeps
/// them under `<triple>/release`.
fn missing_runtime_lib(home: &Path, libs: &[String]) -> Option<(PathBuf, &'static str, &'static str)> {
    // (the crate whose build produces it: `cd icu|net && cargo build --release`)
    let rel = if let Some(t) = std::env::var_os("TSN_FORGE_TRIPLE").filter(|t| !t.is_empty()) { format!("{}/release", t.to_string_lossy()) } else { "release".into() };
    let sets: [(&[&str], &str, &str); 2] = [
        (&["icu", "icuseg"], "icu", "Intl's locale-sensitive methods, Intl.Segmenter included"),
        (&["net", "sqlite"], "net", "node:tls, node:sqlite and fetch's transport"),
    ];
    for (names, dir, what) in sets {
        if libs.iter().any(|l| names.contains(&l.as_str())) {
            let crate_dir = home.join(dir).join("target");
            let p = crate_dir.join(&rel).join(format!("libtsn_{dir}.a"));
            if !p.is_file() {
                return Some((p, what, dir));
            }
        }
    }
    None
}

/// `--strip`: strip the executable just written (`strip -x` on macOS, `strip` on Linux). A missing or failing `strip` is a warning,
/// not a failed build: the executable is complete, only larger.
fn strip_exe(out: &str) {
    let Some(strip) = find_prog("strip") else {
        eprintln!("tsn: --strip: no `strip` on PATH (binutils / Apple's command line tools); {out} is not stripped");
        return;
    };
    let mut cmd = Command::new(&strip);
    if cfg!(target_os = "macos") {
        // -x: remove the local symbols only (a full strip of a Mach-O binary removes what the dynamic loader needs)
        cmd.arg("-x");
    }
    match cmd.arg(out).status() {
        Ok(s) if s.success() => {}
        Ok(s) => eprintln!("tsn: --strip: `strip` failed on {out} ({}); the executable is not stripped", s.code().map(|c| format!("exit code {c}")).unwrap_or_else(|| "killed by a signal".into())),
        Err(e) => eprintln!("tsn: --strip: cannot run {strip:?}: {e}; {out} is not stripped"),
    }
}

/// Compile + link. On failure the compiler's / C compiler's messages have already gone to stderr; returns the dependency list
/// (for --watch) when the compiler got as far as loading the program.
fn build(o: &Opts, c: &Ctx) -> Result<Built, BuildErr> {
    let cache = cache_dir();
    let tmp = cache.join("tmp").join(format!("{}-{}", std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    if let Err(e) = std::fs::create_dir_all(&tmp) {
        eprintln!("tsn: {}: {e}", tmp.display());
        return Err(BuildErr { code: 2, deps: vec![], outcome: "other_err".into(), diags: vec![], ice_loc: None });
    }
    let cleanup = |code: i32, deps: Vec<PathBuf>, outcome: String, diags: Vec<String>, ice_loc: Option<String>| {
        let _ = std::fs::remove_dir_all(&tmp);
        Err(BuildErr { code, deps, outcome, diags, ice_loc })
    };
    let started = SystemTime::now();
    let out_c = tmp.join("out.c");
    let depfile = tmp.join("deps");
    let metafile = tmp.join("tmeta");
    // a C compiler the link needs but this machine does not have is an environment problem, not a bug in tsn: say which program
    // is missing before the compile, instead of failing in the link with "a tsn bug: please report it"
    let mut compilers = vec![c_compiler(o.forge)];
    if o.forge && c_compiler(o.forge) != c_compiler(false) {
        compilers.push(c_compiler(false)); // the fallback to the C backend when Forge cannot link
    }
    for cc in &compilers {
        if find_prog(cc).is_none() {
            let how = match cc.as_str() {
                c if Some(c) == std::env::var("TSN_FORGE_CC").ok().as_deref() => " (from TSN_FORGE_CC)",
                c if cfg!(target_os = "macos") && Some(c) == std::env::var("CC").ok().as_deref() => " (from CC)",
                _ => "",
            };
            let hint = if cfg!(target_os = "macos") { "install Apple's command line tools with `xcode-select --install`" } else { "install one with e.g. `sudo apt install build-essential` (Debian/Ubuntu) or the equivalent for your distribution" };
            eprintln!("tsn: no C compiler: `{cc}`{how} is not on PATH. tsn compiles and links the program's C with the system C compiler,");
            eprintln!("     and a prebuilt tsn installation does not ship one: {hint}, then run the command again.");
            return Err(BuildErr { code: 2, deps: vec![], outcome: "cc_err".into(), diags: vec![], ice_loc: None });
        }
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("tsn"));
    let tty_prog = !o.verbose && !o.diag_args.windows(2).any(|w| w[0] == "--format" && w[1] == "json") && std::io::IsTerminal::is_terminal(&std::io::stderr());
    if o.verbose {
        eprintln!("tsn: compiling {}", c.config.display());
    } else if tty_prog {
        eprint!("\r\x1b[K\x1b[2m[tsn] compiling {}...\x1b[0m", o.project);
        let _ = std::io::stderr().flush();
    }
    let mut cmd = Command::new(&exe);
    let header = tmp.join("out.h");
    cmd.env_remove(crate::embed::HEADER).env_remove(crate::embed_rust::SWITCH);
    if o.staticlib {
        cmd.env(crate::embed::HEADER, "1").env_remove("TSN_BACKEND").env_remove("TSN_V2_SPLIT");
        if o.rust_bindings {
            cmd.env(crate::embed_rust::SWITCH, "1");
        }
    }
    let forge_obj = tmp.join("out.o");
    let forge = o.forge;
    // Default and explicit Forge builds share a key. Retry through the C
    // cache so a fallback cannot satisfy a later --backend forge request.
    let fallback = || {
        let _ = std::fs::remove_dir_all(&tmp);
        let opts = Opts { forge: false, forge_explicit: true, ..o.clone() };
        let ctx = cache_context(&opts, c.home.clone(), c.config.clone(), c.version.clone());
        obtain(&opts, &ctx)
    };
    if forge {
        if !cfg!(feature = "forge") {
            eprintln!("tsn: --backend=forge: this tsn was built without the Forge backend (cargo feature `forge`)");
            return cleanup(2, vec![], "other_err".into(), vec![], None);
        }
        // the runtime archive's symbols (tools/forge/build-rt.sh: cached by configuration) tell the lowering which runtime
        // functions it may call and under which name
        let a = Command::new("bash").arg(c.home.join("tools/forge/build-rt.sh")).args(["-DTSN2_CTR=1", "-DTSN2_GETM_PROTO=1"]).output();
        let a = match a {
            Ok(a) if a.status.success() => String::from_utf8_lossy(&a.stdout).trim().to_string(),
            _ if !o.forge_explicit => {
                // (the default backend: the program still builds, with C)
                eprintln!("tsn: the Forge backend is not usable here (tools/forge/build-rt.sh failed); building with the C backend");
                return fallback();
            }
            _ => {
                eprintln!("tsn: --backend=forge: cannot build the runtime archive (tools/forge/build-rt.sh)");
                return cleanup(2, vec![], "other_err".into(), vec![], None);
            }
        };
        cmd.env("TSN_BACKEND", "forge").env("TSN_FORGE_OBJ", &forge_obj).env("TSN_FORGE_RTSYMS", format!("{a}.syms"));
        // (the child compiles the glue while Forge makes its object: src/compile.rs forge_out)
        cmd.env("TSN_FORGE_EARLY", c.home.join("tools/forge/forge-cc.sh")).env("TSN_FORGE_EARLY_FLAGS", o.cc_flags.join("\n"));
    }
    cmd.arg("build")
        .args(&o.diag_args)
        .arg(&c.config)
        .env("TSN_OUT", &out_c)
        .env("TSN_DEPFILE", &depfile)
        .env("TSN_QUIET", "1")
        .env("TSN_TELEMETRY_CHILD", "1")
        .env("TSN_TELEMETRY_META", &metafile);
    let st = match cmd.status() {
        Ok(s) => s,
        Err(e) => {
            if tty_prog { eprint!("\r\x1b[K"); let _ = std::io::stderr().flush(); }
            eprintln!("tsn: cannot run {}: {e}", exe.display());
            return cleanup(2, vec![], "other_err".into(), vec![], None);
        }
    };
    let deps = read_deps(&depfile).unwrap_or_default();
    if !st.success() {
        if tty_prog { eprint!("\r\x1b[K"); let _ = std::io::stderr().flush(); }
        let meta = crate::telemetry::read_child_meta(&metafile);
        let (outcome, diags, ice_loc) = match meta {
            Some(m) => (m.outcome, m.diags, m.ice_loc),
            None => ("other_err".into(), vec![], None),
        };
        return cleanup(st.code().unwrap_or(2).clamp(1, 2), deps, outcome, diags, ice_loc);
    }
    let libs = crate::telemetry::link_sets_from_file(&out_c);
    if o.staticlib {
        if let Err(e) = embed_archive::build(o, c, &out_c, &header, &libs, &deps) {
            eprintln!("tsn: {e}");
            return cleanup(2, deps, "other_err".into(), vec![], None);
        }
        let _ = std::fs::remove_dir_all(&tmp);
        return Ok(Built { exe: PathBuf::from(o.out.as_ref().unwrap()), deps, cache_hit: false, libs });
    }
    // the program needs one of the optional static libraries the release ships (icu/, net/): a partial installation says so with the
    // library's path, instead of a link failure that reads like a compiler bug (tools/v2-libs.sh prints the same advice)
    if let Some((p, what, dir)) = missing_runtime_lib(&c.home, &libs) {
        eprintln!("tsn: {}: missing, and this program needs it ({what}).", p.display());
        eprintln!("     The tsn installation is incomplete: reinstall it with `curl -fsSL https://tsn.build/install.sh | sh` to restore the");
        eprintln!("     shipped libraries, or build them in a source checkout with `tools/remote-build.sh --all` (`cd {dir} && cargo build --release`).");
        return Err(BuildErr { code: 2, deps, outcome: "cc_err".into(), diags: vec![], ice_loc: None });
    }
    let prog = tmp.join("prog");
    // tools/v2-rtpgo-cc.sh compiles the program with the prebuilt profile-optimized runtime unit of its configuration when a
    // profile is shipped for it (rt/prof/, the object cached under ~/.cache/tsn/rtpgo), else as one file with the runtime's headers.
    if o.verbose {
        eprintln!("tsn: linking ({} backend)", if forge { "forge" } else { "C" });
    } else if tty_prog {
        eprint!("\r\x1b[K\x1b[2m[tsn] linking native binary...\x1b[0m");
        let _ = std::io::stderr().flush();
    }
    let st = if forge {
        // the glue unit + Forge's object + the runtime archive (tools/forge/forge-cc.sh)
        Command::new("bash").arg(c.home.join("tools/forge/forge-cc.sh")).arg(&out_c).arg(&forge_obj).arg(&prog).args(&o.cc_flags).status()
    } else {
        Command::new("bash").arg(c.home.join("tools/v2-rtpgo-cc.sh")).arg(&out_c).arg(&prog).args(&o.cc_flags).status()
    };
    if tty_prog {
        eprint!("\r\x1b[K");
        let _ = std::io::stderr().flush();
    }
    match st {
        Ok(s) if s.success() => {}
        Ok(_) if forge && !o.forge_explicit => {
            // the default backend: the program still builds, with C (e.g. no prebuilt runtime archive for its
            // configuration and no python3 to make one)
            eprintln!("tsn: the Forge backend could not link the program (tools/forge/forge-cc.sh); building with the C backend");
            return fallback();
        }
        Ok(_) => {
            // an installed C compiler that cannot even print its version is a broken toolchain, not a tsn bug (a wrapper that
            // exits 1 on everything, a half-installed compiler): say that, and keep "please report it" for generated code it rejects
            let cc = c_compiler(forge);
            if !compiler_runs(&cc) {
                eprintln!("tsn: the C compiler `{cc}` does not work on this machine (`{cc} --version` fails): fix the C toolchain");
                eprintln!("     (e.g. reinstall gcc / build-essential or Apple's command line tools) and run the command again.");
                return cleanup(2, deps, "cc_err".into(), vec![], None);
            }
            eprintln!("tsn: the C compiler failed on the generated code (a tsn bug: please report it with the program); generated C kept at {}", out_c.display());
            return Err(BuildErr { code: 2, deps, outcome: "cc_err".into(), diags: vec![], ice_loc: None });
        }
        Err(e) => {
            eprintln!("tsn: cannot run the C compiler driver (bash {}): {e}", c.home.join("tools").display());
            return cleanup(2, deps, "cc_err".into(), vec![], None);
        }
    }
    store(o, c, &tmp, prog, deps, libs, started)
}

/// Store the fresh executable under the fingerprint, unless a dependency changed while compiling (then the binary may not match the
/// files on disk).
fn store(o: &Opts, c: &Ctx, tmp: &Path, prog: PathBuf, deps: Vec<PathBuf>, libs: Vec<String>, started: SystemTime) -> Result<Built, BuildErr> {
    let cache = cache_dir();
    let changed = deps.iter().any(|d| {
        if let Some(path) = absent_file(d) { return path.exists(); }
        if let Some(path) = directory_dep(d) { return !path.is_dir(); }
        std::fs::metadata(d).and_then(|m| m.modified()).map(|t| t > started).unwrap_or(true)
    });
    if o.cache && !deps.is_empty() && !changed && let Some(fp) = fingerprint(&c.version, &c.options, &deps) {
        let bindir = cache.join("bin");
        let _ = std::fs::create_dir_all(&bindir);
        let bin = bindir.join(&fp);
        if std::fs::rename(&prog, &bin).is_ok() {
            let _ = std::fs::create_dir_all(c.manifest.parent().unwrap());
            let list: String = deps.iter().map(|d| format!("{}\n", d.display())).collect();
            let _ = write_atomic(&c.manifest, list.as_bytes());
            let _ = std::fs::remove_dir_all(tmp);
            prune(&bindir, 64);
            return Ok(Built { exe: bin, deps, cache_hit: false, libs });
        }
    }
    // not cached: keep the temp executable (one per process; removed by the next prune of tmp/)
    Ok(Built { exe: prog, deps, cache_hit: false, libs })
}

/// Keep at most `keep` executables in the cache (least recently used removed; a cache hit touches its file).
fn prune(dir: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut v: Vec<(SystemTime, PathBuf)> = rd.filter_map(|e| e.ok()).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if v.len() <= keep {
        return;
    }
    v.sort();
    for (_, p) in &v[..v.len() - keep] {
        let _ = std::fs::remove_file(p);
    }
    // temp build dirs older than a day (left by killed builds)
    if let Ok(rd) = std::fs::read_dir(dir.parent().unwrap().join("tmp")) {
        for e in rd.filter_map(|e| e.ok()) {
            if e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d > Duration::from_secs(86400)) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

fn touch(p: &Path) {
    if let Ok(f) = std::fs::File::options().append(true).open(p) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// Cached executable or a fresh build.
fn obtain(o: &Opts, c: &Ctx) -> Result<Built, BuildErr> {
    if o.cache
        && let Some((bin, deps)) = cached(c)
    {
        if o.verbose {
            eprintln!("tsn: up to date ({})", bin.display());
        }
        touch(&bin);
        return Ok(Built { exe: bin, deps, cache_hit: true, libs: vec![] });
    }
    build(o, c)
}

/// `tsn run …` / `tsn build … -o …`: returns the process exit code.
pub fn main(args: &[String]) -> i32 {
    let started = std::time::Instant::now();
    if let Err(e) = crate::compile::check_env() {
        eprintln!("{e}");
        return 2;
    }
    let is_run = args[1] == "run";
    let cmd_name = if is_run { "run" } else { "build" };
    if args.len() < 3 || args[2] == "--help" || args[2] == "-h" {
        let flags = if is_run {
            "  --watch     rebuild and rerun when a source file changes\n  --no-cache  always rebuild\n  --release   the C backend, optimized by the C compiler (slower to build, smaller and faster to run)\n  --cc-flag F pass F to the C compiler\n  --backend B c or forge (the default where Forge is available: Forge object code, built with cargo feature `forge`)\n  -v          say what the driver does\n"
        } else {
            "  --no-cache  always rebuild\n  --release   the C backend, optimized by the C compiler (slower to build, smaller and faster to run)\n  --rust-bindings  generate Rust declarations beside the --staticlib C header\n  --strip     strip the executable after linking (needs `strip`; the smallest binaries)\n  --cc-flag F pass F to the C compiler\n  --backend B c or forge (the default where Forge is available: Forge object code, built with cargo feature `forge`)\n  -v          say what the driver does\n"
        };
        println!("{USAGE}\n\n{flags}Cache: $TSN_CACHE_DIR or ~/.cache/tsn (executables by content fingerprint; at most 64 kept)");
        return if args.len() < 3 { 2 } else { 0 };
    }
    let mut o = match parse(&args[2..], is_run) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("tsn: {e}\n{USAGE}");
            return 2;
        }
    };
    // A cached executable would skip the requested frontend check entirely.
    if std::env::var_os(crate::module_graph::CHECK).is_some() {
        o.cache = false;
    }
    let quiet_notice = o.diag_args.windows(2).any(|w| w[0] == "--format" && w[1] == "json");
    let c = match ctx(&o) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("tsn: {e}");
            return 2;
        }
    };
    if !is_run {
        let out = o.out.clone().unwrap();
        return match obtain(&o, &c) {
            // The archive builder has already published all outputs.
            Ok(b) => match if o.staticlib { Ok(0) } else { std::fs::copy(&b.exe, &out) } {
                Ok(_) => {
                    if o.strip {
                        strip_exe(&out);
                    }
                    if o.verbose {
                        eprintln!("tsn: wrote {out}");
                    }
                    crate::telemetry::send(&crate::telemetry::Event {
                        cmd: cmd_name,
                        outcome: "ok",
                        ok: true,
                        ms: started.elapsed().as_millis() as u64,
                        diags: &[],
                        libs: &b.libs,
                        cache_hit: Some(b.cache_hit),
                        ice_loc: None,
                        quiet_notice,
                    });
                    0
                }
                Err(e) => {
                    eprintln!("tsn: {out}: {e}");
                    2
                }
            },
            Err(be) => {
                crate::telemetry::send(&crate::telemetry::Event {
                    cmd: cmd_name,
                    outcome: &be.outcome,
                    ok: false,
                    ms: started.elapsed().as_millis() as u64,
                    diags: &be.diags,
                    libs: &[],
                    cache_hit: Some(false),
                    ice_loc: be.ice_loc.as_deref(),
                    quiet_notice,
                });
                be.code
            }
        };
    }
    if o.watch {
        return watch(&o, c);
    }
    match obtain(&o, &c) {
        Ok(b) => {
            crate::telemetry::send(&crate::telemetry::Event {
                cmd: cmd_name,
                outcome: "ok",
                ok: true,
                ms: started.elapsed().as_millis() as u64,
                diags: &[],
                libs: &b.libs,
                cache_hit: Some(b.cache_hit),
                ice_loc: None,
                quiet_notice,
            });
            use std::os::unix::process::CommandExt as _;
            let e = Command::new(&b.exe).args(&o.prog_args).exec();
            eprintln!("tsn: cannot run {}: {e}", b.exe.display());
            2
        }
        Err(be) => {
            crate::telemetry::send(&crate::telemetry::Event {
                cmd: cmd_name,
                outcome: &be.outcome,
                ok: false,
                ms: started.elapsed().as_millis() as u64,
                diags: &be.diags,
                libs: &[],
                cache_hit: Some(false),
                ice_loc: be.ice_loc.as_deref(),
                quiet_notice,
            });
            be.code
        }
    }
}

unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// A symlink can change identity without a size or mtime change.
fn snapshot(files: &[PathBuf]) -> Vec<Option<(u64, SystemTime, Option<PathBuf>)>> {
    files.iter().map(|f| {
        if let Some(path) = directory_dep(f) {
            return path.is_dir().then_some((0, SystemTime::UNIX_EPOCH, None));
        }
        let path = absent_file(f).unwrap_or(f);
        let m = std::fs::metadata(path).ok()?;
        let target = if path_sensitive(&path.to_string_lossy()) { path.canonicalize().ok() } else { None };
        Some((m.len(), m.modified().ok()?, target))
    }).collect()
}

/// `tsn run --watch`: build and run; when a source file changes, stop the program (SIGTERM, then SIGKILL after 2 s), rebuild, rerun.
fn watch(o: &Opts, mut c: Ctx) -> i32 {
    let tty = std::io::IsTerminal::is_terminal(&std::io::stderr());
    let note = |s: &str| {
        if tty {
            eprintln!("\x1b[2m[tsn] {s}\x1b[0m");
        } else {
            eprintln!("[tsn] {s}");
        }
    };
    loop {
        // the project file itself and the entry are always watched (even when the compiler failed before listing anything)
        let mut files = std::mem::take(&mut c.watched_configs);
        files.push(abs(&o.project));
        let mut child = None;
        match obtain(o, &c) {
            Ok(b) => {
                files.extend(b.deps);
                match Command::new(&b.exe).args(&o.prog_args).spawn() {
                    Ok(ch) => child = Some(ch),
                    Err(e) => note(&format!("cannot run {}: {e}", b.exe.display())),
                }
            }
            Err(be) => {
                files.extend(be.deps);
                note("build failed; waiting for changes");
            }
        }
        files.sort();
        files.dedup();
        let snap = snapshot(&files);
        loop {
            std::thread::sleep(Duration::from_millis(200));
            if let Some(ch) = child.as_mut()
                && let Ok(Some(st)) = ch.try_wait()
            {
                note(&format!("exited with {}; waiting for changes", st.code().map(|c| format!("code {c}")).unwrap_or_else(|| "a signal".into())));
                child = None;
            }
            if snapshot(&files) != snap {
                break;
            }
        }
        // let an editor finish writing (several files saved at once)
        std::thread::sleep(Duration::from_millis(100));
        if let Some(mut ch) = child.take() {
            unsafe {
                kill(ch.id() as i32, 15);
            }
            let t = std::time::Instant::now();
            while t.elapsed() < Duration::from_secs(2) {
                if let Ok(Some(_)) = ch.try_wait() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = ch.kill();
            let _ = ch.wait();
        }
        // The source may be unchanged when compiler options change. Refresh
        // both the generated entry config and the key used by obtain().
        let config = project_config(&o.project).unwrap_or(c.config);
        c = cache_context(o, c.home, config, c.version);
        note("change detected; rebuilding");
        let _ = std::io::stderr().flush();
    }
}

/// Deduplicate the probes at their source (trackingvfs), then keep the
/// smallest set of missing paths. Once a directory is absent, creating a
/// descendant must create that directory first. Its absence is enough to
/// validate all the descendants, including during watch polling.
pub fn write_depfile(extra: &[String], mut probes: Vec<String>, config: &str) {
    let Ok(path) = std::env::var("TSN_DEPFILE") else { return };
    let mut v: Vec<String> = extra.iter().cloned().chain(crate::wasm::external_modules())
        .filter(|n| n.starts_with("!absent:") || n.starts_with("!dir:") || Path::new(n).is_file()).collect();
    probes.sort_unstable(); // an ancestor sorts before all its descendants
    let mut missing = rustc_hash::FxHashSet::default();
    for name in &probes {
        if name == config { continue; }
        let p = Path::new(name);
        if p.ancestors().skip(1).any(|a| missing.contains(a)) { continue; }
        match std::fs::metadata(p) {
            Ok(m) if m.is_file() => v.push(name.clone()),
            Ok(m) if m.is_dir() => v.push(format!("!dir:{name}")),
            Ok(_) => continue,
            Err(_) => {
                missing.insert(p);
                v.push(format!("!absent:{name}"));
            }
        }
    }
    v.sort_unstable();
    v.dedup();
    // A partial manifest cannot be used to validate an executable.
    if v.iter().any(|n| n.contains(['\n', '\r'])) { return; }
    let text: String = v.iter().map(|n| format!("{n}\n")).collect();
    let _ = write_atomic(Path::new(&path), text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staticlib_routes_to_c_and_requires_an_archive() {
        let words = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let good = words(&["--staticlib", "lib.ts", "-o", "lib.a"]);
        let o = parse(&good, false).unwrap();
        assert!(o.staticlib && !o.rust_bindings && !o.forge && !o.cache);
        let bindings = words(&["--rust-bindings", "--staticlib", "lib.ts", "-o", "lib.a"]);
        assert!(parse(&bindings, false).unwrap().rust_bindings);
        assert!(parse(&words(&["--rust-bindings", "lib.ts"]), true).is_err());
        assert!(parse(&good, true).is_err());
        for args in [
            &["--staticlib", "lib.ts"][..],
            &["--rust-bindings", "lib.ts", "-o", "lib.a"],
            &["--staticlib", "lib.ts", "-o", "lib.ts"],
            &["--staticlib", "--backend", "forge", "lib.ts", "-o", "lib.a"],
            &["--staticlib", "--strip", "lib.ts", "-o", "lib.a"],
        ] {
            assert!(parse(&words(args), false).is_err());
        }
    }

    fn quoted(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| format!("\"{n}\"")).collect()
    }

    #[test]
    fn only_javascript_entries_override_allow_js() {
        for name in ["main.js", "main.cjs", "main.mjs", "main.ts", "main.cts", "main.mts", "main.tsx"] {
            assert!(is_entry_name(name));
            for base in [None, Some(Path::new("/p/tsconfig.json"))] {
                let config = generated_config(base, name, false, false, &[], &[]);
                assert_eq!(config.contains("\"allowJs\": true"), name.ends_with("js"), "{config}");
                assert!(!config.contains("checkJs"), "{config}");
            }
        }
        for name in ["tsconfig.json", "main.jsx", "main.js.map", "main.json", "main.txt"] {
            assert!(!is_entry_name(name), "{name}");
        }
    }

    #[test]
    fn bundled_node_types_used_only_without_the_project_s_own() {
        // a fresh directory: no type roots, nothing to include
        assert!(want_bundled_node(false, &[]));
        // the project's own @types/node (with or without other packages): found by the scan, so "node" is there already
        assert!(!want_bundled_node(false, &quoted(&["node"])));
        assert!(!want_bundled_node(false, &quoted(&["jest", "node"])));
        // @types/jest but no @types/node: both, the bundled one last
        assert!(want_bundled_node(false, &quoted(&["jest"])));
        // the tsconfig decides where types come from itself
        assert!(!want_bundled_node(true, &quoted(&["jest"])));
        assert!(!want_bundled_node(true, &[]));
    }

    #[test]
    fn project_types_node_still_gets_the_bundled_type_root() {
        // `{"types": ["node"]}` with no `typeRoots` and no `node_modules/@types/node`: the bundled root makes the project's own
        // list resolvable (TS2591 said "add 'node' to the types field" to a project that had it), and the list is not overridden
        let bundled = quoted(&["/opt/tsn/types/node_modules/@types"]);
        let t = generated_config(None, "/p/app.ts", false, true, &bundled, &quoted(&["node"]));
        assert!(t.contains(&format!("\"typeRoots\": [{}]", bundled[0])), "{t}");
        assert!(!t.contains("\"types\":"), "the project's own types list must not be written over: {t}");
        // a standalone .ts file is an ES module (moduleDetection: force), so `import.meta` and top-level `await` type-check with no
        // tsconfig.json at all
        assert!(t.contains("\"module\": \"esnext\", \"moduleResolution\": \"bundler\", \"moduleDetection\": \"force\""), "{t}");
        assert!(t.contains("\"allowImportingTsExtensions\": true") && !t.contains("nodenext"), "{t}");
        // a project that sets typeRoots stays in charge: no root of ours is appended
        let t = generated_config(None, "/p/app.ts", true, false, &[], &[]);
        assert!(!t.contains("typeRoots") && !t.contains("\"types\":"), "{t}");
        // extending a project's tsconfig: only the entry and the roots, never its module options
        let base = Path::new("/p/tsconfig.json");
        let t = generated_config(Some(base), "/p/app.ts", false, false, &bundled, &quoted(&["node"]));
        assert!(t.contains(&format!("\"extends\": \"{}\"", base.display())), "{t}");
        assert!(t.contains(&format!("\"typeRoots\": [{}], \"types\": [\"node\"]", bundled[0])) && !t.contains("\"module\""), "{t}");
    }

    #[test]
    fn bundled_types_root_looked_up_in_the_installation() {
        let home = std::env::temp_dir().join(format!("tsn-driver-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&home);
        // before tools/package-release.sh put them there (a source tree: the bundled types are not in git)
        assert_eq!(bundled_types_root_at(&home), None);
        assert_eq!(bundled_types_root_at(&home.join("nope")), None);
        let root = home.join("types/node_modules/@types");
        let dir = root.join("node");
        std::fs::create_dir_all(&dir).unwrap();
        // a directory but not the package tsc would read
        assert_eq!(bundled_types_root_at(&home), None);
        std::fs::write(dir.join("index.d.ts"), "declare var process: { argv: string[] };\n").unwrap();
        // the type root (@types), not the package: a typeRoots entry's children are the packages
        assert_eq!(bundled_types_root_at(&home), Some(root.clone()));
        let _ = std::fs::remove_dir_all(&home);
    }
}
