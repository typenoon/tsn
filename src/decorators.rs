//! Run tsrs's legacy TypeScript decorator transforms before the JS front end.
//! One compiler invocation handles one program. The generated JS exists only in
//! that invocation, at the paths Node would see with an in-place JS emit.
use crate::{diag, npm, resolve};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Mutex};
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_compiler::{Context, EmitOnly, EmitOptions, Program, WriteFileData};
use tsrs_core::{ModuleKind, P, Tristate};
use tsrs_tsoptions::ParsedCommandLine;
use tsrs_vfs::{FS, wrapvfs};

fn has_decorator(node: P<Node>) -> bool {
    node.kind() == Kind::Decorator || node.for_each_child(&mut has_decorator)
}

pub fn needed(program: &Program) -> bool {
    program.options().experimental_decorators.is_true() && program.source_files().iter().any(|&f| {
        !f.is_declaration_file() && npm::is_ts_name(f.file_name()) && !f.file_name().contains("/node_modules/")
            && f.text().contains('@') && has_decorator(f.as_node())
    })
}

// TypeScript's paths mappings and relative imports should still reach the
// checked local module after the syntax transform. Keep the emitted names
// per importer instead of reinterpreting a bare alias as an npm package
// (npm::set_local_imports).

pub struct Output {
    pub fs: Arc<dyn FS>,
    pub config: ParsedCommandLine,
    pub deps: Vec<String>,
}

pub fn lower(
    program: &'static Program, config: &ParsedCommandLine, base: &'static dyn FS,
    check: bool, load: impl FnOnce(ParsedCommandLine) -> &'static Program,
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
    let inputs: Vec<P<SourceFile>> = files.into_iter().filter(|f| npm::is_ts_name(f.file_name())).collect();
    if check {
        let mut handle = program.get_type_checker(&ctx);
        for &f in &inputs {
            diag::check::after_legacy(&mut handle, f, &mut report);
        }
        if report.errors() > 0 { return Err(report); }
    }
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
    let (emitter, targets) = if linked.is_empty() {
        (program, inputs.clone())
    } else {
        let mut roots = config.file_names().to_vec();
        roots.extend(linked);
        let mut emit_config = config.with_file_names(roots);
        emit_config.parsed_config.compiler_options = Some(program.options());
        let emitter = load(emit_config);
        let targets = inputs.iter().filter_map(|f| emitter.get_source_file_by_path(f.path())).collect();
        (emitter, targets)
    };
    let options = EmitOptions {
        target_source_files: Some(targets),
        emit_only: EmitOnly::EmitOnlyJs,
        force_emit: true, // tsn's entry configs are noEmit. Only capture JS in memory.
        write_file: Some(&capture),
    };
    let result = emitter.emit_with_map_data(&ctx, &options, false);
    for d in result.diagnostics {
        if d.category() == tsrs_diagnostics::Category::Error {
            report.push(diag::Diag::typescript(d.code(), d.localize(), None, None));
        }
    }
    let fail = |reason: String| {
        let mut r = diag::Report::new();
        r.push(diag::Diag::plain("TSN2002", diag::Sev::Error, reason));
        r
    };
    if report.errors() > 0 { return Err(report); }
    let emitted = emitted.into_inner().unwrap();
    if result.emit_skipped || inputs.iter().any(|f| !emitted.contains_key(f.file_name())) {
        return Err(fail("tsrs did not emit all inputs for legacy decorators".into()));
    }
    let mut names: Vec<_> = config.file_names().iter().map(|s| emitted.get(s).map_or_else(|| s.clone(), |(name, _)| name.clone())).collect();
    let mut seen: FxHashSet<_> = names.iter().cloned().collect();
    let mut hidden = FxHashSet::default();
    let mut js = FxHashMap::default();
    let mut deps: Vec<_> = program.source_files().iter().map(|f| f.file_name().to_owned()).collect();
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
        if conflict || base.directory_exists(path) || js.insert(path.clone(), (text.clone(), format)).is_some() {
            return Err(fail(format!("legacy decorator output conflicts with another file at {path}")));
        }
        deps.push(if exists { path.clone() } else { format!("!absent:{path}") });
        hidden.insert(f.file_name().to_owned());
        if seen.insert(path.clone()) { names.push(path.clone()); }
    }
    let mut imports = npm::LocalImports::default();
    {
        let mut checker = program.get_type_checker(&ctx);
        for &f in &inputs {
            let from = &emitted[f.file_name()].0;
            for (spec, _) in npm::specifiers(f) {
                if spec.text().starts_with('#') { continue; }
                let Some(symbol) = checker.resolve_external_module_name_exported(spec, None) else { continue };
                for d in symbol.declarations() {
                    if d.kind() == Kind::SourceFile
                        && let Some((target, _)) = emitted.get(d.as_source_file_p().file_name())
                    {
                        imports.entry(from.clone()).or_default().insert(spec.text().to_owned(), target.clone());
                    }
                }
            }
        }
    }
    npm::set_local_imports(imports);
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
    Ok(Output { fs, config, deps })
}
