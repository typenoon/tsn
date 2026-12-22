//! HIR: dynamic `import("lit")` and `import.meta`.
//!
//! `import("lit")`: what it loads is decided at compile time (mod.rs `build`: a built-in module, Node's resolution, or the
//! checker's module for a TypeScript file's relative specifier). Both literal and computed imports suspend once
//! before running the module's not-yet-evaluated graph. A throw rejects the promise. On success the result is
//! the module namespace object (hir_modns.rs). Each module that only dynamic imports load has an "evaluated" module
//! variable so it runs once. `node:x` naming no built-in module rejects with ERR_UNKNOWN_BUILTIN_MODULE. Computed
//! specifiers use the program's module table (computed_import). Refused: a second (options) argument, a JSON module;
//! a module with top-level await in the graph to run is
//! not compiled, and the program stops there if the import() runs (npm::Dyn::Refused).
//!
//! `import.meta` (Node 24): read-only uses of `url`, `filename`, `dirname` and `main` can be constants.
//! The path names the source file, while `main` identifies the entry module. Escaping or mutating the
//! object preserves its identity and properties at runtime. Dynamic resolution uses `node:module`.
use super::*;
use tsrs_ast::is_import_meta;
use crate::{nodelib, npm, resolve};

/// `file:` URL of an absolute POSIX path (Node's pathToFileURL: `%` and the URL path percent-encode set — C0 controls,
/// space, `"`, `#`, `<`, `>`, `?`, `` ` ``, `{`, `}`, DEL, non-ASCII as UTF-8 bytes — are escaped).
pub fn file_url(path: &str) -> String {
    let mut s = String::from("file://");
    for &b in path.as_bytes() {
        if b <= 0x20 || b >= 0x7f || matches!(b, b'"' | b'#' | b'<' | b'>' | b'?' | b'`' | b'{' | b'}' | b'%') {
            s.push_str(&format!("%{b:02X}"));
        } else {
            s.push(b as char);
        }
    }
    s
}

/// The "evaluated" flag of a module that dynamic imports load (a module variable; undefined until it runs).
pub fn dyn_flag_id(file: &str) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(b"<dynamic import evaluated>");
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

/// The module variable holding a module's `import.meta` object (npm::uses_meta_object).
pub fn meta_id(file: &str) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(b"<import.meta>");
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

fn e(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}

fn assign(var: Var, value: EK) -> HStmt {
    HStmt::Expr(e(EK::Assign(Place::Var(var), None, Box::new(e(value)))))
}

pub(super) fn active_id(file: &str) -> DeclId {
    super::shared::shared_id(file, "module evaluation active")
}

pub(super) fn has_links(npm: &npm::Modules, m: P<SourceFile>) -> bool {
    !npm.is_cjs(m) && npm.require_deps.get(&m).is_some_and(|row| !row.is_empty())
}

pub(super) fn visit_id(file: &str) -> DeclId {
    super::shared::shared_id(file, "require link visit")
}

fn link_id(file: &str) -> DeclId {
    super::shared::shared_id(file, "require link check")
}

// Linking runs no module bodies. Stop at a module already evaluated
// (including one with a cached error). Its unvisited descendants are
// not new links. Evaluate the original plan afterwards so a cached
// error is replayed only after any earlier siblings have run.
//
// Share one check per non-leaf. A fresh private token marks this walk
// even on cycles and diamonds. At most one empty token per module is
// retained, with no reference to a caller, an exception or a namespace.
fn link_check(npm: &npm::Modules, m: P<SourceFile>) -> HFunc {
    let file = m.file_name();
    let token = Var::Local(super::shared::shared_id(file, "link token"));
    let seen = Var::Module(visit_id(file));
    let state = Var::Module(dyn_flag_id(file));
    let done = e(EK::Bin(BinOp::StrictNe, Box::new(e(EK::Read(state))), Box::new(e(EK::Undef))));
    let visited = e(EK::Bin(BinOp::StrictEq, Box::new(e(EK::Read(seen))), Box::new(e(EK::Read(token)))));
    let mut body = vec![
        HStmt::If(done, vec![HStmt::Return(None)], vec![]),
        HStmt::If(visited, vec![HStmt::Return(None)], vec![]),
        assign(seen, EK::Read(token)),
    ];
    for &(child, site) in &npm.require_deps[&m] {
        let name = child.file_name();
        let cjs = npm.is_cjs(child);
        let reject = |test, kind: &str| {
            let msg = format!("Cannot import {kind}Module {} in a cycle. (from {file})", site.text());
            HStmt::If(test, vec![HStmt::Return(Some(e(EK::Str(msg))))], vec![])
        };
        // The CJS entry runs through an internal ES wrapper in tsn only.
        if cjs && name != npm.entry {
            let flag = e(EK::Read(Var::Module(dyn_flag_id(name))));
            body.push(reject(e(EK::Bin(BinOp::StrictEq, Box::new(flag), Box::new(e(EK::Bool(false))))), ""));
        }
        let active = e(EK::Read(Var::Module(active_id(name))));
        body.push(reject(active, if cjs { "CommonJS " } else { "" }));
        if has_links(npm, child) {
            let result = Var::Local(decl_id(file, site));
            let call = e(EK::Call(Callee::Func(link_id(name)), vec![e(EK::Read(token))]));
            body.push(HStmt::Let(result, Some(call)));
            body.push(HStmt::If(e(EK::Read(result)), vec![HStmt::Return(Some(e(EK::Read(result))))], vec![]));
        }
    }
    HFunc { id: link_id(file), kind: FnKind::Method, inst_hint: 0, length: 1, name: "<require link>".into(),
            params: vec![token], rest: false, body, captures: vec![], gk: GenKind::None }
}

// Startup uses a list of independent initializer calls. Put the sparse
// boundaries in that list, never inside a dependency that require() could
// call earlier as part of a different walk. Startup errors are terminal.
pub(crate) fn startup_activity(
    mods: &mut Vec<Module>, inits: &mut Vec<DeclId>, order: &[P<SourceFile>],
    events: &[crate::module_components::CycleEvent], lib: &mut FxHashSet<DeclId>,
) {
    use crate::module_components::CycleEvent::{Commit, Enter};
    if events.is_empty() { return; }
    let old = std::mem::take(inits);
    let mut events = events.iter().peekable();
    for at in 0..=old.len() {
        let mut init = Vec::new();
        while let Some(&&ev) = events.peek() {
            let (pos, member, enter) = match ev {
                Enter { at, member } => (at, member, true),
                Commit { at, member } => (at, member, false),
            };
            if pos != at { break; }
            let active = Var::Module(active_id(order[member].file_name()));
            init.push(assign(active, EK::Bool(enter)));
            events.next();
        }
        if !init.is_empty() {
            // A final commit belongs to the entry itself. Preserve its
            // position and return value even if its body returns early.
            if at == old.len() {
                let entry = order[at - 1].file_name();
                let m = mods.iter_mut().find(|m| m.path == entry).expect("entry module");
                let body = std::mem::take(&mut m.init);
                m.init.push(HStmt::Try { body, catch: None, finally: Some(init) });
                break;
            }
            let path = format!("<module evaluation {at}>");
            let id = init_id(&path);
            if old.get(at).is_some_and(|next| lib.contains(next)) { lib.insert(id); }
            inits.push(id);
            mods.push(Module { path, init, esm: true, ..Default::default() });
        }
        if let Some(&id) = old.get(at) { inits.push(id); }
    }
    debug_assert!(events.next().is_none());
}

// Use the async function's own promise for import(), even if user code replaced
// Promise.resolve or Promise.reject. Await only a primitive: the literal needs one
// asynchronous turn, and the computed path needs ToString before that turn.
// The argument expression stays in the caller, outside the rejection boundary.
fn import_job(id: DeclId, input: Option<(HExpr, Var, Var)>, mut body: Vec<HStmt>) -> EK {
    let (params, args, start) = match input {
        Some((arg, param, spec)) => {
            let path = e(EK::Template(vec![String::new(), String::new()], vec![e(EK::Read(param))]));
            (vec![param], vec![arg], HStmt::Let(spec, Some(e(EK::Await(Box::new(path))))))
        }
        None => (vec![], vec![], HStmt::Expr(e(EK::Await(Box::new(e(EK::Undef)))))),
    };
    body.insert(0, start);
    let job = e(EK::Func(Box::new(HFunc {
        id, kind: FnKind::Arrow, inst_hint: 0, length: params.len() as u32 | (1 << 25), // async (fn_word)
        name: String::new(), params, rest: false, body, captures: vec![], gk: super::GenKind::Async,
    })));
    EK::Call(Callee::Value(Box::new(job)), args)
}

// Use the same private [reason] state as tsn2_eval_mods. The reason itself
// can be undefined, true or false, all of which are ordinary flag states.
fn replay_failure(flag: Var) -> HStmt {
    let tag = e(EK::Unary(UnOp::Typeof, Box::new(e(EK::Read(flag)))));
    let failed = e(EK::Bin(BinOp::StrictEq, Box::new(tag), Box::new(e(EK::Str("object".into())))));
    let reason = e(EK::Get(Box::new(e(EK::Read(flag))), Key::Expr(Box::new(e(EK::Num(0.0))))));
    HStmt::If(failed, vec![HStmt::Throw(reason, u32::MAX)], vec![])
}

// Keep contiguous runs in the compact evaluation table. A local cursor
// records which entries were actually reached. Checking for a cached failure
// precedes entering that member, so a replay fails only its pending callers.
// One handler per plan keeps nesting independent of the size of a cycle.
fn guarded_eval(steps: &[ModStep], events: &[crate::module_components::CycleEvent], eval: &[P<SourceFile>], npm: &npm::Modules) -> Vec<HStmt> {
    let file = eval.last().unwrap().file_name();
    use crate::module_components::CycleEvent::{Commit, Enter};
    let local = |key| Var::Local(super::shared::shared_id(file, key));
    let cursor = local("evaluation cursor");
    let err = local("evaluation error");
    let saved = local("evaluation failure");
    let mut body = Vec::new();
    let mut catch = vec![HStmt::Let(saved, Some(e(EK::Array(vec![e(EK::Read(err))]))))];
    let mut begin = vec![0; steps.len()];
    let mut start = 0;
    for (i, &event) in events.iter().enumerate() {
        let (Enter { at, member } | Commit { at, member }) = event;
        if steps[member].kind == ModEvalKind::Once { continue; }
        if at > start {
            body.push(HStmt::Expr(e(EK::EvalMods(steps[start..at].to_vec()))));
            start = at;
        }
        let flag = Var::Module(steps[member].flag);
        let m = eval[member];
        let active = (npm.require_deps.contains_key(&m) && !npm.is_cjs(m)).then(|| Var::Module(active_id(m.file_name())));
        let next = i + 1;
        match event {
            Enter { .. } => {
                body.push(replay_failure(flag));
                if let Some(var) = active { body.push(assign(var, EK::Bool(true))); }
                begin[member] = next;
            }
            Commit { .. } => {
                let cmp = |op, n: usize| Box::new(e(EK::Bin(op, Box::new(e(EK::Read(cursor))), Box::new(e(EK::Num(n as f64))))));
                let pending = e(EK::Logical { and: true, a: cmp(BinOp::Ge, begin[member]), b: cmp(BinOp::Lt, next) });
                let mut unwind = vec![assign(flag, EK::Read(saved))];
                if let Some(var) = active {
                    body.push(assign(var, EK::Bool(false)));
                    unwind.push(assign(var, EK::Bool(false)));
                }
                catch.push(HStmt::If(pending, unwind, vec![]));
                // Nothing can throw between the commits of one component.
                if at == steps.len() || matches!(events.get(next), Some(Commit { at: end, member: m })
                    if *end == at && steps[*m].kind != ModEvalKind::Once)
                {
                    continue;
                }
            }
        }
        body.push(assign(cursor, EK::Num(next as f64)));
    }
    if start < steps.len() {
        body.push(HStmt::Expr(e(EK::EvalMods(steps[start..].to_vec()))));
    }
    catch.push(HStmt::Throw(e(EK::Read(err)), u32::MAX));
    vec![HStmt::Let(cursor, Some(e(EK::Num(0.0)))), HStmt::Try { body, catch: Some((Some(err), catch)), finally: None }]
}

/// `await` outside any function in `f` (top-level await).
pub(crate) fn has_top_level_await(n: P<Node>) -> bool {
    if matches!(n.kind(), Kind::FunctionDeclaration | Kind::FunctionExpression | Kind::ArrowFunction | Kind::MethodDeclaration | Kind::Constructor | Kind::GetAccessor | Kind::SetAccessor | Kind::ClassDeclaration | Kind::ClassExpression) {
        return false;
    }
    if n.kind() == Kind::AwaitExpression || (n.kind() == Kind::ForOfStatement && n.as_for_in_or_of_statement().await_modifier.is_some()) {
        return true;
    }
    let mut found = false;
    n.for_each_child(&mut |c| {
        found = found || has_top_level_await(c);
        found
    });
    found
}

impl Lower<'_> {
    fn meta_path(&self) -> String {
        let f = self.file.file_name();
        std::fs::canonicalize(f).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| f.to_string())
    }

    /// Expression hook for `import.meta`, its constant properties and `import.meta.resolve("m")`.
    pub(super) fn import_meta(&mut self, n: P<Node>) -> Res<Option<EK>> {
        match n.kind() {
            Kind::MetaProperty if is_import_meta(n) && self.npm.meta_object.contains(self.file.file_name()) => self.meta_object(n).map(Some),
            Kind::MetaProperty if is_import_meta(n) => self.err(n, "import.meta as a value here"),
            // (the module uses the object itself: its members are ordinary properties)
            Kind::PropertyAccessExpression if self.npm.meta_object.contains(self.file.file_name()) => Ok(None),
            Kind::PropertyAccessExpression if is_import_meta(n.as_property_access_expression().expression) => {
                let name = n.as_property_access_expression().name.text();
                if name == "main" && !self.npm.is_cjs(self.file) {
                    return Ok(Some(EK::Bool(self.file.file_name() == self.npm.entry)));
                }
                let path = self.meta_path();
                Ok(Some(match name {
                    "url" => EK::Str(file_url(&path)),
                    "filename" => EK::Str(path),
                    "dirname" => EK::Str(path.rsplit_once('/').map(|(d, _)| if d.is_empty() { "/" } else { d }).unwrap_or(".").to_string()),
                    "resolve" => return self.err(n, "import.meta.resolve other than called with a string literal"),
                    other => return self.err(n, &format!("import.meta.{other}")),
                }))
            }
            Kind::CallExpression if n.as_call_expression().expression.kind() == Kind::ImportKeyword => self.dyn_import(n).map(Some),
            Kind::CallExpression => {
                let c = n.as_call_expression();
                let callee = c.expression;
                if callee.kind() != Kind::PropertyAccessExpression || !is_import_meta(callee.as_property_access_expression().expression) || callee.as_property_access_expression().name.text() != "resolve" {
                    return Ok(None);
                }
                // An alias may have replaced or deleted the method, even for
                // a literal argument. Dispatch through the actual object.
                if self.npm.meta_object.contains(self.file.file_name()) {
                    return Ok(None);
                }
                let args = c.arguments.nodes();
                if args.len() == 1 && !matches!(args[0].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) {
                    return self.computed_meta_resolve(n, args[0]).map(Some);
                }
                if args.len() != 1 {
                    return self.err(n, "import.meta.resolve other than called with one argument");
                }
                let spec = args[0].text();
                if let Some(b) = nodelib::builtin_name(spec) {
                    return Ok(Some(EK::Str(format!("node:{b}"))));
                }
                let path = self.meta_path();
                let dir = std::path::Path::new(&path).parent().unwrap_or(std::path::Path::new("/")).to_path_buf();
                match resolve::resolve(&resolve::OsFs, &dir, spec, resolve::Kind::Import) {
                    Ok(p) => Ok(Some(EK::Str(file_url(&p.to_string_lossy())))),
                    // Node throws ERR_MODULE_NOT_FOUND / ERR_PACKAGE_PATH_NOT_EXPORTED at run time
                    Err(e) => self.err(n, &format!("import.meta.resolve(\"{spec}\") ({})", e.0)),
                }
            }
            _ => Ok(None),
        }
    }

    /// lower_module: a module in `npm.guarded` runs its body once — `undefined` (not run) → `false` (running) → `true`
    /// (done) or [reason] (failed), whether startup, require() or import() runs it first.
    /// A CommonJS node guards its ES-module evaluation (load + export snapshot).
    pub(super) fn guard_init(&mut self, m: &mut Module) {
        let file = self.file.file_name().to_string();
        if !self.npm.guarded.contains(&file) {
            return;
        }
        if has_links(&self.npm, self.file) {
            m.funcs.push(link_check(&self.npm, self.file));
        }
        let flag = Var::Module(dyn_flag_id(&file));
        let err = self.tmp(self.file.as_node(), "module initialization error");
        let wrap = |body: &mut Vec<HStmt>| {
            let started = e(EK::Bin(BinOp::StrictNe, Box::new(e(EK::Read(flag))), Box::new(e(EK::Undef))));
            let catch = vec![assign(flag, EK::Array(vec![e(EK::Read(err))])), HStmt::Throw(e(EK::Read(err)), u32::MAX)];
            *body = vec![
                HStmt::If(started, vec![replay_failure(flag), HStmt::Return(None)], vec![]),
                assign(flag, EK::Bool(false)),
                HStmt::Try { body: std::mem::take(body), catch: Some((Some(err), catch)), finally: None },
                assign(flag, EK::Bool(true)),
            ];
        };
        if self.npm.is_cjs(self.file) {
            let id = super::cjs::esm_id(&file);
            if let Some(f) = m.funcs.iter_mut().find(|f| f.id == id) {
                wrap(&mut f.body);
            }
        } else {
            wrap(&mut m.init);
        }
    }

    /// Run the modules of `eval` that have not run (each once, through its "evaluated" flag), in order.
    /// Emitted as data-driven `EK::EvalMods` runs (rt/tsn2_exc.h `tsn2_eval_mods`) rather than per-module
    /// try/catch wrapper functions and O(N²) unrolled init calls (docs/REPORT-v2size.md §11).
    fn eval_graph(&mut self, n: P<Node>, what: &str, eval: &[P<SourceFile>]) -> Res<Vec<HStmt>> {
        let mut steps = Vec::with_capacity(eval.len());
        for &m in eval {
            if has_top_level_await(m.as_node()) {
                return self.err(n, &format!("{what} of a module graph with top-level await ({})", m.file_name()));
            }
            let flag = dyn_flag_id(m.file_name());
            let func = if self.npm.is_cjs(m) { super::cjs::esm_id(m.file_name()) } else { init_id(m.file_name()) };
            let kind = if self.npm.guarded.contains(m.file_name()) {
                ModEvalKind::Guarded
            } else if !nodelib::is_lib_file(m) {
                ModEvalKind::Cached
            } else {
                ModEvalKind::Once
            };
            steps.push(ModStep { flag, func, kind });
        }
        if steps.is_empty() {
            Ok(vec![])
        } else if let Some(events) = self.npm.cycle_events.get(eval) {
            Ok(guarded_eval(&steps, events, eval, &self.npm))
        } else {
            Ok(vec![HStmt::Expr(e(EK::EvalMods(steps)))])
        }
    }

    /// Synchronous require(ESM) returns the namespace after evaluating
    /// dependencies not already initialized by this or another walk.
    pub(super) fn require_esm(&mut self, n: P<Node>, spec: &str) -> Res<EK> {
        let key = (self.file.file_name().to_string(), npm::require_key(spec));
        let (target, eval) = match self.npm.dynamic.get(&key) {
            Some(Ok(npm::Dyn::Module { target, eval })) => (*target, eval.clone()),
            Some(Err(m)) => return self.err(n, &format!("require(\"{spec}\") of an ES module ({m})")),
            _ => return self.err(n, &format!("require(\"{spec}\") of an ES module (not in the module map)")),
        };
        let file = target.file_name();
        let load = self.shared(file, "require evaluation", vec![], |l| {
            let flag = Var::Module(dyn_flag_id(file));
            let mut run = vec![
                replay_failure(flag),
                HStmt::If(e(EK::Read(flag)), vec![HStmt::Return(None)], vec![]),
            ];
            // Fail linking before running any dependency or installing
            // a failure handler. The caller can catch this and continue.
            if has_links(&l.npm, target) {
                let msg = Var::Local(super::shared::shared_id(file, "require link message"));
                let check = e(EK::Call(Callee::Func(link_id(file)), vec![e(EK::Object(vec![]))]));
                run.push(HStmt::Let(msg, Some(check)));
                run.push(HStmt::If(e(EK::Read(msg)), vec![HStmt::Return(Some(e(EK::Read(msg))))], vec![]));
            }
            run.extend(l.eval_graph(n, &format!("require(\"{spec}\")"), &eval)?);
            Ok(run)
        })?;
        let active = e(EK::Read(Var::Module(active_id(file))));
        let direct = format!("Cannot require() ES Module {file} in a cycle. (from {}) \
            A cycle involving require(esm) is not allowed to maintain invariants mandated by the ECMAScript specification. \
            Try making at least part of the dependency in the graph lazily loaded.", self.file.file_name());
        let call = e(EK::Call(Callee::Func(load), vec![]));
        let result = e(EK::Cond(Box::new(active), Box::new(e(EK::Str(direct))), Box::new(call)));
        let msg = self.tmp(n, "require cycle");
        let code = (Key::Name("code".into()), e(EK::Str("ERR_REQUIRE_CYCLE_MODULE".into())));
        let fail = self.cjs_throw_message(n, e(EK::Read(msg)), vec![code]);
        let body = vec![HStmt::Let(msg, Some(result)), HStmt::If(e(EK::Read(msg)), vec![HStmt::Expr(e(fail))], vec![])];
        let value = match self.export_of(n, target, "module.exports")? {
            Some(_) => return self.err(n, &format!("require(\"{spec}\") of an ES module exporting \"module.exports\"")),
            None => self.require_ns_value(n, target)?,
        };
        Ok(EK::Block(body, Box::new(e(value))))
    }

    /// `import.meta.resolve(expr)` with a specifier computed at run time: delegates to `node:module`'s
    /// `__importMetaResolve(specifier, fromPath)` (built-ins, relative / absolute / URL specifiers, node_modules with
    /// `"import"` condition, throwing standard `ERR_MODULE_NOT_FOUND` / `ERR_PACKAGE_PATH_NOT_EXPORTED` when absent).
    fn computed_meta_resolve(&mut self, n: P<Node>, a: P<Node>) -> Res<EK> {
        let arg = self.expr(a)?;
        self.meta_resolve_of(n, arg)
    }

    /// The module's `import.meta` object (null prototype; `dirname`, `filename`, `main`, `resolve`, `url`), made by the
    /// first use.
    fn meta_object(&mut self, n: P<Node>) -> Res<EK> {
        let path = self.meta_path();
        let dir = path.rsplit_once('/').map(|(d, _)| if d.is_empty() { "/" } else { d }).unwrap_or(".").to_string();
        let file = self.file.file_name().to_string();
        let mk_id = |tag: &[u8]| {
            let mut h = crate::driver::Fnv::new();
            h.field(crate::hir::id_file(&file).as_bytes()).field(&crate::hir::identity::key(n).to_le_bytes()).field(tag);
            DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
        };
        let param = Var::Local(mk_id(b"<import.meta.resolve> specifier"));
        let body = vec![HStmt::Return(Some(e(self.meta_resolve_of(n, e(EK::Read(param)))?)))];
        let resolve = HFunc { id: mk_id(b"<import.meta.resolve>"), kind: FnKind::Arrow, inst_hint: 0, length: 1, name: "resolve".into(), params: vec![param], rest: false, body, captures: vec![], gk: super::GenKind::None };
        let var = Var::Module(meta_id(&file));
        let mut fill = vec![HStmt::Expr(e(EK::Assign(Place::Var(var), None, Box::new(e(EK::Call(Callee::Native("__tsn2_null_object".into(), 0), vec![]))))))];
        let main = file == self.npm.entry;
        for (k, v) in [("dirname", EK::Str(dir)), ("filename", EK::Str(path.clone())), ("main", EK::Bool(main)), ("resolve", EK::Func(Box::new(resolve))), ("url", EK::Str(file_url(&path)))] {
            fill.push(HStmt::Expr(e(EK::Assign(Place::Prop(Box::new(e(EK::Read(var))), Key::Name(k.into())), None, Box::new(e(v))))));
        }
        let unset = e(EK::Bin(BinOp::StrictEq, Box::new(e(EK::Read(var))), Box::new(e(EK::Undef))));
        Ok(EK::Block(vec![HStmt::If(unset, fill, vec![])], Box::new(e(EK::Read(var)))))
    }

    fn meta_resolve_of(&mut self, n: P<Node>, arg: HExpr) -> Res<EK> {
        if let Some(Ok(f)) = self.node.module("module")
            && let Some(d) = self.node_export(f, "__importMetaResolve")
        {
            let id = self.node_decl_id(n, d)?;
            return Ok(EK::Call(Callee::Func(id), vec![arg, e(EK::Str(self.meta_path()))]));
        }
        let at = crate::hir::identity::key(n);
        let mut h = crate::driver::Fnv::new();
        h.field(crate::hir::id_file(self.file.file_name()).as_bytes()).field(&at.to_le_bytes()).field(b"<import.meta.resolve(expr)>");
        let (s, r) = (Var::Local(DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))), Var::Local(DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0) ^ 1)));
        let mut stmts = vec![HStmt::Let(s, Some(e(EK::Bin(BinOp::Add, Box::new(e(EK::Str(String::new()))), Box::new(arg))))), HStmt::Let(r, Some(e(EK::Undef)))];
        let mut cases = Vec::new();
        for &b in nodelib::BUILTINS {
            let set = vec![HStmt::Expr(e(EK::Assign(Place::Var(r), None, Box::new(e(EK::Str(format!("node:{b}"))))))), HStmt::Break];
            if nodelib::builtin_name(b).is_some() {
                cases.push((Some(e(EK::Str(b.to_string()))), vec![]));
            }
            cases.push((Some(e(EK::Str(format!("node:{b}")))), set));
        }
        let what = e(EK::Bin(
            BinOp::Add,
            Box::new(e(EK::Bin(BinOp::Add, Box::new(e(EK::Str("import.meta.resolve(\"".into()))), Box::new(e(EK::Read(s)))))),
            Box::new(e(EK::Str("\"), a specifier computed at run time that is not a built-in module (Node's resolution at run time)".into()))),
        ));
        cases.push((None, vec![HStmt::Expr(e(EK::Call(Callee::Native("__tsn2_unsupported".into(), 1), vec![what])))]));
        stmts.push(HStmt::Switch { disc: e(EK::Read(s)), cases });
        Ok(EK::Block(stmts, Box::new(e(EK::Read(r)))))
    }

    // A resolution failure used to return a rejected promise from the literal import
    // job. Preserve its two forwarding turns (thenable job, rejection reaction)
    // for both spellings, without looking up mutable Promise methods. Construct
    // the error at resolution time and keep it across the suspensions.
    fn import_failure(&mut self, n: P<Node>, err: HExpr) -> Vec<HStmt> {
        let reason = self.tmp(n, "import failure");
        let turn = || HStmt::Expr(e(EK::Await(Box::new(e(EK::Undef)))));
        vec![HStmt::Let(reason, Some(err)), turn(), turn(), HStmt::Throw(e(EK::Read(reason)), self.loc(n))]
    }

    /// Computed import(), specifier `s` matched no module of the program: when it names a file path that provably does not
    /// exist (an absolute path, `./x` without other dot segments, a `file://` URL; no characters URL escaping would
    /// change), Node's ERR_MODULE_NOT_FOUND (thrown in the job: the promise rejects). Otherwise nothing (the caller stops).
    fn import_not_found(&mut self, n: P<Node>, s: Var, p: DeclId) -> Vec<HStmt> {
        let p = Var::Local(p);
        let rd = |v: Var| e(EK::Read(v));
        let str_ = |x: &str| e(EK::Str(x.into()));
        let meth = |o: HExpr, m: &str, args: Vec<HExpr>| e(EK::Call(Callee::Method(Box::new(o), Key::Name(m.into())), args));
        let bin = |op: BinOp, a: HExpr, b: HExpr| e(EK::Bin(op, Box::new(a), Box::new(b)));
        let dir = self.file.file_name().rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
        let set = |v: HExpr| HStmt::Expr(e(EK::Assign(Place::Var(p), None, Box::new(v))));
        let mut out = vec![HStmt::Let(p, Some(e(EK::Undef)))];
        // p = the path s names
        out.push(HStmt::If(meth(rd(s), "startsWith", vec![str_("file:///")]), vec![set(meth(rd(s), "slice", vec![e(EK::Num(7.0))]))], vec![
            HStmt::If(meth(rd(s), "startsWith", vec![str_("/")]), vec![set(rd(s))], vec![
                HStmt::If(meth(rd(s), "startsWith", vec![str_("./")]), vec![set(bin(BinOp::Add, str_(&format!("{dir}/")), meth(rd(s), "slice", vec![e(EK::Num(2.0))])))], vec![]),
            ]),
        ]));
        // only a plain path: no dot segments, nothing URL escaping changes
        let mut plain = bin(BinOp::StrictNe, rd(p), e(EK::Undef));
        for bad in ["/./", "/../", "#", "?", "//"] {
            plain = e(EK::Cond(Box::new(plain), Box::new(e(EK::Unary(UnOp::Not, Box::new(meth(rd(p), "includes", vec![str_(bad)]))))), Box::new(e(EK::Bool(false)))));
        }
        let ends = |x: &str| meth(rd(p), "endsWith", vec![str_(x)]);
        let dot_end = e(EK::Cond(Box::new(ends("/.")), Box::new(e(EK::Bool(true))), Box::new(ends("/.."))));
        let not_dot_end = e(EK::Unary(UnOp::Not, Box::new(dot_end)));
        plain = e(EK::Cond(Box::new(plain), Box::new(not_dot_end), Box::new(e(EK::Bool(false)))));
        let enc = e(EK::Call(Callee::Value(Box::new(e(EK::Global("encodeURI".into())))), vec![rd(p)]));
        plain = e(EK::Cond(Box::new(plain), Box::new(bin(BinOp::StrictEq, enc, rd(p))), Box::new(e(EK::Bool(false)))));
        let exists = e(EK::Call(Callee::Native("__tsn2_fs_access_ok".into(), 2), vec![rd(p), e(EK::Num(0.0))]));
        let missing = e(EK::Cond(Box::new(plain), Box::new(e(EK::Unary(UnOp::Not, Box::new(exists)))), Box::new(e(EK::Bool(false)))));
        let msg = bin(BinOp::Add, bin(BinOp::Add, str_("Cannot find module '"), rd(p)), str_(&format!("' imported from {}", self.file.file_name())));
        let err = e(EK::New(Box::new(e(EK::Global("Error".into()))), vec![msg], "Error".into()));
        let props = vec![(Key::Name("code".into()), str_("ERR_MODULE_NOT_FOUND")), (Key::Name("url".into()), bin(BinOp::Add, str_("file://"), rd(p)))];
        let err = e(EK::Call(Callee::Method(Box::new(e(EK::Global("Object".into()))), Key::Name("assign".into())), vec![err, e(EK::Object(props))]));
        out.push(HStmt::If(missing, self.import_failure(n, err), vec![]));
        out
    }

    /// `import(expr)` calls an async function with the argument's value. Argument evaluation
    /// stays in the caller (a throw escapes). The function converts that value before its first
    /// suspension (a throw rejects), then looks up the resulting string in the module table.
    fn computed_import(&mut self, n: P<Node>) -> Res<EK> {
        let arg = self.expr(n.as_call_expression().arguments.nodes()[0])?;
        let at = crate::hir::identity::key(n);
        let fname = self.file.file_name().to_string();
        let mk_id = |tag: &[u8]| {
            let mut h = crate::driver::Fnv::new();
            h.field(crate::hir::id_file(&fname).as_bytes()).field(&at.to_le_bytes()).field(tag);
            DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
        };
        let id = mk_id(b"<import(expr)>");
        let param = Var::Local(mk_id(b"<import(expr) value>"));
        let s = Var::Local(mk_id(b"<import(expr) specifier>"));
        let mut body = Vec::new();
        // a built-in module of the program: one table (it belongs to the first of them)
        if let Some((_, npm::Dyn::Module { target, .. })) = self.npm.computed.first().cloned() {
            let file = target.file_name().to_string();
            let spec = Var::Local(super::shared::shared_id(&file, "import(expr) specifier"));
            let id = self.shared(&file, "import(expr)", vec![spec], |l| {
                let mut cases = Vec::new();
                for (b, d) in l.npm.computed.clone() {
                    let npm::Dyn::Module { target, eval } = d else { continue };
                    let mut run = l.eval_graph(n, "import()", &eval)?;
                    let ns = l.module_ns_value(n, target)?;
                    run.push(HStmt::Return(Some(e(ns))));
                    if nodelib::builtin_name(b).is_some() {
                        cases.push((Some(e(EK::Str(b.to_string()))), vec![]));
                    }
                    cases.push((Some(e(EK::Str(format!("node:{b}")))), run));
                }
                Ok(vec![HStmt::Switch { disc: e(EK::Read(spec)), cases }, HStmt::Return(Some(e(EK::Undef)))])
            })?;
            let r = Var::Local(mk_id(b"<import(expr) built-in>"));
            body.push(HStmt::Let(r, Some(e(EK::Call(Callee::Func(id), vec![e(EK::Read(s))])))));
            body.push(HStmt::If(e(EK::Bin(BinOp::StrictNe, Box::new(e(EK::Read(r))), Box::new(e(EK::Undef)))), vec![HStmt::Return(Some(e(EK::Read(r))))], vec![]));
        }
        let mut cases = Vec::new();
        // the program's modules this file's string literals name (mod.rs), by every string that loads them here
        let files = self.npm.computed_files.get(self.file.file_name()).cloned().unwrap_or_default();
        for (keys, d) in files {
            let npm::Dyn::Module { target, eval } = d else { continue };
            let mut run = self.eval_graph(n, "import()", &eval)?;
            let ns = self.module_ns_value(n, target)?;
            run.push(HStmt::Return(Some(e(ns))));
            let last = keys.len() - 1;
            for (i, k) in keys.into_iter().enumerate() {
                cases.push((Some(e(EK::Str(k))), if i == last { std::mem::take(&mut run) } else { vec![] }));
            }
        }
        body.push(HStmt::Switch { disc: e(EK::Read(s)), cases });
        let pid = mk_id(b"<import(expr) path>");
        body.extend(self.import_not_found(n, s, pid));
        let what = e(EK::Bin(
            BinOp::Add,
            Box::new(e(EK::Bin(BinOp::Add, Box::new(e(EK::Str("import() of \"".into()))), Box::new(e(EK::Read(s)))))),
            Box::new(e(EK::Str("\", a specifier computed at run time that names no module of the program (no module loader at run time)".into()))),
        ));
        body.push(HStmt::Expr(e(EK::Call(Callee::Native("__tsn2_unsupported".into(), 1), vec![what]))));
        body.push(HStmt::Return(Some(e(EK::Undef))));
        Ok(import_job(id, Some((arg, param, s)), body))
    }

    /// `import("lit")` (see the module comment).
    fn dyn_import(&mut self, n: P<Node>) -> Res<EK> {
        let Some(a) = npm::dynamic_spec(n) else {
            if n.as_call_expression().arguments.nodes().len() == 1 {
                return self.computed_import(n);
            }
            return self.err(n, "import() with an options argument");
        };
        let spec = a.text().to_string();
        let key = (self.file.file_name().to_string(), spec.clone());
        let d = match self.npm.dynamic.get(&key) {
            Some(Ok(d)) => d.clone(),
            Some(Err(m)) => return self.err(n, &format!("import(\"{spec}\") ({m})")),
            None => return self.err(n, &format!("import(\"{spec}\") (not in the module map)")),
        };
        let at = crate::hir::identity::key(n);
        let mut h = crate::driver::Fnv::new();
        h.field(crate::hir::id_file(self.file.file_name()).as_bytes()).field(&at.to_le_bytes()).field(b"<import()>");
        let id = DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0));
        let body = match d {
            npm::Dyn::UnknownBuiltin => {
                // Node: Error [ERR_UNKNOWN_BUILTIN_MODULE]: No such built-in module: node:x
                let err = e(EK::New(Box::new(e(EK::Global("Error".into()))), vec![e(EK::Str(format!("No such built-in module: {spec}")))], "Error".into()));
                let err = e(EK::Call(Callee::Method(Box::new(e(EK::Global("Object".into()))), Key::Name("assign".into())), vec![err, e(EK::Object(vec![(Key::Name("code".into()), e(EK::Str("ERR_UNKNOWN_BUILTIN_MODULE".into())))]))]));
                self.import_failure(n, err)
            }
            npm::Dyn::NotFound(path) => {
                // Node: Error [ERR_MODULE_NOT_FOUND]: Cannot find module '<path>' imported from <importer> { code, url }
                let msg = format!("Cannot find module '{path}' imported from {}", self.file.file_name());
                let err = e(EK::New(Box::new(e(EK::Global("Error".into()))), vec![e(EK::Str(msg))], "Error".into()));
                let props = vec![(Key::Name("code".into()), e(EK::Str("ERR_MODULE_NOT_FOUND".into()))), (Key::Name("url".into()), e(EK::Str(file_url(&path))))];
                let err = e(EK::Call(Callee::Method(Box::new(e(EK::Global("Object".into()))), Key::Name("assign".into())), vec![err, e(EK::Object(props))]));
                self.import_failure(n, err)
            }
            npm::Dyn::PackageNotFound(name) => {
                // Node: Error [ERR_MODULE_NOT_FOUND]: Cannot find package '<name>' imported from <importer> { code }
                let msg = format!("Cannot find package '{name}' imported from {}", self.file.file_name());
                let err = e(EK::New(Box::new(e(EK::Global("Error".into()))), vec![e(EK::Str(msg))], "Error".into()));
                let props = vec![(Key::Name("code".into()), e(EK::Str("ERR_MODULE_NOT_FOUND".into())))];
                let err = e(EK::Call(Callee::Method(Box::new(e(EK::Global("Object".into()))), Key::Name("assign".into())), vec![err, e(EK::Object(props))]));
                self.import_failure(n, err)
            }
            npm::Dyn::Refused(file) => {
                let what = format!("import(\"{spec}\") of a module graph with top-level await ({file})");
                vec![HStmt::Expr(e(EK::Call(Callee::Native("__tsn2_unsupported".into(), 1), vec![e(EK::Str(what))])))]
            }
            npm::Dyn::Module { target, eval } => {
                let file = target.file_name().to_string();
                let load = self.shared(&file, "import", vec![], |l| {
                    let mut body = l.eval_graph(n, &format!("import(\"{spec}\")"), &eval)?;
                    let ns = l.module_ns_value(n, target)?;
                    body.push(HStmt::Return(Some(e(ns))));
                    Ok(body)
                })?;
                vec![HStmt::Return(Some(e(EK::Call(Callee::Func(load), vec![]))))]
            }
        };
        Ok(import_job(id, None, body))
    }
}
