//! Node's module resolution for v2 (docs/REPORT-v2npm.md): which file implements a module specifier at run time.
//!
//! The checker resolves a specifier to the package's declarations (`.d.ts`), which are only type hints for user code; v2
//! compiles the JavaScript the package publishes, so it needs the file Node itself would load. This module is Node's
//! algorithm (ESM resolver of lib/internal/modules/esm/resolve.js, CommonJS `Module._resolveFilename`):
//! - `exports` (conditions in the object's key order, matched against the active set: ESM `node`, `import`,
//!   `module-sync`, `default`; CommonJS `require` instead of `import`), subpath patterns (`./*`), arrays as fallbacks,
//!   `null` = not exported; `imports` (`#name`) the same way.
//! - Without `exports`: ESM uses `main` with the legacy probing (`main`, `main.js`, `main/index.js` …, then `index.js`)
//!   for the package root and exact paths for subpaths; CommonJS probes `.js`, `.json`, `.node`, directory `index.*` and a
//!   directory's `package.json` `main` for everything. (`module` is never used: Node ignores it.)
//! - Relative and absolute specifiers: exact file for ESM; probed like above for CommonJS.
//! - The result is the real path (symlinks resolved, like Node without --preserve-symlinks): one module instance per file.
//!
//! Pure: the file system is a parameter (`Fs`), the result depends only on (directory, specifier, kind) and the files.
use rustc_hash::FxHashMap;
use std::path::{Component, Path, PathBuf};

/// Which loader asks: an `import` (ESM) or a `require` (CommonJS).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Import,
    /// Static TS imports in a project that permits extension probing. Still
    /// uses import conditions and exact targets for package maps.
    TsImport,
    Require,
}

/// What a resolved file is run as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Esm,
    Cjs,
    Json,
    /// anything else (`.node` addons, `.ts` …): not a JavaScript implementation module
    Other,
}

/// The file system the resolver reads.
pub trait Fs {
    fn is_file(&self, p: &Path) -> bool;
    fn is_dir(&self, p: &Path) -> bool;
    fn read(&self, p: &Path) -> Option<String>;
    /// The real path (symlinks resolved); the path itself when the file system has no links.
    fn real(&self, p: &Path) -> PathBuf;
}

/// The operating system's file system.
pub struct OsFs;

// A compiler child builds one program. Report the exact Node lookups to
// its dependency collector, including missing targets and package manifests.
// Keep the resolver independent of the checker and usable in isolation.
type Observer = Box<dyn Fn(&str) + Send + Sync>;
static LOOKUPS: std::sync::OnceLock<Observer> = std::sync::OnceLock::new();

pub fn observe_lookups(observe: impl Fn(&str) + Send + Sync + 'static) {
    assert!(LOOKUPS.set(Box::new(observe)).is_ok());
}

fn probe(p: &Path) {
    if let Some(observe) = LOOKUPS.get()
        && let Some(path) = p.to_str()
    {
        observe(path);
    }
}

pub fn disk_file(p: &Path) -> bool {
    probe(p);
    p.is_file()
}

// Shared by the npm resolver and the tsrs host for a single compiler invocation.
type GeneratedJs = FxHashMap<String, (String, Option<Format>)>;
static GENERATED_JS: std::sync::OnceLock<GeneratedJs> = std::sync::OnceLock::new();

pub fn install_js(files: GeneratedJs) -> &'static GeneratedJs {
    assert!(GENERATED_JS.set(files).is_ok());
    GENERATED_JS.get().unwrap()
}

pub fn is_generated_js(name: &str) -> bool {
    GENERATED_JS.get().is_some_and(|files| files.contains_key(name))
}

impl Fs for OsFs {
    fn is_file(&self, p: &Path) -> bool {
        disk_file(p) || p.to_str().is_some_and(is_generated_js)
    }
    fn is_dir(&self, p: &Path) -> bool {
        probe(p);
        p.is_dir()
    }
    fn read(&self, p: &Path) -> Option<String> {
        probe(p);
        std::fs::read_to_string(p).ok()
    }
    fn real(&self, p: &Path) -> PathBuf {
        std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
    }
}

/// Node's error for an unresolvable specifier (the message names the specifier and the importing directory).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub String, pub Option<Box<CjsFailure>>);

/// Unlike an unresolved import, these failures are observable at the point of
/// a CommonJS call. Keep the diagnostic (also used by the TS mirror) separate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CjsFailure {
    pub code: &'static str,
    pub message: String,
    pub path: Option<PathBuf>,
}

impl Error {
    pub fn new(message: String) -> Self {
        Self(message, None)
    }

    fn at_call(self, code: &'static str, message: String, path: Option<PathBuf>) -> Self {
        Self(self.0, Some(Box::new(CjsFailure { code, message, path })))
    }
}

/// Is `spec` relative or absolute (`./x`, `../x`, `/x`), as opposed to a bare package specifier?
pub fn is_path_spec(spec: &str) -> bool {
    spec.starts_with("./") || spec.starts_with("../") || spec.starts_with('/') || spec == "." || spec == ".."
}

pub fn is_package_subpath(spec: &str) -> bool {
    spec.contains('/') && !is_path_spec(spec) && !spec.starts_with('#') && split_package(spec).is_some_and(|(_, sub)| sub != ".")
}

/// Resolve `spec` imported or required from a module in directory `dir`. Built-in modules are not handled here.
pub fn resolve(fs: &dyn Fs, dir: &Path, spec: &str, kind: Kind) -> Result<PathBuf, Error> {
    let not_found = || Error::new(format!("Cannot find module '{spec}' imported from {}", dir.display()));
    let found = if is_path_spec(spec) {
        let p = normalize(&dir.join(spec));
        match kind {
            Kind::Import | Kind::TsImport => {
                if spec.ends_with('/') || fs.is_dir(&p) {
                    return Err(Error::new(format!("Directory import '{}' is not supported resolving ES modules imported from {}", p.display(), dir.display())));
                }
                fs.is_file(&p).then_some(p)
            }
            Kind::Require => cjs_file_or_dir(fs, &p),
        }
    } else if kind == Kind::Require && spec.starts_with('.') {
        cjs_dot_file(fs, dir, spec)
    } else if spec.starts_with('#') {
        package_imports(fs, dir, spec, if kind == Kind::TsImport { Kind::Import } else { kind })?
    } else {
        package_resolve(fs, dir, spec, kind)?
    };
    found.map(|p| fs.real(&p)).ok_or_else(not_found)
}

/// A bare name starting with a dot is not an ESM package name. CommonJS
/// probes the file or directory under each node_modules, skipping exports.
fn cjs_dot_file(fs: &dyn Fs, dir: &Path, spec: &str) -> Option<PathBuf> {
    // Module._resolveLookupPaths treats any leading ".." as caller-relative.
    if spec.starts_with("..") {
        return cjs_file_or_dir(fs, &normalize(&dir.join(spec)));
    }
    for base in dir.ancestors() {
        if base.file_name().is_some_and(|n| n == "node_modules") {
            continue;
        }
        if let Some(path) = cjs_file_or_dir(fs, &normalize(&base.join("node_modules").join(spec))) {
            return Some(path);
        }
    }
    None
}

/// For a bare ESM specifier whose package is installed nowhere up the importer's directories (no
/// `node_modules/<name>`, and not the importer's own package): the package name, which Node's ERR_MODULE_NOT_FOUND names
/// ("Cannot find package '<name>' imported from <importer>"). An optional dependency that is not installed, loaded with
/// `import()` only when needed.
pub fn esm_missing_package(fs: &dyn Fs, dir: &Path, spec: &str) -> Option<String> {
    if is_path_spec(spec) || spec.starts_with('#') {
        return None;
    }
    let (name, _) = split_package(spec)?;
    if nearest_package(fs, dir).is_some_and(|(_, pj)| pj.get("name").and_then(|n| n.as_str()) == Some(name)) {
        return None;
    }
    let mut d = Some(dir);
    while let Some(x) = d {
        if fs.is_dir(&x.join("node_modules").join(name)) {
            return None;
        }
        d = x.parent();
    }
    Some(name.to_string())
}

/// For an ESM specifier that does not resolve because the file it names does not exist (a relative / absolute path, or a
/// subpath of a package without `exports`): that path, which Node's ERR_MODULE_NOT_FOUND names ("Cannot find module
/// '<path>' imported from <importer>"). None for every other failure (their messages are not modelled).
pub fn esm_missing_file(fs: &dyn Fs, dir: &Path, spec: &str) -> Option<PathBuf> {
    let missing = |p: PathBuf| (!fs.is_file(&p) && !fs.is_dir(&p)).then_some(p);
    if is_path_spec(spec) {
        return if spec.ends_with('/') { None } else { missing(normalize(&dir.join(spec))) };
    }
    if spec.starts_with('#') {
        return None;
    }
    let (name, sub) = split_package(spec)?;
    if let Some((_, pj)) = nearest_package(fs, dir)
        && pj.get("name").and_then(|n| n.as_str()) == Some(name)
        && pj.exports().is_some()
    {
        return None;
    }
    let mut d = Some(dir);
    while let Some(x) = d {
        d = x.parent();
        if x.file_name().is_some_and(|n| n == "node_modules") {
            continue;
        }
        let root = x.join("node_modules").join(name);
        if !fs.is_dir(&root) {
            continue;
        }
        let pj = fs.read(&root.join("package.json")).and_then(|t| json::parse(&t));
        if pj.as_ref().is_some_and(|p| p.exports().is_some()) || sub == "." {
            return None;
        }
        return missing(normalize(&root.join(&sub)));
    }
    None
}

/// `require(spec)` from directory `dir` fails because nothing is there: a relative / absolute path naming no file or
/// directory module, a package that no node_modules directory has, or a missing subpath of a package without
/// `exports` — Node's MODULE_NOT_FOUND ("Cannot find module '<spec>'"). False for every other failure.
pub fn cjs_missing(fs: &dyn Fs, dir: &Path, spec: &str) -> bool {
    if is_path_spec(spec) {
        return cjs_file_or_dir(fs, &normalize(&dir.join(spec))).is_none();
    }
    if spec.starts_with('.') {
        return cjs_dot_file(fs, dir, spec).is_none();
    }
    if spec.starts_with('#') {
        return false;
    }
    let Some((name, sub)) = split_package(spec) else { return false };
    if let Some((_, pj)) = nearest_package(fs, dir)
        && pj.get("name").and_then(|n| n.as_str()) == Some(name)
        && pj.exports().is_some()
    {
        return false;
    }
    let mut d = Some(dir);
    while let Some(x) = d {
        d = x.parent();
        if x.file_name().is_some_and(|n| n == "node_modules") {
            continue;
        }
        let root = x.join("node_modules").join(name);
        if !fs.is_dir(&root) {
            continue;
        }
        let pj = fs.read(&root.join("package.json")).and_then(|t| json::parse(&t));
        if pj.as_ref().is_some_and(|p| p.exports().is_some()) || sub == "." {
            return false;
        }
        return cjs_file_or_dir(fs, &normalize(&root.join(&sub))).is_none();
    }
    true
}

/// How Node runs the file at `p` (`.mjs`/`.cjs` by extension, `.js` by the nearest package.json's `type`; a `.js` file
/// under no `"type"` that has ES module syntax runs as ESM — Node's syntax detection, `has_esm_syntax`).
pub fn format(fs: &dyn Fs, p: &Path, has_esm_syntax: impl FnOnce() -> bool) -> Format {
    // A virtual .js sits beside its TS input, even if the project's actual
    // outDir has a different package type. Use the emitter's module format.
    if let Some(name) = p.to_str().filter(|n| n.ends_with(".js"))
        && let Some((_, Some(format))) = GENERATED_JS.get().and_then(|js| js.get(name))
    {
        return *format;
    }
    match p.extension().and_then(|e| e.to_str()) {
        Some("mjs") => Format::Esm,
        Some("cjs") => Format::Cjs,
        Some("json") => Format::Json,
        Some("js") => match nearest_package_type(fs, p.parent().unwrap_or(Path::new("/"))).as_deref() {
            Some("module") => Format::Esm,
            Some("commonjs") => Format::Cjs,
            _ if has_esm_syntax() => Format::Esm,
            _ => Format::Cjs,
        },
        _ => Format::Other,
    }
}

fn nearest_package_type(fs: &dyn Fs, dir: &Path) -> Option<String> {
    let mut d = Some(dir);
    while let Some(x) = d {
        let pj = x.join("package.json");
        if let Some(text) = fs.read(&pj) {
            let v = json::parse(&text)?;
            return v.get("type").and_then(|t| t.as_str()).map(str::to_string);
        }
        d = x.parent();
    }
    None
}

/// `a/./b/../c` → `a/c` (lexically, like path.resolve).
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn conditions(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Import | Kind::TsImport => &["node", "import", "module-sync", "node-addons", "default"],
        Kind::Require => &["node", "require", "module-sync", "node-addons", "default"],
    }
}

/// `name` or `@scope/name` and the subpath after it (`"."` or `"./x"`).
fn split_package(spec: &str) -> Option<(&str, String)> {
    let end = if spec.starts_with('@') {
        let slash = spec.find('/')?;
        spec[slash + 1..].find('/').map(|i| slash + 1 + i).unwrap_or(spec.len())
    } else {
        spec.find('/').unwrap_or(spec.len())
    };
    let name = &spec[..end];
    if name.is_empty() || name.starts_with('.') || name.contains('\\') || name.contains('%') {
        return None;
    }
    Some((name, format!(".{}", &spec[end..])))
}

fn package_resolve(fs: &dyn Fs, dir: &Path, spec: &str, kind: Kind) -> Result<Option<PathBuf>, Error> {
    let Some((name, sub)) = split_package(spec) else {
        return Err(Error::new(format!("Invalid module specifier '{spec}' imported from {}", dir.display())));
    };
    // self-reference: the nearest package.json names this package and has `exports`
    if let Some((root, pj)) = nearest_package(fs, dir)
        && pj.get("name").and_then(|n| n.as_str()) == Some(name)
        && let Some(ex) = pj.exports()
    {
        return package_exports(fs, &root, &sub, ex, kind);
    }
    let mut d = Some(dir);
    while let Some(x) = d {
        if x.file_name().is_some_and(|n| n == "node_modules") {
            d = x.parent();
            continue;
        }
        let root = x.join("node_modules").join(name);
        d = x.parent();
        if !fs.is_dir(&root) {
            continue;
        }
        let pj = fs.read(&root.join("package.json")).and_then(|t| json::parse(&t));
        if let Some(ex) = pj.as_ref().and_then(|p| p.exports()) {
            return package_exports(fs, &root, &sub, ex, kind);
        }
        let main = pj.as_ref().and_then(|p| p.get("main")).and_then(|m| m.as_str());
        return Ok(match (kind, sub.as_str()) {
            (Kind::Import | Kind::TsImport, ".") => legacy_main(fs, &root, main),
            (Kind::Import | Kind::TsImport, _) => {
                let p = normalize(&root.join(&sub));
                // Declaration files can stand beside either a JS file or a
                // directory entry. Probe the runtime files only after ruling
                // out exports, preserving the original diagnostic on a miss.
                if kind == Kind::TsImport {
                    // normalize() removed the slash. In the original import it
                    // excludes both an exact file and siblings like feature.js.
                    let found = if sub.ends_with('/') { cjs_dir(fs, &p) } else { cjs_file_or_dir(fs, &p) };
                    if found.is_some() || !fs.is_dir(&p) {
                        return Ok(found);
                    }
                }
                if fs.is_dir(&p) {
                    return Err(Error::new(format!("Directory import '{}' is not supported resolving ES modules imported from {}", p.display(), dir.display())));
                }
                fs.is_file(&p).then_some(p)
            }
            (Kind::Require, ".") => main.and_then(|m| cjs_file_or_dir(fs, &normalize(&root.join(m)))).or_else(|| cjs_index(fs, &root)),
            (Kind::Require, _) => cjs_file_or_dir(fs, &normalize(&root.join(&sub))),
        });
    }
    Ok(None)
}

fn nearest_package(fs: &dyn Fs, dir: &Path) -> Option<(PathBuf, json::Value)> {
    let mut d = Some(dir);
    while let Some(x) = d {
        if let Some(t) = fs.read(&x.join("package.json")) {
            return json::parse(&t).map(|v| (x.to_path_buf(), v));
        }
        d = x.parent();
    }
    None
}

/// ESM's legacyMainResolve.
fn legacy_main(fs: &dyn Fs, root: &Path, main: Option<&str>) -> Option<PathBuf> {
    if let Some(m) = main {
        for suf in ["", ".js", ".json", ".node", "/index.js", "/index.json", "/index.node"] {
            let p = normalize(&root.join(format!("{m}{suf}")));
            if fs.is_file(&p) {
                return Some(p);
            }
        }
    }
    ["index.js", "index.json", "index.node"].iter().map(|f| root.join(f)).find(|p| fs.is_file(p))
}

/// CommonJS: the file itself, with `.js`/`.json`/`.node` appended, or the directory (package.json `main`, `index.*`).
fn cjs_file_or_dir(fs: &dyn Fs, p: &Path) -> Option<PathBuf> {
    if fs.is_file(p) {
        return Some(p.to_path_buf());
    }
    for ext in [".js", ".json", ".node"] {
        let q = PathBuf::from(format!("{}{ext}", p.display()));
        if fs.is_file(&q) {
            return Some(q);
        }
    }
    cjs_dir(fs, p)
}

fn cjs_dir(fs: &dyn Fs, p: &Path) -> Option<PathBuf> {
    if !fs.is_dir(p) {
        return None;
    }
    let main = fs.read(&p.join("package.json")).and_then(|t| json::parse(&t)).and_then(|v| v.get("main").and_then(|m| m.as_str()).map(str::to_string));
    if let Some(m) = main {
        let q = normalize(&p.join(&m));
        if let Some(r) = cjs_file_or_dir_no_main(fs, &q) {
            return Some(r);
        }
    }
    cjs_index(fs, p)
}

fn cjs_file_or_dir_no_main(fs: &dyn Fs, p: &Path) -> Option<PathBuf> {
    if fs.is_file(p) {
        return Some(p.to_path_buf());
    }
    for ext in [".js", ".json", ".node"] {
        let q = PathBuf::from(format!("{}{ext}", p.display()));
        if fs.is_file(&q) {
            return Some(q);
        }
    }
    cjs_index(fs, p)
}

fn cjs_index(fs: &dyn Fs, dir: &Path) -> Option<PathBuf> {
    ["index.js", "index.json", "index.node"].iter().map(|f| dir.join(f)).find(|p| fs.is_file(p))
}

fn package_exports(fs: &dyn Fs, root: &Path, sub: &str, ex: &json::Value, kind: Kind) -> Result<Option<PathBuf>, Error> {
    let diagnostic = || format!("Package subpath '{sub}' is not defined by \"exports\" in {}/package.json", root.display());
    let not_exported = || {
        let message = if sub == "." { format!("No \"exports\" main defined in {}/package.json", root.display()) } else { diagnostic() };
        Error::new(diagnostic()).at_call("ERR_PACKAGE_PATH_NOT_EXPORTED", message, None)
    };
    // A package can map subpaths or specify conditions for ".". It cannot mix the two.
    let target = match ex {
        json::Value::Obj(kv) if kv.iter().any(|(k, _)| k.starts_with('.')) => {
            if kv.iter().any(|(k, _)| !k.starts_with('.')) {
                return Err(invalid_config(root, r#""exports" cannot contain some keys starting with '.' and some not. The exports object must either be an object of package subpath keys or an object of main entry condition name keys only."#));
            }
            match_map(ex, sub)
        }
        _ if sub == "." => Some((ex, None)),
        _ => None,
    };
    let Some((t, star)) = target else { return Err(not_exported()) };
    // Selection precedes the filesystem check. An exported but missing file
    // must not be reported as a private subpath or select another condition.
    match select_target(fs, root, t, star.as_deref(), kind, Some(sub))? {
        Target::Selected(path) if fs.is_file(&path) => Ok(Some(path)),
        Target::Selected(path) => Err(Error::new(diagnostic()).at_call(
            "MODULE_NOT_FOUND", format!("Cannot find module '{}'", path.display()), Some(root.to_path_buf()),
        )),
        Target::Blocked | Target::Unmatched => Err(not_exported()),
    }
}

fn invalid_config(root: &Path, reason: &str) -> Error {
    let message = format!("Invalid package config {}/package.json. {reason}", root.display());
    Error::new(message.clone()).at_call("ERR_INVALID_PACKAGE_CONFIG", message, None)
}

fn package_imports(fs: &dyn Fs, dir: &Path, spec: &str, kind: Kind) -> Result<Option<PathBuf>, Error> {
    let Some((root, pj)) = nearest_package(fs, dir) else {
        return Err(Error::new(format!("Package import specifier \"{spec}\" is not defined imported from {}", dir.display())));
    };
    let Some(m) = pj.get("imports") else {
        return Err(Error::new(format!("Package import specifier \"{spec}\" is not defined in package {}/package.json", root.display())));
    };
    let Some((t, star)) = match_map(m, spec) else {
        return Err(Error::new(format!("Package import specifier \"{spec}\" is not defined in package {}/package.json", root.display())));
    };
    // an `imports` target may be a bare package specifier
    match select_target(fs, &root, t, star.as_deref(), kind, None)? {
        Target::Selected(path) if fs.is_file(&path) => Ok(Some(path)),
        _ => Err(Error::new(format!("Package import specifier \"{spec}\" is not defined in package {}/package.json", root.display()))),
    }
}

/// The entry of an `exports` / `imports` map matching `key`: exact key, else the best pattern (`./x/*` — the longest
/// prefix before `*`, Node's PATTERN_KEY_COMPARE), with what `*` matched.
fn match_map<'a>(m: &'a json::Value, key: &str) -> Option<(&'a json::Value, Option<String>)> {
    let json::Value::Obj(kv) = m else { return None };
    if let Some((_, v)) = kv.iter().find(|(k, _)| k == key && !k.contains('*')) {
        return Some((v, None));
    }
    let mut best: Option<(&str, &json::Value, String)> = None;
    for (k, v) in kv {
        let Some(star) = k.find('*') else { continue };
        if k[star + 1..].contains('*') {
            continue;
        }
        let (pre, post) = (&k[..star], &k[star + 1..]);
        if key.len() >= k.len() && key.starts_with(pre) && key != pre && key.ends_with(post) {
            let better = match best {
                None => true,
                Some((bk, _, _)) => pattern_key_compare(bk, k) == std::cmp::Ordering::Greater,
            };
            if better {
                best = Some((k, v, key[pre.len()..key.len() - post.len()].to_string()));
            }
        }
    }
    best.map(|(_, v, s)| (v, Some(s)))
}

/// Node's PATTERN_KEY_COMPARE: Less when `a` sorts before (is more specific than) `b`.
fn pattern_key_compare(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    let (ai, bi) = (a.find('*').unwrap_or(a.len()), b.find('*').unwrap_or(b.len()));
    let (ab, bb) = (ai + 1, bi + 1);
    if ab > bb {
        return Less;
    }
    if bb > ab {
        return Greater;
    }
    if ai == a.len() {
        return Greater;
    }
    if bi == b.len() {
        return Less;
    }
    if a.len() > b.len() {
        return Less;
    }
    if b.len() > a.len() {
        return Greater;
    }
    Equal
}

// A condition with no match lets the next key try. A null target stops condition
// lookup. Arrays alone may try another target after null. Select a path before
// checking the filesystem, so an absent file cannot redirect to a later branch.
enum Target {
    Unmatched,
    Blocked,
    Selected(PathBuf),
}

fn select_target(fs: &dyn Fs, root: &Path, t: &json::Value, star: Option<&str>, kind: Kind, export: Option<&str>) -> Result<Target, Error> {
    let invalid = |diagnostic, value: &str| {
        let error = Error::new(diagnostic);
        let Some(sub) = export else { return error };
        let suffix = if value.starts_with("./") { "" } else { "; targets must start with \"./\"" };
        let config = root.join("package.json");
        let message = if sub == "." {
            format!("Invalid \"exports\" main target \"{value}\" defined in the package config {}{suffix}", config.display())
        } else {
            format!("Invalid \"exports\" target \"{value}\" defined for '{sub}' in the package config {}{suffix}", config.display())
        };
        error.at_call("ERR_INVALID_PACKAGE_TARGET", message, None)
    };
    use Target::*;
    match t {
        json::Value::Str(s) => {
            let s = match star {
                Some(m) => s.replace('*', m),
                None => s.clone(),
            };
            if !s.starts_with("./") {
                if export.is_none() && !s.starts_with("../") && !s.starts_with('/') {
                    // `imports` mapping to a package: resolved from the package root
                    return Ok(package_resolve(fs, root, &s, kind)?.map_or(Blocked, Selected));
                }
                return Err(invalid(format!("Invalid \"exports\" target \"{s}\" in {}/package.json", root.display()), &s));
            }
            let p = normalize(&root.join(&s));
            if !p.starts_with(root) {
                return Err(invalid(format!("Invalid \"exports\" target \"{s}\" in {}/package.json", root.display()), &s));
            }
            Ok(Selected(p))
        }
        json::Value::Arr(xs) => {
            let mut last = Ok(if xs.is_empty() { Blocked } else { Unmatched });
            for x in xs {
                match select_target(fs, root, x, star, kind, export) {
                    Ok(Unmatched) => continue,
                    Ok(path @ Selected(_)) => return Ok(path),
                    other => last = other,
                }
            }
            last
        }
        json::Value::Obj(kv) => {
            if kv.iter().any(|(k, _)| k.parse::<u32>().is_ok_and(|n| n != u32::MAX && n.to_string() == *k)) {
                return Err(invalid_config(root, r#""exports" cannot contain numeric property keys."#));
            }
            let conds = conditions(kind);
            for (k, v) in kv {
                if conds.contains(&k.as_str()) {
                    let result = select_target(fs, root, v, star, kind, export)?;
                    if !matches!(result, Unmatched) {
                        return Ok(result);
                    }
                }
            }
            Ok(Unmatched)
        }
        json::Value::Null => Ok(Blocked),
        json::Value::Bool(b) => Err(invalid(format!("Invalid package target in {}/package.json", root.display()), &b.to_string())),
        json::Value::Num(n) => Err(invalid(format!("Invalid package target in {}/package.json", root.display()), &n.to_string())),
    }
}

/// A resolver with a cache keyed by (directory, specifier, kind).
pub struct Cached<'f> {
    pub fs: &'f dyn Fs,
    memo: FxHashMap<(PathBuf, String, Kind), Result<PathBuf, Error>>,
}

impl<'f> Cached<'f> {
    pub fn new(fs: &'f dyn Fs) -> Self {
        Cached { fs, memo: FxHashMap::default() }
    }
    pub fn resolve(&mut self, dir: &Path, spec: &str, kind: Kind) -> Result<PathBuf, Error> {
        let key = (dir.to_path_buf(), spec.to_string(), kind);
        if let Some(r) = self.memo.get(&key) {
            return r.clone();
        }
        let r = resolve(self.fs, dir, spec, kind);
        self.memo.insert(key, r.clone());
        r
    }
}

/// A minimal JSON reader for package.json (object key order preserved: `exports` conditions are ordered).
pub mod json {
    #[derive(Clone, Debug, PartialEq)]
    pub enum Value {
        Null,
        Bool(bool),
        Num(f64),
        Str(String),
        Arr(Vec<Value>),
        Obj(Vec<(String, Value)>),
    }

    impl Value {
        // A null exports field uses legacy package lookup. A null target
        // inside an exports map has the opposite effect: it blocks access.
        pub fn exports(&self) -> Option<&Value> {
            self.get("exports").filter(|v| !matches!(v, Value::Null))
        }
        pub fn get(&self, k: &str) -> Option<&Value> {
            match self {
                Value::Obj(kv) => kv.iter().rev().find(|(x, _)| x == k).map(|(_, v)| v),
                _ => None,
            }
        }
        pub fn as_str(&self) -> Option<&str> {
            match self {
                Value::Str(s) => Some(s),
                _ => None,
            }
        }
    }

    pub fn parse(s: &str) -> Option<Value> {
        let b = s.trim_start_matches('\u{feff}').as_bytes();
        let mut i = 0;
        let v = value(b, &mut i)?;
        ws(b, &mut i);
        (i == b.len()).then_some(v)
    }

    fn ws(b: &[u8], i: &mut usize) {
        while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\n' | b'\r') {
            *i += 1;
        }
    }

    fn value(b: &[u8], i: &mut usize) -> Option<Value> {
        ws(b, i);
        match *b.get(*i)? {
            b'{' => {
                *i += 1;
                let mut kv = Vec::new();
                ws(b, i);
                if b.get(*i) == Some(&b'}') {
                    *i += 1;
                    return Some(Value::Obj(kv));
                }
                loop {
                    ws(b, i);
                    let Value::Str(k) = string(b, i)? else { return None };
                    ws(b, i);
                    if b.get(*i) != Some(&b':') {
                        return None;
                    }
                    *i += 1;
                    let v = value(b, i)?;
                    kv.push((k, v));
                    ws(b, i);
                    match b.get(*i)? {
                        b',' => *i += 1,
                        b'}' => {
                            *i += 1;
                            return Some(Value::Obj(kv));
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                *i += 1;
                let mut xs = Vec::new();
                ws(b, i);
                if b.get(*i) == Some(&b']') {
                    *i += 1;
                    return Some(Value::Arr(xs));
                }
                loop {
                    xs.push(value(b, i)?);
                    ws(b, i);
                    match b.get(*i)? {
                        b',' => *i += 1,
                        b']' => {
                            *i += 1;
                            return Some(Value::Arr(xs));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => string(b, i),
            b't' if b[*i..].starts_with(b"true") => {
                *i += 4;
                Some(Value::Bool(true))
            }
            b'f' if b[*i..].starts_with(b"false") => {
                *i += 5;
                Some(Value::Bool(false))
            }
            b'n' if b[*i..].starts_with(b"null") => {
                *i += 4;
                Some(Value::Null)
            }
            _ => {
                let st = *i;
                while *i < b.len() && matches!(b[*i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    *i += 1;
                }
                std::str::from_utf8(&b[st..*i]).ok()?.parse().ok().map(Value::Num)
            }
        }
    }

    fn string(b: &[u8], i: &mut usize) -> Option<Value> {
        if b.get(*i) != Some(&b'"') {
            return None;
        }
        *i += 1;
        let mut out: Vec<u16> = Vec::new();
        let mut raw: Vec<u8> = Vec::new();
        let flush = |raw: &mut Vec<u8>, out: &mut Vec<u16>| {
            if !raw.is_empty() {
                out.extend(String::from_utf8_lossy(raw).encode_utf16());
                raw.clear();
            }
        };
        loop {
            let c = *b.get(*i)?;
            *i += 1;
            match c {
                b'"' => {
                    flush(&mut raw, &mut out);
                    return Some(Value::Str(String::from_utf16_lossy(&out)));
                }
                b'\\' => {
                    flush(&mut raw, &mut out);
                    let e = *b.get(*i)?;
                    *i += 1;
                    match e {
                        b'n' => out.push(10),
                        b't' => out.push(9),
                        b'r' => out.push(13),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let h = std::str::from_utf8(b.get(*i..*i + 4)?).ok()?;
                            out.push(u16::from_str_radix(h, 16).ok()?);
                            *i += 4;
                        }
                        c => out.push(c as u16),
                    }
                }
                c => raw.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct Mem(BTreeMap<PathBuf, String>);
    impl Mem {
        fn new(files: &[(&str, &str)]) -> Mem {
            Mem(files.iter().map(|(p, t)| (PathBuf::from(p), t.to_string())).collect())
        }
    }
    impl Fs for Mem {
        fn is_file(&self, p: &Path) -> bool {
            self.0.contains_key(p)
        }
        fn is_dir(&self, p: &Path) -> bool {
            self.0.keys().any(|k| k.starts_with(p) && k != p)
        }
        fn read(&self, p: &Path) -> Option<String> {
            self.0.get(p).cloned()
        }
        fn real(&self, p: &Path) -> PathBuf {
            p.to_path_buf()
        }
    }

    fn r(fs: &Mem, dir: &str, spec: &str, kind: Kind) -> Result<String, Error> {
        resolve(fs, Path::new(dir), spec, kind).map(|p| p.display().to_string())
    }

    #[test]
    fn exports_conditions_in_key_order() {
        let fs = Mem::new(&[
            ("/p/node_modules/u/package.json", r#"{"exports":{".":{"types":"./i.d.ts","node":{"import":"./esm/i.js","require":"./cjs/i.js"},"default":"./b.js"}}}"#),
            ("/p/node_modules/u/esm/i.js", ""),
            ("/p/node_modules/u/cjs/i.js", ""),
            ("/p/node_modules/u/b.js", ""),
            ("/p/node_modules/u/i.d.ts", ""),
        ]);
        assert_eq!(r(&fs, "/p/src", "u", Kind::Import).unwrap(), "/p/node_modules/u/esm/i.js");
        assert_eq!(r(&fs, "/p/src", "u", Kind::Require).unwrap(), "/p/node_modules/u/cjs/i.js");
        // `default` before `import`: default wins (key order, not condition priority)
        let fs = Mem::new(&[("/n/node_modules/d/package.json", r#"{"exports":{"default":"./d.js","import":"./i.js"}}"#), ("/n/node_modules/d/d.js", ""), ("/n/node_modules/d/i.js", "")]);
        assert_eq!(r(&fs, "/n", "d", Kind::Import).unwrap(), "/n/node_modules/d/d.js");
    }

    #[test]
    fn exports_subpaths_and_patterns() {
        let fs = Mem::new(&[
            ("/n/node_modules/h/package.json", r#"{"exports":{".":"./lib/index.js","./lib/*":"./lib/*","./lib/core":"./lib/core.js","./x/*.js":{"import":"./es/*.mjs"},"./private/*":null,"./package.json":"./package.json"}}"#),
            ("/n/node_modules/h/lib/index.js", ""),
            ("/n/node_modules/h/lib/core.js", ""),
            ("/n/node_modules/h/lib/languages/xml.js", ""),
            ("/n/node_modules/h/es/a.mjs", ""),
            ("/n/node_modules/h/private/s.js", ""),
        ]);
        assert_eq!(r(&fs, "/n", "h", Kind::Import).unwrap(), "/n/node_modules/h/lib/index.js");
        assert_eq!(r(&fs, "/n", "h/lib/core", Kind::Import).unwrap(), "/n/node_modules/h/lib/core.js");
        assert_eq!(r(&fs, "/n", "h/lib/core.js", Kind::Import).unwrap(), "/n/node_modules/h/lib/core.js");
        assert_eq!(r(&fs, "/n", "h/lib/languages/xml.js", Kind::Import).unwrap(), "/n/node_modules/h/lib/languages/xml.js");
        assert_eq!(r(&fs, "/n", "h/x/a.js", Kind::Import).unwrap(), "/n/node_modules/h/es/a.mjs");
        assert!(r(&fs, "/n", "h/private/s.js", Kind::Import).is_err());
        assert!(r(&fs, "/n", "h/nope", Kind::Import).is_err());
    }

    #[test]
    fn exports_string_sugar_and_arrays() {
        let fs = Mem::new(&[("/n/node_modules/s/package.json", r#"{"exports":"./main.js"}"#), ("/n/node_modules/s/main.js", "")]);
        assert_eq!(r(&fs, "/n", "s", Kind::Import).unwrap(), "/n/node_modules/s/main.js");
        assert!(r(&fs, "/n", "s/main.js", Kind::Import).is_err());
        let fs = Mem::new(&[("/n/node_modules/a/package.json", r#"{"exports":{".":[{"worker":"./w.js"},"./m.js"]}}"#), ("/n/node_modules/a/m.js", "")]);
        assert_eq!(r(&fs, "/n", "a", Kind::Import).unwrap(), "/n/node_modules/a/m.js");
    }

    #[test]
    fn commonjs_export_errors_keep_the_selected_target_distinct() {
        let fs = Mem::new(&[
            ("/n/node_modules/p/package.json", r#"{"exports":{
                "./blocked":{"node":null,"default":"./ok.js"},
                "./absent":{"node":"./absent.js","default":"./ok.js"},
                "./bad":"../outside.js","./ok":"./ok.js","./only":{"import":"./ok.js"}
            }}"#),
            ("/n/node_modules/p/ok.js", ""),
            ("/n/node_modules/plain/package.json", r#"{"exports":null}"#),
            ("/n/node_modules/plain/index.js", ""),
        ]);
        let failure = |spec| r(&fs, "/n", spec, Kind::Require).unwrap_err().1.unwrap();
        for spec in ["p", "p/unknown", "p/blocked", "p/only"] {
            assert_eq!(failure(spec).code, "ERR_PACKAGE_PATH_NOT_EXPORTED");
        }
        assert_eq!(failure("p/absent").code, "MODULE_NOT_FOUND");
        assert_eq!(failure("p/bad").code, "ERR_INVALID_PACKAGE_TARGET");
        assert_eq!(r(&fs, "/n", "p/ok", Kind::Require).unwrap(), "/n/node_modules/p/ok.js");
        assert_eq!(r(&fs, "/n", "plain", Kind::Require).unwrap(), "/n/node_modules/plain/index.js");
        assert!(r(&fs, "/n", "uninstalled", Kind::Require).unwrap_err().1.is_none());
    }

    #[test]
    fn exports_stop_at_a_selected_condition() {
        let fs = Mem::new(&[
            ("/n/node_modules/p/package.json", r#"{"exports":{
                "./blocked":{"node":{"default":null},"default":"./ok.js"},
                "./absent":{"node":"./absent.js","default":"./ok.js"},
                "./empty":{"node":[],"default":"./ok.js"},
                "./unmatched":{"node":{"browser":"./browser.js"},"default":"./ok.js"},
                "./array":[null,"./ok.js"],"./missing-first":["./absent.js","./ok.js"]
            }}"#),
            ("/n/node_modules/p/ok.js", ""),
        ]);
        for kind in [Kind::Import, Kind::Require] {
            for name in ["blocked", "absent", "empty", "missing-first"] {
                assert!(r(&fs, "/n", &format!("p/{name}"), kind).is_err());
            }
            for name in ["array", "unmatched"] {
                assert_eq!(r(&fs, "/n", &format!("p/{name}"), kind).unwrap(), "/n/node_modules/p/ok.js");
            }
        }
    }

    #[test]
    fn main_and_legacy() {
        let fs = Mem::new(&[
            ("/n/node_modules/m/package.json", r#"{"main":"lib/m","module":"es/m.js"}"#),
            ("/n/node_modules/m/lib/m.js", ""),
            ("/n/node_modules/m/es/m.js", ""),
            ("/n/node_modules/m/functions/valid.js", ""),
            ("/n/node_modules/m/classes/index.js", ""),
            ("/n/node_modules/i/package.json", r#"{"name":"i"}"#),
            ("/n/node_modules/i/index.js", ""),
        ]);
        assert_eq!(r(&fs, "/n/a/b", "m", Kind::Import).unwrap(), "/n/node_modules/m/lib/m.js");
        assert_eq!(r(&fs, "/n", "m", Kind::Require).unwrap(), "/n/node_modules/m/lib/m.js");
        assert_eq!(r(&fs, "/n", "i", Kind::Import).unwrap(), "/n/node_modules/i/index.js");
        // ESM subpaths are exact; CommonJS probes extensions and directories
        assert!(r(&fs, "/n", "m/functions/valid", Kind::Import).is_err());
        assert_eq!(r(&fs, "/n", "m/functions/valid.js", Kind::Import).unwrap(), "/n/node_modules/m/functions/valid.js");
        assert_eq!(r(&fs, "/n", "m/functions/valid", Kind::Require).unwrap(), "/n/node_modules/m/functions/valid.js");
        assert_eq!(r(&fs, "/n", "m/classes", Kind::Require).unwrap(), "/n/node_modules/m/classes/index.js");
        assert!(r(&fs, "/n", "m/classes", Kind::Import).is_err());
    }

    #[test]
    fn static_ts_subpaths_only_probe_legacy_packages() {
        let fs = Mem::new(&[
            ("/n/node_modules/@s/p/package.json", r#"{"main":"other.js"}"#),
            ("/n/node_modules/@s/p/other.js", ""),
            ("/n/node_modules/@s/p/a.d.ts", ""),
            ("/n/node_modules/@s/p/a.js", ""),
            ("/n/node_modules/@s/p/a/index.js", ""),
            ("/n/node_modules/@s/p/b/index.js", ""),
            ("/n/node_modules/@s/p/c/package.json", r#"{"main":"./impl.cjs"}"#),
            ("/n/node_modules/@s/p/c/impl.cjs", ""),
            ("/n/node_modules/@s/p/types.d.ts", ""),
            ("/n/node_modules/m/package.json", r#"{"exports":{"./public":{"import":"./es.js","require":"./cjs.js"},"./bad":"./private"}}"#),
            ("/n/node_modules/m/es.js", ""),
            ("/n/node_modules/m/cjs.js", ""),
            ("/n/node_modules/m/private.js", ""),
            ("/n/package.json", r##"{"imports":{"#alias":"@s/p/a"}}"##),
            ("/n/local.js", ""),
        ]);
        let mut cached = Cached::new(&fs);
        let mut get = |spec, kind| cached.resolve(Path::new("/n"), spec, kind);
        for (spec, file) in [("@s/p/a", "a.js"), ("@s/p/b", "b/index.js"), ("@s/p/c", "c/impl.cjs")] {
            assert!(get(spec, Kind::Import).is_err());
            assert_eq!(get(spec, Kind::TsImport).unwrap(), Path::new("/n/node_modules/@s/p").join(file));
            assert!(get(spec, Kind::Import).is_err());
        }
        assert_eq!(get("@s/p/a/", Kind::TsImport).unwrap(), Path::new("/n/node_modules/@s/p/a/index.js"));
        assert_eq!(get("@s/p/c/", Kind::TsImport).unwrap(), Path::new("/n/node_modules/@s/p/c/impl.cjs"));
        for spec in ["@s/p/a.js/", "@s/p/other/"] {
            assert!(get(spec, Kind::TsImport).is_err());
        }
        assert_eq!(get("m/public", Kind::TsImport).unwrap(), Path::new("/n/node_modules/m/es.js"));
        for spec in ["@s/p/types", "@s/p/nope", "m/private", "m/bad", "./local", "#alias"] {
            assert_eq!(get(spec, Kind::TsImport).unwrap_err(), get(spec, Kind::Import).unwrap_err());
        }
    }

    #[test]
    fn relative_and_nested_node_modules() {
        let fs = Mem::new(&[
            ("/n/node_modules/a/package.json", r#"{"main":"a.js"}"#),
            ("/n/node_modules/a/a.js", ""),
            ("/n/node_modules/a/util.js", ""),
            ("/n/node_modules/a/node_modules/b/package.json", r#"{"main":"b.js"}"#),
            ("/n/node_modules/a/node_modules/b/b.js", ""),
            ("/n/node_modules/b/package.json", r#"{"main":"top.js"}"#),
            ("/n/node_modules/b/top.js", ""),
        ]);
        assert_eq!(r(&fs, "/n/node_modules/a", "./util.js", Kind::Import).unwrap(), "/n/node_modules/a/util.js");
        assert!(r(&fs, "/n/node_modules/a", "./util", Kind::Import).is_err());
        assert_eq!(r(&fs, "/n/node_modules/a", "./util", Kind::Require).unwrap(), "/n/node_modules/a/util.js");
        assert_eq!(r(&fs, "/n/node_modules/a", "b", Kind::Import).unwrap(), "/n/node_modules/a/node_modules/b/b.js");
        assert_eq!(r(&fs, "/n/src", "b", Kind::Import).unwrap(), "/n/node_modules/b/top.js");
        assert_eq!(r(&fs, "/n/node_modules/a", "../b/top.js", Kind::Import).unwrap(), "/n/node_modules/b/top.js");
    }

    #[test]
    fn imports_field_and_scopes() {
        let fs = Mem::new(&[
            ("/n/node_modules/@s/c/package.json", r##"{"type":"module","imports":{"#styles":"./vendor/styles.js","#dep":"dep","#int/*":"./src/*.js"},"exports":"./index.js","name":"@s/c"}"##),
            ("/n/node_modules/@s/c/index.js", ""),
            ("/n/node_modules/@s/c/vendor/styles.js", ""),
            ("/n/node_modules/@s/c/src/x.js", ""),
            ("/n/node_modules/dep/package.json", r#"{"main":"d.js"}"#),
            ("/n/node_modules/dep/d.js", ""),
        ]);
        let d = "/n/node_modules/@s/c";
        assert_eq!(r(&fs, "/n", "@s/c", Kind::Import).unwrap(), "/n/node_modules/@s/c/index.js");
        assert_eq!(r(&fs, d, "#styles", Kind::Import).unwrap(), "/n/node_modules/@s/c/vendor/styles.js");
        assert_eq!(r(&fs, d, "#int/x", Kind::Import).unwrap(), "/n/node_modules/@s/c/src/x.js");
        assert_eq!(r(&fs, d, "#dep", Kind::Import).unwrap(), "/n/node_modules/dep/d.js");
        assert!(r(&fs, d, "#nope", Kind::Import).is_err());
        // self-reference through the package's own name
        assert_eq!(r(&fs, d, "@s/c", Kind::Import).unwrap(), "/n/node_modules/@s/c/index.js");
        assert_eq!(format(&fs, Path::new("/n/node_modules/@s/c/index.js"), || false), Format::Esm);
        assert_eq!(format(&fs, Path::new("/n/node_modules/dep/d.js"), || false), Format::Cjs);
        assert_eq!(format(&fs, Path::new("/n/node_modules/dep/d.js"), || true), Format::Esm);
        assert_eq!(format(&fs, Path::new("/n/node_modules/dep/d.cjs"), || true), Format::Cjs);
    }

    #[test]
    fn pattern_order() {
        assert_eq!(pattern_key_compare("./a/b/*", "./a/*"), std::cmp::Ordering::Less);
        assert_eq!(pattern_key_compare("./a/*", "./a/b/*"), std::cmp::Ordering::Greater);
    }

    #[test]
    fn imports_runtime_conditions_exclude_types() {
        let fs = Mem::new(&[
            (
                "/pkg/package.json",
                r##"{
                    "type": "module",
                    "imports": {
                        "#migration": {
                            "types": "./src/migration.alt.ts",
                            "bun": "./src/migration.alt.ts",
                            "node": "./src/migration.noop.ts",
                            "workerd": "./src/migration.noop.ts",
                            "default": "./src/migration.noop.ts"
                        },
                        "#finder": {
                            "workerd": "./src/finder.workerd.ts",
                            "bun": "./src/finder.bun.ts",
                            "node": "./src/finder.node.ts",
                            "default": "./src/finder.bun.ts"
                        },
                        "#sub/*": {
                            "types": "./src/types/*.ts",
                            "node": "./src/node/*.ts",
                            "default": "./src/default/*.ts"
                        }
                    }
                }"##,
            ),
            ("/pkg/src/migration.alt.ts", ""),
            ("/pkg/src/migration.noop.ts", ""),
            ("/pkg/src/finder.workerd.ts", ""),
            ("/pkg/src/finder.bun.ts", ""),
            ("/pkg/src/finder.node.ts", ""),
            ("/pkg/src/types/a.ts", ""),
            ("/pkg/src/node/a.ts", ""),
            ("/pkg/src/default/a.ts", ""),
        ]);
        // `"types"` and `"bun"` are ignored; `"node"` wins over `"default"`
        assert_eq!(r(&fs, "/pkg/src", "#migration", Kind::Import).unwrap(), "/pkg/src/migration.noop.ts");
        assert_eq!(r(&fs, "/pkg/src", "#finder", Kind::Import).unwrap(), "/pkg/src/finder.node.ts");
        assert_eq!(r(&fs, "/pkg/src", "#sub/a", Kind::Import).unwrap(), "/pkg/src/node/a.ts");
    }

    #[test]
    fn json_reader() {
        let v = json::parse(r#"{"a":[1,true,null,"xA\n"],"b":{"c":"d"}}"#).unwrap();
        assert_eq!(v.get("b").and_then(|b| b.get("c")).and_then(|c| c.as_str()), Some("d"));
        assert_eq!(v.get("a"), Some(&json::Value::Arr(vec![json::Value::Num(1.0), json::Value::Bool(true), json::Value::Null, json::Value::Str("xA\n".into())])));
    }
}
