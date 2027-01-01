//! HIR: CommonJS modules, with Node's loader semantics (docs/REPORT-v2npm.md). Desugared here; MIR sees ordinary
//! functions, module variables and property operations.
//! - Node runs a CommonJS file as `function (exports, require, module, __filename, __dirname) { <file> }`, at most once
//!   (the first `require` caches `module`). Since the body runs at most once, its top-level declarations stay module
//!   variables (as for ES modules), and the wrapper's bindings are module variables of the file too (`cjs_var`).
//! - `load` (one per file, `load_id`): if `module` is set, return `module.exports` (also during the file's own
//!   evaluation: circular requires see the partial exports); else create `module` ({ id, path, exports, filename,
//!   loaded, children, paths }), bind `exports` / `this` / `__filename` / `__dirname`, run the body (the module's init
//!   function), set `module.loaded`, return `module.exports`.
//! - `require("lit")` is resolved at compile time (Node's resolution, npm.rs) to a direct call of the target's `load`.
//!   `require` used as a value (hir_creq_value.rs) is a function over the specifiers the file's text has.
//! - Direct indexed `require.cache[key]` reads use one program-wide lookup function over loader slots. The
//!   cache object is never exposed. A failed initialization is hidden, and its retry explicitly refused.
//! - An ES module importing a CommonJS file: the file is a node of the ESM graph whose evaluation (`esm_id`) is `load`
//!   followed by the export snapshot Node takes: `default` = `module.exports`, and each name cjs-module-lexer finds
//!   (npm::cjs_export_names) = `module.exports[name]`. Import bindings read those snapshot variables.
use super::node::NodeBinding;
use super::*;
use crate::npm::{self, declared_here};

pub(super) fn cjs_id(file: &str, what: &str) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(b"<cjs>").field(what.as_bytes());
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

/// The `load` function of CommonJS file `file`.
pub fn load_id(file: &str) -> DeclId {
    cjs_id(file, "load")
}

/// The ESM-graph evaluation of CommonJS file `file` (load + export snapshot): what the driver runs in module order.
pub fn esm_id(file: &str) -> DeclId {
    cjs_id(file, "esm")
}

/// The object `require()` returns for a JSON file (one per file).
pub fn json_id(path: &str) -> DeclId {
    cjs_id(path, "json")
}

/// The string value of a raw text asset module (`.txt`, `.md`, or `with { type: "text" }`, one per file).
pub fn text_id(path: &str) -> DeclId {
    cjs_id(path, "text")
}

/// A JSON value as the literal that creates it (JSON.parse's result: same keys in the same order, same values).
fn json_lit(v: &crate::resolve::json::Value) -> HExpr {
    use crate::resolve::json::Value as J;
    e(match v {
        J::Null => EK::Null,
        J::Bool(b) => EK::Bool(*b),
        J::Num(x) => EK::Num(*x),
        J::Str(s) => EK::Str(crate::js_string::cook(s)),
        J::Arr(xs) => EK::Array(xs.iter().map(json_lit).collect()),
        J::Obj(kv) => EK::Object(kv.iter().map(|(k, x)| (Key::Name(crate::js_string::cook(k)), json_lit(x))).collect()),
    })
}

/// The exports object `require()` returns for a built-in module: a module variable of its implementation file.
pub fn builtin_obj_id(file: &str) -> DeclId {
    cjs_id(file, "builtin-exports")
}

const WRAPPER: [&str; 4] = ["module", "exports", "__filename", "__dirname"];

/// The module variables a CommonJS file adds: the wrapper's bindings, top-level `this`, and the ESM export snapshot.
pub fn cjs_vars(f: P<SourceFile>, m: &npm::Modules) -> Vec<DeclId> {
    let file = f.file_name();
    // every module: its namespace object, made on first value use (hir_modns.rs)
    // and its "evaluated" flag for dynamic import() (hir_meta.rs)
    // (and the object require() of an ES module returns, hir_meta.rs require_esm)
    let mut v: Vec<DeclId> = vec![super::modns::modns_id(file), super::meta::dyn_flag_id(file), super::modns::require_ns_id(file)];
    if m.require_deps.contains_key(&f) {
        v.push(super::meta::active_id(file));
        if super::meta::has_links(m, f) {
            v.push(super::meta::visit_id(file));
        }
    }
    v.extend(m.json_owned(f).iter().map(|j| json_id(j)));
    v.extend(m.text_owned(f).iter().map(|t| text_id(t)));
    if m.meta_object.contains(file) {
        v.push(super::meta::meta_id(file));
    }
    if m.require_value.contains(file) {
        v.push(cjs_id(file, "require"));
    }
    if !m.is_cjs(f) {
        return v;
    }
    if m.require_cache {
        v.push(cjs_id(file, "load:failed"));
    }
    if m.module_rebound.contains(file) {
        v.push(cjs_id(file, "record"));
    }
    v.extend(WRAPPER.iter().map(|w| cjs_id(file, w)));
    v.push(cjs_id(file, "this"));
    v.push(cjs_id(file, "esm:default"));
    for n in npm::cjs_export_names(f, m) {
        v.push(cjs_id(file, &format!("esm:{n}")));
    }
    v
}

fn e(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}

fn get(o: HExpr, k: &str) -> HExpr {
    e(EK::Get(Box::new(o), Key::Name(k.to_string())))
}

fn set(v: DeclId, x: HExpr) -> HStmt {
    HStmt::Expr(e(EK::Assign(Place::Var(Var::Module(v)), None, Box::new(x))))
}

/// The property itself never escapes. Only lower an actual element read, never the
/// receiver of a store/delete, or a call that could expose it as `this`.
fn cache_read(c: &mut Checker, f: P<SourceFile>, n: P<Node>) -> bool {
    if n.kind() != Kind::ElementAccessExpression || n.question_dot_token().is_some() {
        return false;
    }
    let base = n.as_element_access_expression().expression;
    if base.kind() != Kind::PropertyAccessExpression || base.question_dot_token().is_some() {
        return false;
    }
    let p = base.as_property_access_expression();
    p.name.kind() == Kind::Identifier && p.name.text() == "cache"
        && p.expression.kind() == Kind::Identifier && p.expression.text() == "require"
        && !declared_here(c, f, p.expression) && !args::is_write_delete_or_callee(n)
}

/// A first-class require can have its own cache property replaced or deleted
/// independently of the loader. Do not bypass that property via a direct read.
pub fn uses_cache(c: &mut Checker, m: &npm::Modules, f: P<SourceFile>) -> bool {
    m.is_cjs(f) && !m.require_value.contains(f.file_name()) && (f.text().contains("cache") || f.text().contains(r"\u"))
        && any_node(f.as_node(), &mut |n| cache_read(c, f, n))
}

fn any_node(n: P<Node>, pred: &mut impl FnMut(P<Node>) -> bool) -> bool {
    if pred(n) {
        return true;
    }
    let mut found = false;
    n.for_each_child(&mut |child| {
        found = any_node(child, pred);
        found
    });
    found
}

// Only wrappers that can rebind their module parameter need separate storage.
pub fn rebound(f: P<SourceFile>) -> bool {
    any_node(f.as_node(), &mut |n| n.kind() == Kind::Identifier && n.text() == "module" && args::is_write_delete_or_callee(n))
}

fn record_id(f: P<SourceFile>, m: &npm::Modules) -> DeclId {
    loader_record(f.file_name(), m)
}

fn loader_record(file: &str, m: &npm::Modules) -> DeclId {
    cjs_id(file, if m.module_rebound.contains(file) { "record" } else { "module" })
}

pub(super) fn require_main(m: &npm::Modules) -> EK {
    if m.has_cjs_entry() { EK::Read(Var::Module(loader_record(&m.entry, m))) } else { EK::Undef }
}

fn cache_id(m: &npm::Modules) -> DeclId {
    cjs_id(&m.entry, "loader:lookup")
}

/// A single lookup function over existing loader slots. It runs only at a
/// cache read. No registry to allocate, populate, trace, or keep in sync.
pub fn cache_func(m: &npm::Modules, all: &[P<SourceFile>]) -> HFunc {
    let key = Var::Local(cjs_id(&m.entry, "loader:key"));
    let disc = e(EK::Call(Callee::Native("__tsn2_require_cache_key".into(), 1), vec![e(EK::Read(key))]));
    let mut cases = Vec::new();
    for &f in all {
        let path = f.file_name();
        let value = if m.is_cjs(f) {
            let failed = e(EK::Read(Var::Module(cjs_id(path, "load:failed"))));
            let module = e(EK::Read(Var::Module(record_id(f, m))));
            e(EK::Cond(Box::new(failed), Box::new(e(EK::Undef)), Box::new(module)))
        } else if npm::is_js(f) {
            // A require(esm) can also put a record in Node's cache, but has no CJS loader slot.
            e(EK::Call(Callee::Native("__tsn2_unsupported".into(), 1), vec![e(EK::Str("require.cache for an ES module".into()))]))
        } else {
            continue;
        };
        cases.push((Some(e(EK::Str(path.into()))), vec![HStmt::Return(Some(value))]));
    }
    let body = vec![HStmt::Switch { disc, cases }, HStmt::Return(Some(e(EK::Undef)))];
    HFunc { id: cache_id(m), kind: FnKind::Method, inst_hint: 0, length: 1, name: "<CommonJS cache>".into(), params: vec![key], rest: false, body, captures: vec![], gk: GenKind::None }
}

impl Lower<'_> {
    fn is_cjs(&self) -> bool {
        self.npm.is_cjs(self.file)
    }

    pub(super) fn cache_lookup(&mut self, n: P<Node>) -> Res<Option<EK>> {
        if !self.npm.require_cache || !self.is_cjs() || self.npm.require_value.contains(self.file.file_name()) || !cache_read(self.c, self.file, n) {
            return Ok(None);
        }
        let key = self.expr(n.as_element_access_expression().argument_expression)?;
        Ok(Some(EK::Call(Callee::Func(cache_id(&self.npm)), vec![key])))
    }

    /// `n` is the CommonJS wrapper's `require`.
    pub(super) fn is_cjs_require(&mut self, n: P<Node>) -> bool {
        n.kind() == Kind::Identifier && n.text() == "require" && npm::is_js(self.file) && self.is_cjs() && !declared_here(self.c, self.file, n)
    }

    /// `n` is the CommonJS wrapper's `module` / `exports` / `__filename` / `__dirname` (whatever symbol the checker gives
    /// the name: in a file with no `exports.x =` / `require()` it is @types/node's global declaration).
    pub(super) fn is_cjs_wrapper_name(&mut self, n: P<Node>) -> bool {
        n.kind() == Kind::Identifier && WRAPPER.contains(&n.text()) && npm::is_js(self.file) && self.is_cjs() && !declared_here(self.c, self.file, n)
    }

    /// `n` names a variable the checker's JavaScript binder made an alias (`const x = require("m")`), see cjs_resolve.
    pub(super) fn is_require_alias(&mut self, n: P<Node>) -> bool {
        npm::is_js(self.file)
            && n.kind() == Kind::Identifier
            && self.value_symbol(n).is_some_and(|sym| {
                sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) && sym.declarations().first().is_some_and(|d| matches!(d.kind(), Kind::VariableDeclaration | Kind::BindingElement))
            })
    }

    /// Identifier hook (resolve): the wrapper's `module` / `exports` / `__filename` / `__dirname` in a CommonJS file.
    pub(super) fn cjs_resolve(&mut self, n: P<Node>) -> Res<Option<DeclId>> {
        if n.kind() != Kind::Identifier || !npm::is_js(self.file) {
            return Ok(None);
        }
        // the checker's JavaScript binder makes `const x = require("m")` an alias of m's exports: in v2 it is the
        // variable it declares (its value is what the call returns); also as a shorthand property `{ x }`
        if let Some(sym) = self.value_symbol(n)
            && sym.flags().intersects(tsrs_ast::SymbolFlags::Alias)
            && let Some(d) = sym.declarations().first().copied()
            && matches!(d.kind(), Kind::VariableDeclaration | Kind::BindingElement)
            && tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.file_name() == self.file.file_name())
        {
            return Ok(Some(decl_id(self.file.file_name(), d)));
        }
        if !self.is_cjs() {
            return Ok(None);
        }
        let name = n.text();
        if self.is_cjs_require(n) {
            return self.require_value(n).map(Some);
        }
        if !WRAPPER.contains(&name) || declared_here(self.c, self.file, n) {
            return Ok(None);
        }
        Ok(Some(cjs_id(self.file.file_name(), name)))
    }

    /// Top-level `this` of a CommonJS file: the initial `module.exports`.
    pub(super) fn cjs_this(&self) -> Option<EK> {
        self.is_cjs().then(|| EK::Read(Var::Module(cjs_id(self.file.file_name(), "this"))))
    }

    /// CommonJS literal requires, including builtins and local JSON in TypeScript .cts files.
    pub(super) fn cjs_call(&mut self, n: P<Node>) -> Res<Option<EK>> {
        let Some(a) = npm::require_spec(n) else { return Ok(None) };
        let file = self.file.file_name();
        let cts = file.ends_with(".cts") && (crate::nodelib::builtin_name(a.text()).is_some() || self.npm.required(file, a.text()).is_some());
        if !self.is_cjs() && !cts {
            return Ok(None);
        }
        if declared_here(self.c, self.file, n.as_call_expression().expression) {
            return Ok(None);
        }
        let spec = a.text().to_string();
        self.require_lit(n, &spec)
    }

    /// What `require(spec)` gives in this CommonJS file.
    pub(super) fn require_lit(&mut self, n: P<Node>, spec: &str) -> Res<Option<EK>> {
        match self.npm.required(self.file.file_name(), spec) {
            Some(Ok(npm::Target::Cjs(t))) => Ok(Some(EK::Call(Callee::Func(load_id(t.file_name())), vec![]))),
            Some(Ok(npm::Target::Esm(_))) => self.require_esm(n, spec).map(Some),
            // a JSON file: parsed at compile time (the file Node would read), one object per file
            Some(Ok(npm::Target::Json(p))) => {
                let fill = self.json_fill(n, spec, &p)?;
                Ok(Some(EK::Block(vec![fill], Box::new(e(EK::Read(Var::Module(json_id(&p))))))))
            }
            Some(Ok(npm::Target::Text(p))) => {
                let fill = self.text_fill(n, spec, &p)?;
                Ok(Some(EK::Block(vec![fill], Box::new(e(EK::Read(Var::Module(text_id(&p))))))))
            }
            // a native `.node` addon: throw ERR_DLOPEN_FAILED at runtime so `try { require(...) } catch` fallbacks work
            Some(Ok(npm::Target::NativeAddon(p))) => Ok(Some(self.dlopen_failed(n, spec, &p))),
            Some(Err(crate::resolve::Error(_, Some(failure)))) => Ok(Some(self.cjs_resolution_error(n, *failure))),
            Some(Err(_)) if crate::resolve::cjs_missing(&crate::resolve::OsFs, std::path::Path::new(self.file.file_name()).parent().unwrap_or(std::path::Path::new("/")), spec) => {
                Ok(Some(self.module_not_found(n, spec)))
            }
            Some(Err(_)) if spec.ends_with(".node") => Ok(Some(self.dlopen_failed(n, spec, spec))),
            Some(Err(e)) => self.err(n, &format!("require(\"{spec}\") ({})", e.0)),
            None => match self.node.module(spec) {
                Some(Ok(f)) => self.builtin_exports_of(n, f, spec).map(Some),
                // Optional paths may require a known Node built-in we don't implement.
                Some(Err(_)) => self.unsupported_cjs(n, &format!("require() of the built-in module \"{spec}\"")).map(Some),
                None => self.err(n, &format!("require(\"{spec}\")")),
            },
        }
    }

    /// Preserve the source diagnostic in `tsn check`, but throw only at the operation in a native build.
    pub(super) fn unsupported_cjs(&mut self, n: P<Node>, what: &str) -> Res<EK> {
        if self.npm.check_cjs {
            return self.err(n, what);
        }
        Ok(EK::Call(Callee::Native("__tsn2_unsupported".into(), 1), vec![e(EK::Str(what.into()))]))
    }

    /// Package export errors have no requireStack. A missing selected file
    /// carries the package path, unlike a package that is not installed.
    pub(super) fn cjs_resolution_error(&mut self, n: P<Node>, failure: crate::resolve::CjsFailure) -> EK {
        let mut props = vec![(Key::Name("code".into()), e(EK::Str(failure.code.into())))];
        if let Some(path) = failure.path {
            props.push((Key::Name("path".into()), e(EK::Str(path.to_string_lossy().into_owned()))));
        }
        self.cjs_throw(n, failure.message, props)
    }

    /// `require(spec)` of nothing: Node's MODULE_NOT_FOUND, thrown at the call. The require stack is the requiring file
    /// alone: CommonJS files here are always loaded under an ES module entry, where Node records no parent chain
    /// (checked against Node 24 with a three-level chain).
    pub(super) fn module_not_found(&mut self, n: P<Node>, spec: &str) -> EK {
        let file = self.file.file_name().to_string();
        let msg = format!("Cannot find module '{spec}'\nRequire stack:\n- {file}");
        let props = vec![(Key::Name("code".into()), e(EK::Str("MODULE_NOT_FOUND".into()))), (Key::Name("requireStack".into()), e(EK::Array(vec![e(EK::Str(file))])))];
        self.cjs_throw(n, msg, props)
    }

    fn cjs_throw(&mut self, n: P<Node>, msg: String, props: Vec<(Key, HExpr)>) -> EK {
        self.cjs_throw_message(n, e(EK::Str(msg)), props)
    }

    pub(super) fn cjs_throw_message(&mut self, n: P<Node>, msg: HExpr, props: Vec<(Key, HExpr)>) -> EK {
        let err = e(EK::New(Box::new(e(EK::Global("Error".into()))), vec![msg], "Error".into()));
        let err = e(EK::Call(Callee::Method(Box::new(e(EK::Global("Object".into()))), Key::Name("assign".into())), vec![err, e(EK::Object(props))]));
        let off = self.loc(n);
        EK::Block(vec![HStmt::Throw(err, off)], Box::new(e(EK::Undef)))
    }

    /// `require(spec)` of a native `.node` addon: throw Node's ERR_DLOPEN_FAILED at the call so packages with
    /// `try { require("...node") } catch` fallbacks degrade cleanly at runtime.
    pub(super) fn dlopen_failed(&mut self, n: P<Node>, spec: &str, path: &str) -> EK {
        let msg = format!("Cannot load native addon '{spec}' ({path}): native .node addons are not supported");
        self.cjs_throw(n, msg, vec![(Key::Name("code".into()), e(EK::Str("ERR_DLOPEN_FAILED".into())))])
    }

    /// The statement that makes JSON file `p`'s object (parsed at compile time: the file Node would read) unless an
    /// earlier require / import made it: one object per file.
    fn json_fill(&self, n: P<Node>, spec: &str, p: &str) -> Res<HStmt> {
        let Some(v) = std::fs::read_to_string(p).ok().and_then(|t| crate::resolve::json::parse(&t)) else {
            return self.err(n, &format!("the JSON module \"{spec}\" ({p}), which does not parse"));
        };
        let var = Var::Module(json_id(p));
        Ok(HStmt::If(e(EK::Bin(BinOp::StrictEq, Box::new(e(EK::Read(var))), Box::new(e(EK::Undef)))), vec![HStmt::Expr(e(EK::Assign(Place::Var(var), None, Box::new(json_lit(&v)))))], vec![]))
    }

    /// The statement that sets raw text asset `p`'s UTF-8 string unless an earlier import set it: one string per file.
    fn text_fill(&self, n: P<Node>, spec: &str, p: &str) -> Res<HStmt> {
        let Ok(s) = std::fs::read_to_string(p) else {
            return self.err(n, &format!("the text module \"{spec}\" ({p}), which cannot be read as UTF-8"));
        };
        let var = Var::Module(text_id(p));
        Ok(HStmt::If(e(EK::Bin(BinOp::StrictEq, Box::new(e(EK::Read(var))), Box::new(e(EK::Undef)))), vec![HStmt::Expr(e(EK::Assign(Place::Var(var), None, Box::new(e(EK::Str(crate::js_string::cook(&s)))))))], vec![]))
    }

    /// JSON and raw text asset imports of this module (`import v from "./x.json" with { type: "json" }`,
    /// `import s from "./x.txt"`): their values are initialized before the module body runs (ESM: dependencies evaluate
    /// first). The default import binding is the file's module variable (hir_node.rs `node_binding`).
    pub(super) fn json_imports(&mut self, out: &mut Vec<HStmt>) -> Res<()> {
        for &s in self.file.as_node().statements() {
            let m = match s.kind() {
                Kind::ImportDeclaration if !s.as_import_declaration().import_clause().is_some_and(|c| c.is_type_only()) => s.as_import_declaration().module_specifier(),
                Kind::ExportDeclaration if !s.as_export_declaration().is_type_only() => match s.as_export_declaration().module_specifier() {
                    Some(m) => m,
                    None => continue,
                },
                _ => continue,
            };
            match self.npm.module(self.file.file_name(), m) {
                Some(Ok(npm::Target::Json(p))) => out.push(self.json_fill(m, m.text(), &p)?),
                Some(Ok(npm::Target::Text(p))) => out.push(self.text_fill(m, m.text(), &p)?),
                _ => {}
            }
        }
        Ok(())
    }

    /// An import binding declared by `d` of a JSON or raw text module: the default import is the file's value (a module
    /// variable); JSON and text modules have only a default export. None: `spec` is neither.
    pub(super) fn json_binding(&self, n: P<Node>, d: P<Node>, site: P<Node>) -> Res<Option<NodeBinding>> {
        let Some(from) = tsrs_ast::get_source_file_of_node(d) else { return Ok(None) };
        let spec = site.text();
        match self.npm.module(from.file_name(), site) {
            Some(Ok(npm::Target::Json(p))) => match d.kind() {
                Kind::ImportClause => Ok(Some(NodeBinding::Var(json_id(&p)))),
                Kind::ImportSpecifier | Kind::ExportSpecifier if d.property_name().or(d.name()).is_some_and(|x| x.text() == "default") => Ok(Some(NodeBinding::Var(json_id(&p)))),
                _ => self.err(n, &format!("a named or namespace import of the JSON module \"{spec}\" (Node: a JSON module has only a default export)")),
            },
            Some(Ok(npm::Target::Text(p))) => match d.kind() {
                Kind::ImportClause => Ok(Some(NodeBinding::Var(text_id(&p)))),
                Kind::ImportSpecifier | Kind::ExportSpecifier if d.property_name().or(d.name()).is_some_and(|x| x.text() == "default") => Ok(Some(NodeBinding::Var(text_id(&p)))),
                _ => self.err(n, &format!("a named or namespace import of the text module \"{spec}\" (a text module has only a default export)")),
            },
            _ => Ok(None),
        }
    }

    /// `require("fs")`: the built-in module's exports object, one per module (created by the first require). The
    /// implementation module's `default` export when it has one (`events`: the EventEmitter class, `path`: the posix
    /// object, `process`), else an object of its value exports in declaration order.
    pub(super) fn builtin_exports(&mut self, n: P<Node>, spec: &str) -> Res<EK> {
        let f = match self.node.module(spec) {
            Some(Ok(f)) => f,
            _ => return self.err(n, &format!("require() of the built-in module \"{spec}\"")),
        };
        self.builtin_exports_of(n, f, spec)
    }

    /// The exports object of built-in implementation module `f` (see builtin_exports).
    pub(super) fn builtin_exports_of(&mut self, n: P<Node>, f: P<SourceFile>, spec: &str) -> Res<EK> {
        let obj = Var::Module(builtin_obj_id(f.file_name()));
        let file = f.file_name().to_string();
        let id = self.shared(&file, "builtin-exports", vec![], |l| Ok(vec![set(builtin_obj_id(f.file_name()), l.builtin_exports_make(n, f, spec)?)]))?;
        Ok(self.filled(obj, id))
    }

    fn builtin_exports_make(&mut self, n: P<Node>, f: P<SourceFile>, spec: &str) -> Res<HExpr> {
        let value = |l: &mut Self, id: DeclId| e(if l.module_funcs.contains(&id) { EK::FuncRef(id) } else { EK::Read(l.var_of(id)) });
        Ok(match self.export_of(n, f, "default")? {
            Some(NodeBinding::Decl(d, _)) => {
                let id = self.node_decl_id(n, d)?;
                value(self, id)
            }
            Some(NodeBinding::Var(id)) => value(self, id),
            Some(NodeBinding::Namespace(_)) => return self.err(n, &format!("require() of the built-in module \"{spec}\" (namespace default export)")),
            None => {
                let Some(m) = self.c.get_symbol_of_node_exported(f.as_node()) else { return self.err(n, &format!("require() of the built-in module \"{spec}\"")) };
                let names: Vec<String> = self.c.get_exports_of_module_exported(m).iter().filter(|s| s.flags().intersects(tsrs_ast::SymbolFlags::Value | tsrs_ast::SymbolFlags::Alias)).map(|s| s.name().to_string()).collect();
                let mut props = Vec::new();
                for name in names {
                    // require() uses the implementation object, independently of ESM named exports.
                    let Some(d) = self.node_export(f, &name) else {
                        return self.err(n, &format!("require() of the built-in module \"{spec}\" (export {name})"));
                    };
                    // A type alias can have an export symbol but no storage.
                    let Ok(id) = self.node_decl_id(n, d) else { continue };
                    props.push((Key::Name(name), value(self, id)));
                }
                e(EK::Object(props))
            }
        })
    }

    /// Export `name` of CommonJS file `f` as an ES module sees it (the snapshot variables). Ok(None): no such export.
    pub(super) fn cjs_export(&mut self, f: P<SourceFile>, name: &str) -> Option<NodeBinding> {
        let file = f.file_name();
        // (Node 23+: `module.exports` is an export name too, the same value as `default`)
        if name == "default" || name == "module.exports" {
            return Some(NodeBinding::Var(cjs_id(file, "esm:default")));
        }
        npm::cjs_export_names(f, &self.npm).iter().any(|n| n == name).then(|| NodeBinding::Var(cjs_id(file, &format!("esm:{name}"))))
    }

    /// The `load` and ESM-evaluation functions of the CommonJS module being lowered.
    pub(super) fn cjs_funcs(&mut self) -> Res<Vec<HFunc>> {
        let file = self.file.file_name().to_string();
        let v = |w: &str| cjs_id(&file, w);
        let cached = self.npm.require_cache;
        // A wrapper may rebind the parameter `module`. The loader holds the original record.
        let record = record_id(self.file, &self.npm);
        let module = || e(EK::Read(Var::Module(record)));
        let dir = std::path::Path::new(&file).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        // module.paths: the node_modules directories Node would search from this file's directory
        let mut paths = Vec::new();
        let mut d = Some(std::path::Path::new(&dir));
        while let Some(x) = d {
            if x.file_name().is_none_or(|n| n != "node_modules") {
                paths.push(e(EK::Str(x.join("node_modules").to_string_lossy().to_string())));
            }
            d = x.parent();
        }
        let mut again = Vec::new();
        if cached {
            let failed = e(EK::Read(Var::Module(v("load:failed"))));
            let what = e(EK::Str("reloading a CommonJS module after failed initialization".into()));
            let stop = HStmt::Expr(e(EK::Call(Callee::Native("__tsn2_unsupported".into(), 1), vec![what])));
            again.push(HStmt::If(failed, vec![stop], vec![]));
        }
        again.push(HStmt::Return(Some(get(module(), "exports"))));
        let mut load = vec![HStmt::If(e(EK::Bin(BinOp::StrictNe, Box::new(module()), Box::new(e(EK::Undef)))), again, vec![])];
        let obj = EK::Object(vec![
            (Key::Name("id".into()), e(EK::Str(if file == self.npm.entry { ".".into() } else { file.clone() }))),
            (Key::Name("path".into()), e(EK::Str(dir.clone()))),
            (Key::Name("exports".into()), e(EK::Object(vec![]))),
            (Key::Name("filename".into()), e(EK::Str(file.clone()))),
            (Key::Name("loaded".into()), e(EK::Bool(false))),
            (Key::Name("children".into()), e(EK::Array(vec![]))),
            (Key::Name("paths".into()), e(EK::Array(paths))),
        ]);
        load.push(set(record, e(obj)));
        if self.npm.module_rebound.contains(&file) {
            load.push(set(v("module"), module()));
        }
        let start = load.len();
        load.push(set(v("exports"), get(module(), "exports")));
        load.push(set(v("this"), get(module(), "exports")));
        load.push(set(v("__filename"), e(EK::Str(file.clone()))));
        load.push(set(v("__dirname"), e(EK::Str(dir))));
        // A detached resolver closes over this module's filename. Construct it
        // once so repeated reads (including through a require alias) agree.
        let resolver = if self.npm.resolver_value.contains(&file) {
            let at = self.file.as_node();
            let Some(id) = self.create_require_id(at)? else { return self.err(at, "require.resolve needs node:module") };
            let req = e(EK::Call(Callee::Func(id), vec![e(EK::Str(file.clone()))]));
            Some(get(req, "resolve"))
        } else {
            None
        };
        load.extend(self.require_fn(resolver));
        let init = HStmt::Expr(e(EK::Call(Callee::Func(init_id(&file)), vec![])));
        if self.npm.require_deps.contains_key(&self.file) {
            // Pure CJS cycles still see partial exports. Only an ES graph
            // linked from require() checks this private wrapper state.
            let active = super::meta::active_id(&file);
            load.push(set(active, e(EK::Bool(true))));
            load.push(HStmt::Try { body: vec![init], catch: None, finally: Some(vec![set(active, e(EK::Bool(false)))]) });
        } else {
            load.push(init);
        }
        load.push(HStmt::Expr(e(EK::Assign(Place::Prop(Box::new(module()), Key::Name("loaded".into())), None, Box::new(e(EK::Bool(true)))))));
        if cached {
            // A second execution would reuse the first wrapper's module variables.
            // Hide the failed record from cache readers and refuse that retry.
            let err = Var::Local(v("load:error"));
            let body = load.split_off(start);
            let catch = vec![
                set(v("load:failed"), e(EK::Bool(true))),
                HStmt::Throw(e(EK::Read(err)), self.loc(self.file.as_node())),
            ];
            load.push(HStmt::Try { body, catch: Some((Some(err), catch)), finally: None });
        }
        load.push(HStmt::Return(Some(get(module(), "exports"))));
        let mut esm = vec![HStmt::Expr(e(EK::Call(Callee::Func(load_id(&file)), vec![]))), set(v("esm:default"), get(module(), "exports"))];
        for n in npm::cjs_export_names(self.file, &self.npm) {
            esm.push(set(v(&format!("esm:{n}")), get(get(module(), "exports"), &n)));
        }
        let f = |id, name: &str, body| HFunc { id, kind: FnKind::Method, inst_hint: 0, length: 0, name: name.to_string(), params: vec![], rest: false, body, captures: vec![], gk: super::GenKind::None };
        Ok(vec![f(load_id(&file), "<CommonJS load>", load), f(esm_id(&file), "<CommonJS as ES module>", esm)])
    }
}
