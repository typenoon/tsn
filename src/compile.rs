//! tsn compiler pipeline (docs/architecture-v2.md, docs/design-v2-ir.md). HIR → MIR → LIR → C.
use super::{
    acccount, audit, collect, emit_c, fncount, gaps, gaps_stub, hints, hir, lir_opt, modeval, nodelib, npm, predict, resolve,
    units, wasm,
};

use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_checker::Checker;
use tsrs_compiler::Program;
use tsrs_core::P;

/// Reject explicit `TSN_V2=0` (V1 has been removed); accept unset or `TSN_V2=1` harmlessly.
pub fn check_env() -> Result<(), &'static str> {
    if std::env::var_os("TSN_V2").is_some_and(|v| v == "0") {
        return Err("tsn: V1 has been removed; TSN_V2=0 is no longer supported");
    }
    Ok(())
}

// Keep the resolved static dependencies, including implicit global providers.
// Each walk has its own postorder, but a source has the same dependencies in
// every walk. A dynamic import or require starts a new walk, not a static edge.
type StaticDeps = rustc_hash::FxHashMap<P<SourceFile>, Vec<(P<SourceFile>, Option<P<Node>>)>>;

/// One depth-first postorder from several roots evaluated in turn.
fn module_order_roots(c: &mut Checker, roots: &[P<SourceFile>], lib: &nodelib::Lib, npm: &npm::Modules, deps: &mut StaticDeps) -> Result<Vec<P<SourceFile>>, String> {
    struct W<'a> {
        seen: rustc_hash::FxHashSet<P<SourceFile>>,
        out: Vec<P<SourceFile>>,
        path: Vec<P<SourceFile>>,
        deps: &'a mut StaticDeps,
        /// the lowest path position a back edge reached since it was last reset (global-provider cycles, below)
        low: usize,
    }
    fn step(c: &mut Checker, t: P<SourceFile>, w: &mut W, lib: &nodelib::Lib, npm: &npm::Modules) -> Result<(), String> {
        if !w.seen.contains(&t) {
            return visit(c, t, w, lib, npm);
        }
        if let Some(i) = w.path.iter().position(|x| *x == t) {
            w.low = w.low.min(i);
        }
        Ok(())
    }
    fn visit(c: &mut Checker, f: P<SourceFile>, w: &mut W, lib: &nodelib::Lib, npm: &npm::Modules) -> Result<(), String> {
        w.seen.insert(f);
        w.path.push(f);
        let mut edges = (!w.deps.contains_key(&f)).then(Vec::new);
        // the globals it reads that a built-in module provides (Uint8Array, Buffer, URL…): each provider is a dependency,
        // as if imported first. A provider on the current path is a cycle: allowed when every read waits for a call,
        // an error when one runs at module init (the global would not exist yet)
        for (g, p, init) in nodelib::global_reads(c, lib, f) {
            if let Some(row) = &mut edges { row.push((p, None)); }
            let n = w.path.len();
            let on_path = w.path.iter().position(|x| *x == p);
            // the provider (or a module it imports, e.g. the one that really defines the global) is still being
            // evaluated on the current path: it cannot have run when `f` runs
            let low = match on_path {
                Some(i) => Some(i),
                None if !w.seen.contains(&p) => {
                    let save = std::mem::replace(&mut w.low, usize::MAX);
                    visit(c, p, w, lib, npm)?;
                    let low = w.low;
                    w.low = save.min(low);
                    (low < n).then_some(low)
                }
                None => None,
            };
            if let (Some(i), true) = (low, init) {
                let cycle: Vec<&str> = w.path[i..].iter().map(|m| m.file_name()).collect();
                return Err(format!(
                    "v2: module init cycle: {} reads the global {g} when it is evaluated, but {g}'s module {} imports (directly or not) a module still being evaluated: {} -> {}",
                    f.file_name(),
                    p.file_name(),
                    cycle.join(" -> "),
                    p.file_name()
                ));
            }
        }
        for &s in f.as_node().statements() {
            let spec = match s.kind() {
                Kind::ImportDeclaration if !s.as_import_declaration().import_clause().is_some_and(|c| c.is_type_only()) => s.as_import_declaration().module_specifier(),
                Kind::ExportDeclaration if !s.as_export_declaration().is_type_only() => match s.as_export_declaration().module_specifier() {
                    Some(m) => m,
                    None => continue,
                },
                _ => continue,
            };
            let target = match import_target(c, lib, npm, f, spec, false) {
                Ok(Some(ImportTarget::Builtin(t) | ImportTarget::Checker(t))) => Ok(Some(t)),
                Ok(Some(ImportTarget::Npm(npm::Target::Json(_) | npm::Target::Text(_)))) => Ok(None),
                Ok(Some(ImportTarget::Npm(t))) => t.source().map(Some).ok_or_else(|| {
                    format!("{}: v2: an import of the non-source module \"{}\" not supported yet", f.file_name(), spec.text())
                }),
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };
            let t = match target {
                Ok(Some(t)) => t,
                Ok(None) => continue,
                Err(e) => {
                    collect::recover(Err(e))?;
                    continue;
                }
            };
            if let Some(row) = &mut edges { row.push((t, Some(spec))); }
            step(c, t, w, lib, npm)?;
        }
        if let Some(row) = edges { w.deps.insert(f, row); }
        w.path.pop();
        w.out.push(f);
        Ok(())
    }
    let mut w = W { seen: Default::default(), out: Vec::new(), path: Vec::new(), deps, low: usize::MAX };
    for &r in roots {
        if !w.seen.contains(&r) {
            visit(c, r, &mut w, lib, npm)?;
        }
    }
    Ok(w.out)
}

/// The explicit edge selected before asset lowering or evaluation ordering.
pub(crate) enum ImportTarget {
    Builtin(P<SourceFile>),
    Npm(npm::Target),
    Checker(P<SourceFile>),
}

/// None defers an unknown dynamic `node:` import to runtime.
pub(crate) fn import_target(c: &mut Checker, lib: &nodelib::Lib, npm: &npm::Modules, f: P<SourceFile>, spec: P<Node>, dynamic: bool) -> Result<Option<ImportTarget>, String> {
    let text = spec.text();
    let runtime_error = |e| if dynamic { e } else { format!("{}: {e}", f.file_name()) };
    if let Some(m) = lib.module(text) {
        return m.map(|t| Some(ImportTarget::Builtin(t))).map_err(runtime_error);
    }
    if dynamic && text.starts_with("node:") {
        return Ok(None);
    }
    if let Some(m) = npm.imported(f.file_name(), text, dynamic) {
        return m.map(|t| Some(ImportTarget::Npm(t))).map_err(runtime_error);
    }
    let prefix = || if dynamic { String::new() } else { format!("{}: ", f.file_name()) };
    match crate::snapshot::checker_source(c, spec) {
        None => Err(format!("{}v2: cannot find module \"{text}\"", prefix())),
        Some(Some(t)) if !dynamic || !t.is_declaration_file() => Ok(Some(ImportTarget::Checker(t))),
        _ => Err(format!("{}v2: module \"{text}\" is not a source file", prefix())),
    }
}

/// What dynamic `import(lit)` loads after checking the selected edge.
fn dynamic_target(c: &mut Checker, lib: &nodelib::Lib, npm: &npm::Modules, f: P<SourceFile>, a: P<Node>) -> Result<Option<P<SourceFile>>, String> {
    match import_target(c, lib, npm, f, a, true)? {
        Some(ImportTarget::Builtin(t) | ImportTarget::Checker(t)) => Ok(Some(t)),
        Some(ImportTarget::Npm(npm::Target::Json(_))) => Err("a dynamic import of a JSON module".into()),
        Some(ImportTarget::Npm(npm::Target::Text(_))) => Err("a dynamic import of a text module".into()),
        Some(ImportTarget::Npm(t)) => Ok(t.source()),
        None => Ok(None),
    }
}

struct PreparedHir {
    order: Vec<P<SourceFile>>,
    all: Vec<P<SourceFile>>,
    npm: std::sync::Arc<npm::Modules>,
    exposed: rustc_hash::FxHashSet<String>,
    siblings: rustc_hash::FxHashSet<String>,
    mods: Vec<hir::Module>,
    roots: predict::Roots,
    refused: Option<String>,
    opts: predict::Opts,
    hint_files: hints::Hints,
    pool: rayon::ThreadPool,
}

fn prepare_hir(c: &mut Checker, entry: P<SourceFile>, program: &Program, check: bool, api: Option<&crate::embed_sig::Api>) -> Result<PreparedHir, String> {
    let files = program.source_files();
    collect::install_panic_capture();
    let mut lib = nodelib::Lib::new(files);
    let mut npm = npm::Modules::new(c, program);
    if let Some(dir) = std::env::var_os("TSN_MODULE_GRAPH_DIR") {
        crate::module_graph::write_reference(std::path::Path::new(&dir), c, files, &lib, &npm).map_err(|e| e.to_string())?;
    }
    npm.entry = entry.file_name().to_string();
    let mut deps = StaticDeps::default();
    let program = module_order_roots(c, &[entry], &lib, &npm, &mut deps)?;
    // first, like Node's bootstrap: the modules implementing a global the program uses (`process`), then the built-in
    // modules CommonJS files require(); one module order from these roots and the entry, so each module still runs after
    // its dependencies, the global providers it reads included (module_order_roots)
    // (the generated node:vm module's free names are its contexts': the globals it needs are vmscripts::globals)
    let extra: Vec<P<SourceFile>> = files.iter().copied().filter(|f| !f.is_declaration_file() && !nodelib::is_lib_file(*f) && !crate::vmscripts::is_script_file(f.file_name())).collect();
    lib.replaced = std::sync::Arc::new(hir::gwrite::replaced(&extra));
    let vm = files.iter().copied().find(|f| crate::vmscripts::is_script_file(f.file_name()));
    let vm_globals = vm.map_or(Vec::new(), |f| crate::vmscripts::globals(c, f));
    let mut roots = nodelib::global_roots(c, &lib, &program, &extra, &vm_globals)?;
    if api.is_some_and(|api| api.needs_views()) {
        let &bytes = lib.files.get("internal/bytes").ok_or("tsn: typed array library unavailable")?;
        if !roots.contains(&bytes) {
            roots.push(bytes);
        }
    }
    let js: Vec<P<SourceFile>> = files.iter().copied().filter(|f| npm.is_cjs(*f)).collect();
    let mut req = npm::required_builtins(&js);
    req.extend(npm::created_require_builtins(&extra));
    req.extend(npm::cts_builtins(c, &extra));
    if !npm.resolver_value.is_empty() || extra.iter().any(|&f| npm::uses_runtime_meta_resolve(f)) {
        req.push("module");
    }
    for b in req {
        // (the `node:` form: `sea`, `sqlite`, `test` are built-in names only with it)
        if let Some(Ok(f)) = lib.module(&format!("node:{b}"))
            && !roots.contains(&f)
        {
            roots.push(f);
        }
    }
    // node:vm's compiled scripts are registered before the program runs
    roots.extend(vm);
    roots.push(entry);
    let order = module_order_roots(c, &roots, &lib, &npm, &mut deps)?;
    crate::prof::mark("v2: module order");
    // CommonJS files loaded only by require(), and modules loaded only by dynamic import(): compiled, but run by their
    // callers, not in module order
    let mut all = order.clone();
    let mut dynamic = rustc_hash::FxHashMap::default();
    let mut computed: Option<Vec<(&'static str, npm::Dyn)>> = None;
    let mut guarded = rustc_hash::FxHashSet::default();
    let mut computed_files = rustc_hash::FxHashMap::default();
    let mut i = 0;
    while i < all.len() {
        let f = all[i];
        i += 1;
        for a in npm::dynamic_specs(f) {
            let key = (f.file_name().to_string(), a.text().to_string());
            if dynamic.contains_key(&key) {
                continue;
            }
            let d = match dynamic_target(c, &lib, &npm, f, a) {
                Ok(Some(t)) => 'd: {
                    let eval: Vec<P<SourceFile>> = module_order_roots(c, &[t], &lib, &npm, &mut deps)?.into_iter().filter(|m| !order.contains(m)).collect();
                    // (a module with top-level await in the graph to run: refused where the import() runs, hir_meta.rs)
                    if let Some(m) = eval.iter().find(|m| !npm.is_cjs(**m) && hir::has_top_level_await(m.as_node())) {
                        break 'd Ok(npm::Dyn::Refused(m.file_name().to_string()));
                    }
                    for &m in &eval {
                        if !all.contains(&m) {
                            all.push(m);
                        }
                    }
                    Ok(npm::Dyn::Module { target: t, eval })
                }
                Ok(None) => Ok(npm::Dyn::UnknownBuiltin),
                Err(e) => npm::dyn_not_found(f, a.text()).ok_or(e),
            };
            dynamic.insert(key, d);
        }
        // import(expr) with a computed specifier: the built-in modules the program has can be loaded (hir_meta.rs)
        if computed.is_none() && npm::has_computed_import(f) {
            let mut names: Vec<(&'static str, P<SourceFile>)> = lib.files.iter().filter_map(|(k, v)| nodelib::builtin_name(&format!("node:{k}")).map(|b| (b, *v))).collect();
            names.sort_by(|a, b| a.0.cmp(b.0));
            names.dedup_by(|a, b| a.0 == b.0);
            let mut table = Vec::new();
            for (b, t) in names {
                let eval: Vec<P<SourceFile>> = module_order_roots(c, &[t], &lib, &npm, &mut deps)?.into_iter().filter(|m| !order.contains(m)).collect();
                for &m in &eval {
                    if !all.contains(&m) {
                        all.push(m);
                    }
                }
                table.push((b, npm::Dyn::Module { target: t, eval }));
            }
            computed = Some(table);
        }
        // ... and the program's modules its string literals name
        if npm::has_computed_import(f) && !computed_files.contains_key(f.file_name()) {
            let dir = std::path::Path::new(f.file_name()).parent().unwrap_or(std::path::Path::new("/")).to_path_buf();
            let mut table: Vec<(Vec<String>, npm::Dyn)> = Vec::new();
            for spec in npm::string_specs(f) {
                if nodelib::builtin_name(&spec).is_some() || spec.starts_with("node:") {
                    continue;
                }
                // Only plain file spellings are safe to normalize. A directory suffix, a URL
                // escape or even a query like "?/../dep.ts" can otherwise alias a different file.
                if spec.starts_with("//") || spec.contains(['?', '#', '%', '\\']) || matches!(spec.rsplit('/').next(), Some("" | "." | "..")) {
                    continue;
                }
                let path = if resolve::is_path_spec(&spec) {
                    resolve::normalize(&dir.join(&spec))
                } else if spec.contains(':') {
                    continue;
                } else {
                    match resolve::resolve(&resolve::OsFs, &dir, &spec, resolve::Kind::Import) {
                        Ok(p) => p,
                        Err(_) => continue,
                    }
                };
                let real = std::fs::canonicalize(&path).unwrap_or(path.clone());
                let (p, r) = (path.to_string_lossy().to_string(), real.to_string_lossy().to_string());
                let Some(t) = files.iter().copied().find(|x| (x.file_name() == p || x.file_name() == r) && !x.is_declaration_file() && !nodelib::is_lib_file(*x)) else { continue };
                // Dispatch compares the original strings. Share one evaluation plan per target,
                // but keep all its spellings, even when a type mentions another spelling first.
                if let Some((keys, _)) = table.iter_mut().find(|(_, d)| matches!(d, npm::Dyn::Module { target, .. } if *target == t)) {
                    if !keys.contains(&spec) {
                        keys.push(spec);
                    }
                    continue;
                }
                let eval: Vec<P<SourceFile>> = module_order_roots(c, &[t], &lib, &npm, &mut deps)?.into_iter().filter(|m| !order.contains(m)).collect();
                for &m in &eval {
                    if !all.contains(&m) {
                        all.push(m);
                    }
                }
                let mut keys = vec![spec.clone(), t.file_name().to_string(), hir::meta_file_url(t.file_name())];
                keys.dedup();
                table.push((keys, npm::Dyn::Module { target: t, eval }));
            }
            computed_files.insert(f.file_name().to_string(), table);
        }
        if !npm.is_cjs(f) {
            continue;
        }
        for (spec, kind) in npm::specifiers(f) {
            if kind == resolve::Kind::Require
                && let Some(Ok(npm::Target::Cjs(t))) = npm.required(f.file_name(), spec.text())
                && !all.contains(&t)
            {
                all.push(t);
            }
            // require(ESM) starts its own walk, possibly during startup.
            if kind == resolve::Kind::Require
                && let Some(Ok(npm::Target::Esm(t))) = npm.required(f.file_name(), spec.text())
            {
                let key = (f.file_name().to_string(), npm::require_key(spec.text()));
                if dynamic.contains_key(&key) {
                    continue;
                }
                // (each module of the graph guards its own evaluation: it may also be in module order, after this call)
                let graph = module_order_roots(c, &[t], &lib, &npm, &mut deps)?;
                for &m in &graph {
                    guarded.insert(m.file_name().to_string());
                    if !all.contains(&m) {
                        all.push(m);
                    }
                }
                dynamic.insert(key, Ok(npm::Dyn::Module { target: t, eval: graph }));
            }
        }
    }
    // Only the final execution closure matters here. A type-only import can
    // bring an implementation into the checker without emitting its code.
    // The checked bootstrap can veto emission. Always enforce the invariant
    // locally too, including when an older helper accepts the input.
    let helper = std::env::var_os(crate::module_graph::CHECK);
    // Keep the startup order out of the helper's vertex numbering. Do not
    // reorder 'all' itself: lowering still consumes the original file order.
    let by_name = helper.as_ref().map(|_| {
        let mut files = all.clone();
        files.sort_by(|a, b| a.file_name().cmp(b.file_name()));
        files
    });
    let vertices = by_name.as_ref().unwrap_or(&all);
    let ids: rustc_hash::FxHashMap<_, _> = vertices.iter().enumerate().map(|(i, &f)| (f, i as u32)).collect();
    let edges: Vec<Vec<u32>> = vertices.iter().map(|f| {
        deps.get(f).into_iter().flatten().filter_map(|(t, _)| ids.get(t).copied()).collect()
    }).collect();
    // Use the very same plans for the cross-check and for marking early
    // reads. A require(ESM) can run before startup finishes, so keep its
    // full guarded walk. Only import() skips the startup closure.
    let loads = || dynamic.iter().filter_map(|((_, key), d)| d.as_ref().ok().map(|d| (Some(key), d)))
        .chain(computed.iter().flatten().map(|(_, d)| (None, d)))
        .chain(computed_files.values().flatten().map(|(_, d)| (None, d)));
    // A require can observe a singleton before its own body starts.
    // Keep its activity separate from the cached outcome of that body.
    let watched = |m: P<SourceFile>| guarded.contains(m.file_name()) && !nodelib::is_lib_file(m);
    let observed: rustc_hash::FxHashSet<_> = all.iter().copied().filter(|&m| watched(m) && !npm.is_cjs(m)).collect();
    let watch_esm = |m| observed.contains(&m);
    let checked = helper.map(|helper| {
        use crate::module_graph::Plan;
        // A dropped vertex must not disappear from both the postorder and
        // the evidence used to check it. Every walked row must survive the
        // projection intact. A require-only CJS file may have no such row.
        let index = |f: &P<SourceFile>| {
            let id = ids.get(f).copied().ok_or_else(|| std::io::Error::other("missing evaluation vertex"))?;
            if deps.get(f).map(Vec::len) != Some(edges[id as usize].len()) {
                return Err(std::io::Error::other(format!("incomplete dependencies at evaluation vertex {id}")));
            }
            Ok(id)
        };
        let indices = |files: &[P<SourceFile>]| files.iter().map(index).collect::<std::io::Result<Vec<_>>>();
        let mut plans = vec![Plan { roots: indices(&roots)?, skip_startup: false, order: indices(&order)? }];
        for (key, d) in loads() {
            if let npm::Dyn::Module { target, eval } = d {
                let skip_startup = !key.is_some_and(|k| npm::is_require_key(k));
                plans.push(Plan { roots: vec![index(target)?], skip_startup, order: indices(eval)? });
            }
        }
        crate::module_graph::cross_check(std::path::Path::new(&helper), c, files, &lib, &npm, &all, &edges, &plans,
            |id| watch_esm(vertices[id as usize]))
    });

    for &file in &all {
        if let Some(node) = crate::decorators::first(file) {
            let start = node.pos().source_offset().unwrap_or(0) as usize;
            let end = node.end().source_offset().unwrap_or(start as u32) as usize;
            crate::diag::set_file_text(file.file_name(), file.text());
            let pos = crate::diag::node_marker(file.file_name(), file.text(), start, end);
            return Err(format!("{}{pos}", crate::diag::check::DECORATOR));
        }
    }
    // Checked builds use the helper's verified partition and exposure set.
    // Standalone builds use Tarjan and the spans of its components.
    let mut cyclic = rustc_hash::FxHashSet::default();
    let (ranks, mut schedules) = if let Some(result) = checked {
        let graph = result.map_err(|e| format!("module graph cross-check: {e}"))?;
        for (file, exposed) in vertices.iter().zip(graph.exposed) {
            if exposed { cyclic.insert(file.file_name().to_string()); }
        }
        (graph.ranks, Some(graph.events.into_iter()))
    } else {
        let ranks = crate::module_components::native_ranks(&edges);
        let mut mark = |plan: &[P<SourceFile>]| {
            let indices: Vec<_> = plan.iter().map(|f| ids[f] as usize).collect();
            crate::module_components::mark_exposed(&edges, &ranks, &indices, |i| {
                cyclic.insert(vertices[i].file_name().to_string());
            });
        };
        mark(&order);
        for (_, d) in loads() {
            if let npm::Dyn::Module { eval, .. } = d { mark(eval); }
        }
        (ranks, None)
    };
    let mut sizes = vec![0; ranks.len()];
    for &rank in &ranks { sizes[rank] += 1; }
    // Consume one row per plan in request order, including empty and
    // duplicate loads. Equal postorders need not have equal entry times.
    let mut next_schedule = || schedules.as_mut().map(|s| s.next().expect("checked schedule"));
    let startup = if let Some(events) = next_schedule() {
        events
    } else if order.iter().copied().any(watch_esm) {
        let plan: Vec<_> = order.iter().map(|m| ids[m] as usize).collect();
        let initial: Vec<_> = roots.iter().map(|m| ids[m] as usize).collect();
        crate::module_components::evaluation_events(&edges, &ranks, &plan, &initial, |i, _| watch_esm(order[i]))
    } else { Vec::new() };
    for (_, d) in loads() {
        let npm::Dyn::Module { target, eval } = d else { continue };
        let schedule = next_schedule();
        if eval.iter().any(|&m| watch_esm(m) || (sizes[ranks[ids[&m] as usize]] > 1 && !nodelib::is_lib_file(m)))
            && !npm.cycle_events.contains_key(eval)
        {
            let events = schedule.unwrap_or_else(|| {
                let plan: Vec<_> = eval.iter().map(|m| ids[m] as usize).collect();
                crate::module_components::evaluation_events(&edges, &ranks, &plan, &[ids[target] as usize],
                    |i, multi| multi || watch_esm(eval[i]))
            });
            npm.cycle_events.insert(eval.clone(), events);
        }
    }
    debug_assert!(schedules.is_none_or(|s| s.len() == 0));
    npm.require_deps = deps.into_iter().filter(|(m, _)| watched(*m)).map(|(m, row)| {
        (m, row.into_iter().filter_map(|(t, site)| Some((t, site?))).filter(|(t, _)| watched(*t)).collect())
    }).collect();
    // D1 permits eager pure definitions in actual cycles only. A later
    // sibling exposed through a hoisted function is outside that exception.
    let siblings = order.iter().filter(|f| {
        let v = ids[*f] as usize;
        cyclic.contains(f.file_name()) && sizes[ranks[v]] == 1 && !edges[v].contains(&(v as u32))
    }).map(|f| f.file_name().to_owned()).collect();
    drop((edges, ranks, ids, by_name));
    npm.assign_asset_owners(&all);
    npm.dynamic = dynamic;
    npm.computed = computed.unwrap_or_default();
    npm.guarded = guarded;
    npm.computed_files = computed_files;
    // the program's modules only a dynamic load runs (split units compiled for size, emit_c_split.rs set_lazy_modules)
    let mut lazy: Vec<String> = npm
        .dynamic
        .values()
        .filter_map(|d| d.as_ref().ok())
        .chain(npm.computed_files.values().flat_map(|t| t.iter().map(|x| &x.1)))
        .flat_map(|d| match d {
            npm::Dyn::Module { eval, .. } => eval.iter().filter(|m| !nodelib::is_lib_file(**m) && !order.contains(m)).map(|m| m.file_name().to_string()).collect(),
            _ => Vec::new(),
        })
        .collect();
    lazy.sort();
    lazy.dedup();
    emit_c::split::set_lazy_modules(lazy);
    crate::prof::mark("v2: dynamic/require closure");
    npm.check_cjs = check;
    npm.require_cache = all.iter().any(|&f| hir::cjs::uses_cache(c, &npm, f));
    for &f in &all {
        if (npm.require_cache || f == entry) && npm.is_cjs(f) && hir::cjs::rebound(f) {
            npm.module_rebound.insert(f.file_name().to_string());
        }
    }
    let npm = std::sync::Arc::new(npm);
    // (the built-in modules' implementations are not checked: their cycles never involve user code)
    // Keep built-ins in the static initialization policy.
    let exposed = cyclic.clone();
    for &f in &all {
        if nodelib::is_lib_file(f) { cyclic.remove(f.file_name()); }
    }
    // collect mode: the statically visible built-in API gaps, a table of their own (gaps.rs; not refusals)
    if collect::collecting()
        && let Some(t) = gaps::census(c, &lib, &all)
    {
        eprintln!("{t}");
    }
    if collect::collecting() {
        match collect::guard(|| "unsupported-stub census".to_string(), || Ok(gaps_stub::census(c, &lib, &all))) {
            Ok(Some(t)) => eprintln!("{t}"),
            Ok(None) => {}
            Err(e) => eprintln!("{e}"),
        }
    }
    let _sites = hir::identity::index(&all);
    let mut g = hir::Globals { node: lib, npm: npm.clone(), cyclic: std::sync::Arc::new(cyclic), ..Default::default() };
    // Resolve each export's storage once, before lowering any importer.
    let bindings: Vec<_> = all.iter().map(|&f| (f, hir::collect_globals(c, f, &mut g))).collect();
    let mut mods = Vec::new();
    for (f, vars) in bindings {
        let (t0, r0) = (std::time::Instant::now(), if crate::prof::on() { rss_mb() } else { 0 });
        mods.push(hir::lower_module(c, f, &g, vars)?);
        if crate::prof::on() {
            let (dt, r1) = (t0.elapsed().as_secs_f64(), rss_mb());
            if dt > 0.1 || r1 > r0 + 30 {
                eprintln!("[prof-v2] {dt:7.2}s {:+7}MB {}", r1 as i64 - r0 as i64, f.file_name());
            }
        }
    }
    if npm.require_cache {
        let owner = mods.iter_mut().find(|m| m.path == npm.entry).expect("entry module");
        owner.funcs.push(hir::cjs::cache_func(&npm, &all));
    }
    crate::prof::mark("v2: HIR lowered");
    // TSN_V2_COLLECT=through (measurement): after the report, the later stages still run on what was lowered (the
    // refused statements dropped), to time them and find their first blocker; the build still fails and writes no
    // program — only $TSN_V2_PARTIAL_C, when set, receives that partial C (for timing the C compiler, never to be run)
    let refused = collect::report();
    let through = std::env::var("TSN_V2_COLLECT").is_ok_and(|v| v == "through");
    if let Some(r) = &refused {
        if !through {
            return Err(r.clone());
        }
        eprintln!("error TSN2V2: {r}");
    }
    // module order: a CommonJS node runs its load + export snapshot (hir_cjs.rs)
    let exports = if let Some(api) = api {
        if order.iter().any(|f| hir::has_top_level_await(f.as_node())) {
            return Err("--staticlib requires synchronous module initialization (top-level await)".into());
        }
        if api.needs_views() {
            // Cache built-in shapes immediately after the trusted provider
            // installs them, before user code can replace a constructor.
            let bytes = g.node.files["internal/bytes"].file_name();
            let m = mods.iter_mut().find(|m| m.path == bytes).ok_or("missing typed array provider")?;
            m.init.push(hir::HStmt::Expr(hir::HExpr {
                k: hir::EK::Call(hir::Callee::Native("__tsn2_embed_views".into(), 0), vec![]),
                ty: hir::HTy::Other,
            }));
        }
        api.capture(entry, &mut mods)?
    } else { Vec::new() };
    let mut inits: Vec<hir::DeclId> = order.iter().map(|f| if npm.is_cjs(*f) { hir::cjs::esm_id(f.file_name()) } else { hir::init_id(f.file_name()) }).collect();
    // (the runtime's own modules: no closed-world check while they run, emit_c.rs `run_inits`)
    let mut lib_inits = order.iter().filter(|f| nodelib::is_lib_file(**f) || hir::lib_rel(f.file_name()).is_some()).map(|f| hir::init_id(f.file_name())).collect();
    hir::startup_activity(&mut mods, &mut inits, &order, &startup, &mut lib_inits);
    emit_c::set_lib_inits(lib_inits);
    hir::fnvar::hoist(&mut mods, &mut inits);
    hir::shared::share(&mut mods)?;
    hir::gwrite::watch(&mut mods, &g.node);
    let mut opts = predict::Opts::parse(&std::env::var("TSN_V2_OPT").unwrap_or_default())?;
    // The host installs additional globals before any user module runs.
    // In particular, global_absent must never fold their calls to traps.
    if api.is_some_and(|api| !api.imports.is_empty()) {
        opts.closed = false;
    }
    opts.check |= std::env::var("TSN_V2_CHECK_PROOFS").is_ok_and(|v| v == "1");
    let hint_files = if opts.hints { hints::load(&order.iter().map(|f| f.file_name().to_string()).collect::<Vec<_>>())? } else { hints::Hints::default() };
    // the parallel stages recurse on expression depth like the lowering does on the main thread (whose stack is
    // COMPILER_STACK): their workers get large stacks too (virtual memory; pi's MIR overflowed the 2 MB default)
    let pool = rayon::ThreadPoolBuilder::new().stack_size(V2_WORKER_STACK).build().map_err(|e| format!("cannot start the v2 worker threads: {e}"))?;
    let roots = predict::Roots { inits, exports };
    Ok(PreparedHir { order, all, npm, exposed, siblings, mods, roots, refused, opts, hint_files, pool })
}

/// Analyze the program's compiled MIR/LIR/specialization facts for `tsn audit` (no C emission or gcc invocation).
pub fn audit(c: &mut Checker, entry: P<SourceFile>, program: &Program, project_root: &str, audit_opts: &audit::Opts) -> Result<audit::AuditReport, String> {
    struct ResetLocs;
    impl Drop for ResetLocs {
        fn drop(&mut self) {
            hir::AUDIT_LOCS.store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }
    hir::AUDIT_LOCS.store(true, std::sync::atomic::Ordering::Relaxed);
    let _reset = ResetLocs;
    let api = audit_opts.staticlib.then(|| crate::embed_sig::parse(entry)).transpose()?;
    let PreparedHir { mods, roots, opts, hint_files, pool, .. } = prepare_hir(c, entry, program, false, api.as_ref())?;
    let lir = pool.install(|| units::audit_lir(&mods, &roots, opts, &hint_files, audit_opts.temps))?;
    Ok(audit::analyze(&mods, &lir, project_root, audit_opts))
}

/// Compile the program whose entry module is `entry` to C text.
pub fn build(c: &mut Checker, entry: P<SourceFile>, program: &Program, check: bool) -> Result<String, String> {
    let header = crate::embed::header_path(check);
    let api = header.as_ref().map(|_| crate::embed_sig::parse(entry)).transpose()?;
    let PreparedHir { order, all, npm, exposed, siblings, mods, roots, refused, opts, hint_files, pool } = prepare_hir(c, entry, program, check, api.as_ref())?;
    // static modules (modeval.rs); TSN_V2_STATIC=0 turns them off. TSN_V2_MODULE_INIT=strict (design §10.4): Node's order
    // exactly; by default a module of an import cycle may be static too (deviation D1, docs/deviations.md)
    let id_of = |f: &P<SourceFile>| if npm.is_cjs(*f) { hir::cjs::esm_id(f.file_name()) } else { hir::init_id(f.file_name()) };
    let strict = std::env::var("TSN_V2_MODULE_INIT").is_ok_and(|v| v == "strict");
    let off = std::env::var("TSN_V2_STATIC").is_ok_and(|v| v == "0");
    let cycles = if off {
        modeval::Cycles { pinned: roots.inits.iter().copied().collect(), ..Default::default() }
    } else {
        let mut policy = modeval::Cycles::default();
        for f in &order {
            if exposed.contains(f.file_name()) {
                if strict || siblings.contains(f.file_name()) {
                    policy.pinned.insert(id_of(f));
                } else {
                    policy.cyclic.insert(id_of(f));
                }
            }
        }
        policy
    };
    let (mut units, module_vars, owner, img, calls) = pool.install(|| units::units(&mods, &roots, opts, &hint_files, cycles))?;
    fncount::apply(&mut units, &owner, &mods)?;   // TSN_V2_FN_COUNT: the counting build
    let inits: Vec<hir::DeclId> = roots.inits.into_iter().filter(|i| !img.is_static(*i)).collect();
    crate::prof::mark("v2: MIR/LIR/C units");
    // (the entry module: `all` may end with modules only require() or import() loads)
    let esm = mods.iter().find(|m| m.path == entry.file_name()).is_some_and(|m| m.esm);
    // TSN_V2_SPLIT=<dir>: the program as one C file per module in <dir> + its Makefile (emit_c_split.rs); the
    // returned text (TSN_OUT) is its main.c
    emit_c::DYN_GLOBAL.store(all.iter().copied().any(dyn_global), std::sync::atomic::Ordering::Relaxed);
    let scan = crate::strip_scan::scan(c, &all);
    emit_c::DYN_MEMBER.store(scan.dynamic, std::sync::atomic::Ordering::Relaxed);
    *emit_c::METHOD_NAMES.lock().unwrap() = Some(scan.names);
    let c = match std::env::var_os("TSN_V2_SPLIT").filter(|d| !d.is_empty()) {
        Some(dir) => write_split(std::path::Path::new(&dir), &units, &module_vars, &inits, esm, &owner, &mods, opts, &img, &calls, &all)?,
        None => wasm::append(lir_opt::prelude(opts, emit_c::link(&units, &module_vars, &inits, esm, &emit_c::fnsrc::Table::new(&mods), &img, &calls.inline_predicates, api.as_ref())), &all)?,
    };
    crate::prof::mark("v2: linked");
    #[cfg(feature = "forge")]
    let c = if emit_c::forge::on() { forge_out(c)? } else { c };
    if let Some(r) = refused {
        eprintln!("v2 through: {} units, {} bytes of C", units.len(), c.len());
        if let Some(p) = std::env::var_os("TSN_V2_PARTIAL_C") {
            std::fs::write(&p, &c).map_err(|e| format!("cannot write {}: {e}", p.to_string_lossy()))?;
        }
        return Err(r.lines().next().unwrap_or("").to_string());
    }
    if let (Some(path), Some(api)) = (header, api) {
        use std::io::Write;
        std::fs::File::create_new(&path).and_then(|mut f| f.write_all(api.header().as_bytes())).map_err(|e| format!("cannot write C header: {e}"))?;
        if std::env::var_os(crate::embed_rust::SWITCH).is_some_and(|x| x == "1") {
            std::fs::File::create_new(path.with_extension("rs"))
                .and_then(|mut f| f.write_all(crate::embed_rust::generate(&api).as_bytes()))
                .map_err(|e| format!("cannot write Rust bindings: {e}"))?;
        }
    }
    Ok(c)
}

/// The source may reach the global object other than by a fixed name (emit_c.rs group_inits: every built-in group is
/// installed then): `globalThis` / `global` as a value (`g[k]`, `Object.keys(globalThis)`, `const g = globalThis`) other
/// than `X.name`, `(X as any).name`, `typeof X` and `Object.defineProperty(X, …)`; `eval(…)`; `Function(…)`. A scan of
/// the text (comments and quoted strings skipped): it errs on the side of installing.
fn dyn_global(file: P<SourceFile>) -> bool {
    let t = file.text();
    let b = t.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$';
    let skip_ws = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        i
    };
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = t[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
            continue;
        }
        if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
            continue;
        }
        if !ident(c) || (i > 0 && ident(b[i - 1])) {
            i += 1;
            continue;
        }
        let s = i;
        while i < b.len() && ident(b[i]) {
            i += 1;
        }
        let w = &t[s..i];
        let before = t[..s].trim_end();
        if before.ends_with('.') && !before.ends_with("...") {
            continue; // a property name
        }
        let next = skip_ws(i);
        let nc = b.get(next).copied().unwrap_or(0);
        match w {
            "eval" | "Function" if nc == b'(' => return true,
            "globalThis" | "global" => {
                if nc == b':' && w == "global" {
                    continue; // an object literal's key
                }
                if before.ends_with("typeof") || before.ends_with("defineProperty(") {
                    continue;
                }
                if nc == b'.' && b.get(next + 1).is_some_and(|&c| ident(c)) {
                    continue;
                }
                if before.ends_with('(') && t[next..].starts_with("as any)") {
                    let j = skip_ws(next + "as any)".len());
                    if b.get(j) == Some(&b'.') {
                        continue;
                    }
                }
                // Only skip the name token of an actual top-level `declare global`.
                // A textual `declare` could end a separate statement before this use.
                if w == "global" && file.as_node().statements().iter().any(|&stmt| {
                    tsrs_ast::is_global_scope_augmentation(stmt)
                        && tsrs_ast::has_syntactic_modifier(stmt, tsrs_ast::ModifierFlags::Ambient)
                        && stmt.name().and_then(|name| name.end().source_offset()).is_some_and(|end| end as usize == i)
                }) {
                    continue;
                }
                return true;
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod dynamic_global_tests {
    fn scan(text: &str) -> bool {
        let opts = tsrs_ast::SourceFileParseOptions {
            file_name: "/test.ts".into(),
            path: tsrs_core::tspath::Path::new("/test.ts"),
            external_module_indicator_options: Default::default(),
        };
        super::dyn_global(tsrs_parser::parse_source_file(opts, text, tsrs_core::ScriptKind::TS))
    }

    #[test]
    fn ambient_global_name_is_erased() {
        assert!(!scan("export {}; declare global { interface Example {} }"));
        assert!(!scan("/* 😀 */ declare /* comment */ global { interface Example {} } globalThis.Math;"));
        assert!(!scan("declare global {} declare global {} // global[k]"));
    }

    #[test]
    fn dynamic_reads_around_augmentations_still_keep_builtins() {
        for expr in ["global[key]", "globalThis[key]", "const g = global", "eval(code)", "new Function(code)"] {
            assert!(scan(&format!("{expr}; declare global {{}}")), "{expr}");
            assert!(scan(&format!("declare global {{}} {expr};")), "{expr}");
        }
        assert!(scan("const declare = 1; declare\nglobal[key]"));
        assert!(scan("declare /*\n*/ global[key]"));
        assert!(scan("global\n{ x(); }"));
    }
}

/// --backend=forge: the Forge object ($TSN_FORGE_OBJ); returns the glue C.
#[cfg(feature = "forge")]
fn forge_out(c: String) -> Result<String, String> {
    let mut p = emit_c::forge::program().lock().unwrap();
    crate::prof::mark("forge: lowered");
    let glue = emit_c::forge::glue(&c, &mut p);
    crate::prof::mark("forge: glue (and its units)");
    let path = std::env::var_os("TSN_FORGE_OBJ").ok_or("--backend=forge: TSN_FORGE_OBJ not set")?;
    // the glue's hot units (<obj>.hot/<k>.c, emit_forge_hot.rs): written first, compiled with the glue while Forge works
    let mut hotd = std::path::PathBuf::from(&path).into_os_string();
    hotd.push(".hot");
    let hotd = std::path::PathBuf::from(hotd);
    let _ = std::fs::remove_dir_all(&hotd);
    if !p.hot.is_empty() || !p.cold.is_empty() {
        std::fs::create_dir_all(&hotd).map_err(|e| format!("cannot create {}: {e}", hotd.display()))?;
        for (k, text) in p.hot.iter().enumerate() {
            std::fs::write(hotd.join(format!("hot{k}.c")), text).map_err(|e| format!("cannot write a hot unit: {e}"))?;
        }
        // (the cold glue's units: cold<k>.c, -O0)
        for (k, text) in p.cold.iter().enumerate() {
            std::fs::write(hotd.join(format!("cold{k}.c")), text).map_err(|e| format!("cannot write a cold unit: {e}"))?;
        }
    }
    // the regular expression matchers' units (<obj>.rx/<name>.c; tools/forge/forge-cc.sh compiles them, cached): written
    // first too, compiled while Forge works
    let mut rxd = std::path::PathBuf::from(&path).into_os_string();
    rxd.push(".rx");
    let rxd = std::path::PathBuf::from(rxd);
    let _ = std::fs::remove_dir_all(&rxd);
    if !p.rx.is_empty() {
        std::fs::create_dir_all(&rxd).map_err(|e| format!("cannot create {}: {e}", rxd.display()))?;
        for (name, text) in &p.rx {
            std::fs::write(rxd.join(format!("{name}.c")), text).map_err(|e| format!("cannot write a matcher unit: {e}"))?;
        }
    }
    // TSN_FORGE_EARLY=<tools/forge/forge-cc.sh> (src/driver.rs): the glue (as TSN_OUT, the same text main.rs writes again)
    // compiled while Forge makes its object; the link then finds it compiled (forge-cc.sh --glue: keyed by its text)
    let early = match (std::env::var_os("TSN_FORGE_EARLY"), std::env::var_os("TSN_OUT")) {
        (Some(sh), Some(out)) if std::fs::write(&out, &glue).is_ok() => {
            let flags = std::env::var("TSN_FORGE_EARLY_FLAGS").unwrap_or_default();
            std::process::Command::new("bash").arg(sh).arg("--glue").arg(out).arg(&path).args(flags.split('\n').filter(|f| !f.is_empty())).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().ok()
        }
        _ => None,
    };
    crate::prof::mark("forge: units written");
    let obj = emit_c::forge::object(&mut p);
    crate::prof::mark("forge: object");
    if obj.is_err()
        && let Some(mut ch) = early
    {
        let _ = ch.wait();
        return obj.map(|_| String::new());
    }
    let mut objs = obj?.into_iter();
    std::fs::write(&path, objs.next().unwrap_or_default()).map_err(|e| format!("cannot write the forge object: {e}"))?;
    // (the other shards' objects: <obj>.parts/<k>.o, linked with it by tools/forge/forge-cc.sh)
    let mut partd = std::path::PathBuf::from(&path).into_os_string();
    partd.push(".parts");
    let partd = std::path::PathBuf::from(partd);
    let _ = std::fs::remove_dir_all(&partd);
    for (j, o) in objs.enumerate() {
        std::fs::create_dir_all(&partd).map_err(|e| format!("cannot create {}: {e}", partd.display()))?;
        std::fs::write(partd.join(format!("{j}.o")), o).map_err(|e| format!("cannot write a forge object: {e}"))?;
    }
    emit_c::forge::report(&p);
    // (a glue that did not compile here compiles again at the link, which says why)
    if let Some(mut ch) = early {
        let _ = ch.wait();
    }
    Ok(glue)
}

/// Split emission into `dir`: each file written only when its text changed (make rebuilds what changed), stale
/// generated .c files removed. Returns main.c's text.
#[allow(clippy::too_many_arguments)]
fn write_split(dir: &std::path::Path, units: &[emit_c::Unit], module_vars: &[hir::DeclId], inits: &[hir::DeclId], esm: bool, owner: &rustc_hash::FxHashMap<hir::DeclId, usize>, mods: &[hir::Module], opts: predict::Opts, img: &modeval::Image, calls: &emit_c::layout::Calls, all: &[P<SourceFile>]) -> Result<String, String> {
    let paths: Vec<String> = mods.iter().map(|m| m.path.clone()).collect();
    let mut files = emit_c::split::link_split(units, module_vars, inits, esm, owner, &paths, &emit_c::fnsrc::Table::new(mods), img);
    // the program's link set (lir_opt.rs) is whole-program: every file, and the runtime, is compiled with its defines
    // (main.c carries the `// tsn2-link` lines tools/v2-libs.sh reads)
    let mut libs: Vec<&str> = files.iter().flat_map(|f| lir_opt::link_set(&f.text)).collect();
    libs.sort();
    libs.dedup();
    if libs.contains(&"wasm") {
        let at = files.len() - 1;   // (main.c stays the last)
        files.splice(at..at, wasm::modules(all)?.into_iter().map(|(name, text)| emit_c::split::File { name, text }));
    }
    let pre: String = libs.iter().map(|l| format!("// tsn2-link: {l}\n#define TSN2_{} 1\n", l.to_ascii_uppercase())).collect();
    for f in &mut files {
        let t = std::mem::take(&mut f.text).replacen("#include \"tsn2.h\"", &format!("{pre}#include \"tsn2.h\""), 1);
        f.text = lir_opt::prelude(opts, t);
    }
    let mut defs = if opts.eager { "-DTSN2_EK=1 -DTSN2_EK_EAGER=1" } else if opts.ek { "-DTSN2_EK=1" } else { "" }.to_string();
    for l in &libs {
        defs.push_str(&format!(" -DTSN2_{}=1", l.to_ascii_uppercase()));
    }
    defs.push_str(if predict::contract::mode() != 0 { " -DTSN2_CTR=1" } else { "" });
    // the access census (acccount.rs): the runtime unit defines its counters' functions too
    defs.push_str(if acccount::on() { " -DTSN2_ACC=1" } else { "" });
    defs.push_str(if acccount::origin_on() { " -DTSN2_ORG=1" } else { "" });
    // checkproofs: the runtime's checks too (rt.o defines what the units' TSN2_VERIFY code calls: tsn2_opt.h, tsn2_stk.h)
    defs.push_str(if opts.check { " -DTSN2_VERIFY=1" } else { "" });
    let defs = defs.as_str();
    let mk = emit_c::split::makefile(&files, defs);
    let err = |p: &std::path::Path, e: std::io::Error| format!("cannot write {}: {e}", p.display());
    std::fs::create_dir_all(dir).map_err(|e| err(dir, e))?;
    let (mut written, mut bytes) = (0, 0);
    let order = emit_c::layout::order_file(units, inits, calls)?;
    let (pack1, pack2) = (emit_c::split::pack_ld(false), emit_c::split::pack_ld(true));
    for (name, text) in files.iter().map(|f| (f.name.as_str(), &f.text)).chain([("Makefile", &mk), ("order.ld", &order), ("pack1.ld", &pack1), ("pack2.ld", &pack2), ("rt.defs", &format!("{defs}\n"))]) {
        let p = dir.join(name);
        bytes += text.len();
        if std::fs::read(&p).ok().as_deref() != Some(text.as_bytes()) {
            std::fs::write(&p, text).map_err(|e| err(&p, e))?;
            written += 1;
        }
    }
    let names: rustc_hash::FxHashSet<&str> = files.iter().map(|f| f.name.as_str()).collect();
    for e in std::fs::read_dir(dir).map_err(|e| err(dir, e))?.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.ends_with(".c") && !names.contains(n.as_str()) && std::fs::read_to_string(e.path()).is_ok_and(|t| t.starts_with("// generated by tsn v2 (split")) {
            let _ = std::fs::remove_file(e.path());
            let _ = std::fs::remove_file(e.path().with_extension("o"));
        }
    }
    if std::env::var_os("TSN_V2_STATS").is_some() || crate::prof::on() {
        eprintln!("v2 split: {} files, {} changed, {} bytes", files.len() + 1, written, bytes);
    }
    Ok(files.pop().map(|f| f.text).unwrap_or_default())
}

/// stack of each worker thread of the parallel stages (MIR, predictions, LIR, C)
const V2_WORKER_STACK: usize = 512 << 20;

/// Resident set size in MB (TSN_PROF's per-module lines).
fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<u64>().ok()))
        .unwrap_or(0)
        >> 10
}
