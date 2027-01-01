//! Run tsrs's standard or legacy decorator transforms before the JS front end.
//! One compiler invocation handles one program. The generated JS exists only in
//! that invocation, at the paths Node would see with an in-place JS emit.
use crate::{diag, npm, resolve};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Mutex};
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_compiler::{Context, EmitOnly, EmitOptions, Program, WriteFileData};
use tsrs_core::{ModuleKind, P, ScriptTarget, Tristate};
use tsrs_tsoptions::ParsedCommandLine;
use tsrs_vfs::{FS, wrapvfs};

fn find(file: P<SourceFile>, matches: impl Fn(P<Node>) -> bool) -> Option<P<Node>> {
    fn visit(node: P<Node>, matches: &impl Fn(P<Node>) -> bool) -> Option<P<Node>> {
        if node.kind() == Kind::Decorator && matches(node) { return Some(node); }
        let mut found = None;
        node.for_each_child(&mut |child| {
            found = visit(child, matches);
            found.is_some()
        });
        found
    }
    if file.is_declaration_file() || !file.text().contains('@') { return None; }
    visit(file.as_node(), &matches)
}

pub fn first(file: P<SourceFile>) -> Option<P<Node>> {
    find(file, |_| true)
}

// A type check normally rejects parameter decorators in standard mode.
// Even under noCheck, never let emit silently erase a decorator.
fn invalid_target(decorator: P<Node>) -> bool {
    let Some(node) = decorator.parent() else { return true };
    let parent = node.parent();
    node.flags().intersects(tsrs_ast::NodeFlags::Ambient) || tsrs_ast::has_ambient_modifier(node)
        || !tsrs_ast::node_can_be_decorated(false, node, parent, parent.and_then(|p| p.parent()))
}

type Emitted = FxHashMap<String, (String, String)>;

// Original checker facts, before TS erasure or conversion to CommonJS.
pub struct Source {
    pub path: String,
    pub imports: FxHashMap<String, String>,
    pub format: Option<resolve::Format>,
}

pub struct Inputs {
    entry: String,
    sources: FxHashMap<String, Source>,
}

impl Inputs {
    // First exclude explicit import type/export type dependencies. After
    // emit, keep only specifiers actually present in JS. This second walk
    // excludes imports that TS inferred to be type-only and respects
    // verbatimModuleSyntax (which may preserve a side-effect import).
    fn retain_reachable(&mut self, emitted: Option<&Emitted>) {
        let mut stack = vec![self.entry.as_str()];
        let mut kept = FxHashSet::default();
        while let Some(path) = stack.pop() {
            if !kept.insert(path.to_owned()) { continue; }
            let Some(source) = self.sources.get(path) else { continue };
            if source.imports.is_empty() { continue; }
            if let Some((name, text)) = emitted.and_then(|out| out.get(path)) {
                let opts = tsrs_ast::SourceFileParseOptions {
                    file_name: name.clone(), path: tsrs_core::tspath::Path::new(name.clone()),
                    external_module_indicator_options: Default::default(),
                };
                let js = tsrs_parser::parse_source_file(opts, text, tsrs_core::ScriptKind::JS);
                for (spec, _) in npm::specifiers(js) {
                    if let Some(target) = source.imports.get(spec.text()) { stack.push(target); }
                }
            } else {
                stack.extend(source.imports.values().map(String::as_str));
            }
        }
        self.sources.retain(|name, _| kept.contains(name));
    }
}

pub fn inputs(program: &'static Program, roots: &[String]) -> Option<Inputs> {
    let local = |f: P<SourceFile>| !crate::foreign_file(f) && !f.file_name().contains("/node_modules/");
    let decorated = |f: P<SourceFile>| local(f) && npm::is_ts_name(f.file_name()) && first(f).is_some();
    if !program.source_files().iter().copied().any(decorated) { return None; }
    let entry = roots.iter().filter_map(|path| program.get_source_file(path)).find(|&f| local(f))?;
    let mut selected = Inputs { entry: entry.file_name().to_owned(), sources: FxHashMap::default() };
    let mut checker = program.get_type_checker(&Context::default());
    for &file in program.source_files().iter().filter(|&&f| local(f)) {
        let mut imports = FxHashMap::default();
        for (spec, _) in npm::specifiers(file) {
            if let Some(Some(target)) = crate::snapshot::checker_source(&mut checker, spec)
                && local(target)
            {
                imports.insert(spec.text().to_owned(), target.file_name().to_owned());
            }
        }
        let path = file.file_name().to_owned();
        selected.sources.insert(path.clone(), Source { path, imports, format: None });
    }
    // Preserve legacy's whole-program emit, including metadata references.
    if !program.options().experimental_decorators.is_true() {
        selected.retain_reachable(None);
        if !program.source_files().iter().any(|&f| selected.sources.contains_key(f.file_name()) && decorated(f)) {
            return None;
        }
    }
    Some(selected)
}

struct Overlay {
    sources: FxHashMap<String, Source>, // output path -> TS input
    outputs: FxHashMap<String, String>, // TS input -> output path
}

static OVERLAY: std::sync::OnceLock<Overlay> = std::sync::OnceLock::new();

pub fn source(from: &str) -> Option<&'static Source> {
    OVERLAY.get()?.sources.get(from)
}

pub fn local_import(from: &str, spec: &str) -> Option<&'static str> {
    if spec.starts_with('#') { return None; }
    let overlay = OVERLAY.get()?;
    let target = overlay.sources.get(from)?.imports.get(spec)?;
    overlay.outputs.get(target).map(String::as_str)
}

pub struct Output {
    pub fs: Arc<dyn FS>,
    pub config: ParsedCommandLine,
}

pub fn lower(
    program: &'static Program, config: &ParsedCommandLine, base: &'static dyn FS,
    mut selected: Inputs, deps: &mut Vec<String>, check: bool, load: impl FnOnce(ParsedCommandLine) -> &'static Program,
) -> Result<Output, diag::Report> {
    let files: Vec<_> = crate::project_sources(program).into_iter().filter(|f| !f.file_name().contains("/node_modules/")).collect();
    let mut report = diag::Report::new();
    let ctx = Context::default();
    let typecheck = std::env::var_os("TSN_NO_TYPECHECK").is_none();
    for &file in &files {
        let mut errors = program.get_syntactic_diagnostics(&ctx, Some(file));
        if typecheck {
            errors.extend(program.get_semantic_diagnostics(&ctx, Some(file)));
        }
        for d in errors {
            if d.category() == tsrs_diagnostics::Category::Error {
                let pos = d.pos().map(|p| (diag::skip_trivia(file.text(), p as usize), d.end().unwrap_or(p) as usize));
                report.push(diag::Diag::typescript(d.code(), d.localize(), Some((file.file_name(), file.text())), pos));
            }
        }
    }
    if report.errors() > 0 { return Err(report); }
    let standard = !program.options().experimental_decorators.is_true();
    let mut inputs: Vec<_> = files.into_iter().filter(|f| npm::is_ts_name(f.file_name())).collect();
    if check {
        let mut handle = program.get_type_checker(&ctx);
        for &f in &inputs { diag::check::unsupported_syntax(&mut handle, f, &mut report); }
    }
    inputs.retain(|f| selected.sources.contains_key(f.file_name()));
    if standard {
        for &f in &inputs {
            if let Some(node) = find(f, invalid_target) {
                let start = diag::skip_trivia(f.text(), node.pos().source_offset().unwrap_or(0) as usize);
                let end = node.end().source_offset().unwrap_or(start as u32) as usize;
                report.push(diag::Diag::at("TSN2002", "Invalid standard decorator target. Parameter decorators require experimentalDecorators.".into(),
                    f.file_name(), f.text(), start, end));
            }
        }
    }
    if report.errors() > 0 { return Err(report); }
    let emitted = Mutex::new(FxHashMap::default());
    let capture = |name: &str, data: &str, info: &mut WriteFileData| {
        if npm::is_js_name(name) {
            let f = info.source_file.ok_or("missing source for decorator emit")?;
            let ext = name.rsplit_once('.').unwrap().1;
            let source = f.file_name().to_owned();
            let output = format!("{}.{ext}", source.rsplit_once('.').unwrap().0);
            emitted.lock().unwrap().insert(source, (output, data.to_owned()));
        }
        Ok(())
    };
    // A linked workspace's real files are outside node_modules but tsrs
    // records how it found them and skips them even under force_emit. Make
    // those sources roots only for emit. Diagnostics and import identities
    // still come from the project above (including its original rootDir).
    let linked: Vec<_> = inputs.iter().filter(|&&f| program.is_source_file_from_external_library(f))
        .map(|f| f.file_name().to_owned()).collect();
    // ESNext normally preserves standard decorators. Lower them for the JS
    // front end without changing the project's type checking, module kind
    // or class-field semantics. The executable needs its own emit helpers.
    let opts = program.options();
    let lower_next = standard && opts.get_emit_script_target() == ScriptTarget::ES_NEXT;
    let inline = standard && (opts.no_emit_helpers.is_true() || opts.import_helpers.is_true());
    let (emitter, targets) = if linked.is_empty() && !lower_next && !inline {
        (program, inputs.clone())
    } else {
        let mut roots = config.file_names().to_vec();
        roots.extend(linked);
        let mut emit_config = config.with_file_names(roots);
        let mut emit_opts = (*opts).clone();
        if lower_next {
            emit_opts.module = opts.get_emit_module_kind();
            emit_opts.target = ScriptTarget::LATEST_STANDARD;
        }
        if inline {
            emit_opts.no_emit_helpers = Tristate::False;
            emit_opts.import_helpers = Tristate::False;
        }
        emit_config.parsed_config.compiler_options = Some(P::new(emit_opts));
        let emitter = load(emit_config);
        let targets = inputs.iter().filter_map(|f| emitter.get_source_file_by_path(f.path())).collect();
        (emitter, targets)
    };
    let fail = |reason: String| {
        let mut r = diag::Report::new();
        r.push(diag::Diag::plain("TSN2002", diag::Sev::Error, reason));
        r
    };
    let options = EmitOptions {
        target_source_files: Some(targets),
        emit_only: EmitOnly::EmitOnlyJs,
        force_emit: true, // tsn's entry configs are noEmit. Only capture JS in memory.
        write_file: Some(&capture),
        shape_text: false,
    };
    let result = emitter.emit_with_map_data(&ctx, &options, false)
        .ok_or_else(|| fail("decorator emit cancelled".into()))?;
    for d in result.diagnostics {
        if d.category() == tsrs_diagnostics::Category::Error {
            report.push(diag::Diag::typescript(d.code(), d.localize(), None, None));
        }
    }
    if report.errors() > 0 { return Err(report); }
    let emitted = emitted.into_inner().unwrap();
    if result.emit_skipped || inputs.iter().any(|f| !emitted.contains_key(f.file_name())) {
        return Err(fail("tsrs did not emit all inputs for decorators".into()));
    }
    if standard {
        if opts.rewrite_relative_import_extensions.is_true() {
            // Match tsrs's literal extension rewrites before pruning elided
            // imports. Only emitted sources can acquire these JS spellings.
            use tsrs_core::tspath;
            let rewrites = config.content_mapper_extension_rewrites();
            let sensitive = config.use_case_sensitive_file_names();
            for source in selected.sources.values_mut() {
                if !emitted.contains_key(&source.path) { continue; }
                let mut aliases = Vec::new();
                for (spec, target) in &source.imports {
                    if !tspath::should_rewrite_extension(spec, rewrites, sensitive) { continue; }
                    let (mut name, mapped) = tspath::rewrite_extension(spec, rewrites, sensitive);
                    if !mapped {
                        let ext = tsrs_tsoptions::outputpaths::get_output_extension(spec, opts.jsx);
                        name = tspath::change_extension(spec, ext);
                    }
                    aliases.push((name, target.clone()));
                }
                for (name, target) in aliases {
                    source.imports.entry(name).or_insert(target);
                }
            }
        }
        selected.retain_reachable(Some(&emitted));
        inputs.retain(|f| selected.sources.contains_key(f.file_name()));
    }
    let mut names: Vec<_> = config.file_names().iter()
        .filter(|s| !standard || !npm::is_ts_name(s) || selected.sources.contains_key(s.as_str()))
        .map(|s| emitted.get(s).map_or_else(|| s.clone(), |(name, _)| name.clone())).collect();
    let mut seen: FxHashSet<_> = names.iter().cloned().collect();
    let mut hidden = FxHashSet::default();
    let mut js = FxHashMap::default();
    let mut overlay = Overlay { sources: FxHashMap::default(), outputs: FxHashMap::default() };
    let mut checker = program.get_type_checker(&ctx);
    deps.extend(program.source_files().iter().map(|f| f.file_name().to_owned()));
    for f in &inputs {
        let (path, text) = &emitted[f.file_name()];
        // Match tsrs's implied module transform. Scripts and --module preserve
        // still use Node's normal package and syntax detection.
        let format = if tsrs_ast::is_external_module(*f) && emitter.options().get_emit_module_kind() != ModuleKind::PRESERVE {
            let mode = emitter.get_emit_module_format_of_file(*f);
            Some(if mode >= ModuleKind::ES2015 { resolve::Format::Esm } else { resolve::Format::Cjs })
        } else {
            None
        };
        // An identical sibling (e.g. tsc's previous output) is safe to reuse.
        // Cache its contents so that a later conflicting edit is diagnosed.
        let exists = base.file_exists(path);
        let conflict = exists && (base.realpath(path) != *path || base.read_file(path).as_ref() != Some(text));
        let directory = base.directory_exists(path);
        // Watch a conflicting sibling even after a failed build so removing
        // just that file is enough to resume compilation.
        deps.push(if directory { format!("!dir:{path}") } else if exists { path.clone() } else { format!("!absent:{path}") });
        if conflict || directory || js.insert(path.clone(), (text.clone(), format)).is_some() {
            return Err(fail(format!("decorator output conflicts with another file at {path}")));
        }
        if standard && (path.ends_with(".mjs") || (path.ends_with(".js") && format == Some(resolve::Format::Esm))) {
            crate::cjs_wrapper_globals(&mut checker, *f, &mut report);
        }
        let mut source = selected.sources.remove(f.file_name()).unwrap();
        source.format = format;
        overlay.outputs.insert(source.path.clone(), path.clone());
        overlay.sources.insert(path.clone(), source);
        hidden.insert(f.file_name().to_owned());
        if seen.insert(path.clone()) { names.push(path.clone()); }
    }
    if report.errors() > 0 { return Err(report); }
    assert!(OVERLAY.set(overlay).is_ok());
    let js = resolve::install_js(js);
    let fs = Arc::new(wrapvfs::wrap(base, wrapvfs::Replacements {
        file_exists: Some(Box::new(move |p| js.contains_key(p) || (!hidden.contains(p) && base.file_exists(p)))),
        read_file: Some(Box::new(move |p| js.get(p).map(|(text, _)| text.clone()).or_else(|| base.read_file(p)))),
        ..Default::default()
    }));
    let mut config = config.with_file_names(names);
    let mut opts = (*program.options()).clone();
    opts.allow_js = Tristate::True;
    opts.check_js = Tristate::False;
    opts.no_emit = Tristate::True;
    config.parsed_config.compiler_options = Some(P::new(opts));
    Ok(Output { fs, config })
}
