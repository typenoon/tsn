//! tsn: ahead-of-time TypeScript-to-C compiler.
use std::sync::Arc;

use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_checker::Checker;
use tsrs_compiler::{Context, Program, ProgramOptions, new_cached_fs_compiler_host, new_program};
use tsrs_core::{P, Tristate, tspath};
use tsrs_tsoptions::{self as tsoptions, ParseConfigHost};
use tsrs_vfs::{FS, bundled::embed as bundled, osvfs};

pub mod acccount;
pub mod assume;
pub mod audit;
pub mod collect;
pub mod compile;
#[allow(dead_code)]
mod diag;
mod decorators;
mod driver;
mod embed;
mod embed_rust;
mod embed_sig;
pub mod emit_c;
pub mod emit_gc;
pub mod esccount;
pub mod fncount;
pub mod gaps;
pub mod gaps_stub;
pub mod globals;
pub mod heat;
pub mod hints;
pub mod hir;
pub mod inline;
pub mod lir;
pub mod lir_big;
pub mod lir_cat;
pub mod lir_contract;
pub mod lir_iter;
pub mod lir_lit;
pub mod lir_mload;
pub mod lir_opt;
pub mod lir_opt_verified;
pub mod lir_pure;
pub mod lir_sink;
pub mod lir_typechk;
pub mod lir_typeof;
pub mod lir_verify;
pub mod mir;
pub mod mir_capval;
pub mod mir_cells;
pub mod mir_emptyobj;
pub mod mir_escape;
pub mod mir_temps;
pub mod mir_modssa;
mod mir_pea;
mod mir_recurrence;
pub mod mir_yieldstar;
pub mod modeval;
mod module_components;
mod module_graph;
pub mod nodelib;
pub mod npm;
pub mod pins;
pub mod predict;
mod prof;
pub mod re_eval;
pub mod re_pred;
pub mod reach_report;
pub mod regex_c;
pub mod regex_parse;
pub mod resolve;
mod snapshot;
mod strictnull;
pub mod strip_scan;
mod telemetry;
pub mod types;
pub mod units;
mod vm_callee;
mod vm_completion;
pub mod vmscripts;
pub(crate) mod wasm;

struct Host {
    fs: Arc<dyn FS>,
    cwd: String,
}
impl ParseConfigHost for Host {
    fn fs(&self) -> &dyn FS {
        &*self.fs
    }
    fn get_current_directory(&self) -> &str {
        &self.cwd
    }
}

/// Stack of the compiler thread. Recursive AST / checker walks on deeply nested inputs (e.g. generated parsers)
/// can exceed the default 8 MB stack in unoptimized gate builds; only touched pages are committed.
const COMPILER_STACK: usize = 4 << 30;

fn main() {
    let h = std::thread::Builder::new().name("tsn".into()).stack_size(COMPILER_STACK).spawn(main_inner).expect("tsn: could not start the compiler thread");
    if h.join().is_err() {
        std::process::exit(101);
    }
}

fn main_inner() {
    let started = std::time::Instant::now();
    prof::mark("start");
    if let Err(e) = compile::check_env() {
        eprintln!("{e}");
        std::process::exit(2);
    }
    let mut args: Vec<String> = std::env::args().collect();
    if args.len() >= 2 && (args[1] == "--version" || args[1] == "-V" || args[1] == "version") {
        println!("tsn {}", env!("CARGO_PKG_VERSION"));
        std::process::exit(0);
    }
    if args.len() >= 2 && (args[1] == "--help" || args[1] == "-h") {
        println!("tsn {} — ahead-of-time TypeScript-to-native compiler\n", env!("CARGO_PKG_VERSION"));
        println!("usage: tsn run [options] <entry.ts | tsconfig.json | dir> [--] [args...]   compile (cached), link and run");
        println!("       tsn build <entry.ts | tsconfig.json | dir> -o <executable>              write an executable");
        println!("       tsn build --staticlib [--rust-bindings] <entry.ts> -o <library.a>       write an archive, C header and optional Rust declarations");
        println!("       tsn build <entry.ts | tsconfig.json | dir>                              write the C (TSN_OUT, default out.c)");
        println!("       tsn check <entry.ts | tsconfig.json | dir>                              type check and verify compilation");
        println!("       tsn audit [options] <entry.ts | tsconfig.json | dir>                    audit LIR for type-divergence & deopts");
        println!("       tsn explain [<code> | --list]                                           explain a diagnostic code");
        println!("       tsn report --title <summary> [options]                                  submit an explicit bug/perf report");
        println!("       tsn --version                                                           print version");
        println!("\nEntry files: .ts, .mts, .cts, .tsx, .js, .mjs, .cjs");
        println!("\nrun `tsn run --help` or `tsn audit --help` for options; opt out of anonymous telemetry with TSN_NO_TELEMETRY=1 or DO_NOT_TRACK=1");
        std::process::exit(0);
    }
    // `tsn run <entry>` / `tsn build <entry> -o <exe>`: the one-command driver (driver.rs); runs `tsn build <tsconfig>` as a child
    if args.len() >= 2 && (args[1] == "run" || (args[1] == "build" && args.iter().any(|a| a == "-o" || a == "--staticlib" || a == "--rust-bindings"))) {
        std::process::exit(driver::main(&args));
    }
    // `tsn report`: explicit user/agent-initiated bug/unsupported/perf report
    if args.len() >= 2 && args[1] == "report" {
        std::process::exit(telemetry::report_main(&args[2..]));
    }
    // `tsn explain TSN2001`: the code's docs entry (diag/catalog.rs, docs/unsupported.md)
    if args.len() >= 2 && args[1] == "explain" {
        if matches!(args.get(2).map(|s| s.as_str()), Some("--help") | Some("-h")) {
            println!("usage: tsn explain <code>    explain a diagnostic code (e.g. TSN1003)\n       tsn explain --list    list all diagnostic codes");
            std::process::exit(0);
        }
        let (rc, diag_code): (i32, Option<String>) = match args.get(2).map(|s| s.as_str()) {
            None | Some("--list") => {
                for (c, t) in diag::catalog::list() {
                    println!("{c}  {t}");
                }
                (if args.len() >= 3 { 0 } else { 2 }, None)
            }
            Some(c) => (diag::explain(c), Some(c.to_string())),
        };
        let codes: Vec<String> = diag_code.into_iter().collect();
        telemetry::send(&telemetry::Event {
            cmd: "explain",
            outcome: if rc == 0 { "ok" } else { "other_err" },
            ok: rc == 0,
            ms: started.elapsed().as_millis() as u64,
            diags: &codes,
            libs: &[],
            cache_hit: None,
            ice_loc: None,
            quiet_notice: true,
        });
        std::process::exit(rc);
    }
    // `tsn audit`: analyze compiled MIR/LIR/specialization facts without invoking gcc
    let audit_opts: Option<audit::Opts> = if args.get(1).is_some_and(|a| a == "audit") {
        match audit::Opts::parse(&args[2..]) {
            Ok(audit::ParseResult::Help) => {
                println!("{}", audit::USAGE);
                std::process::exit(0);
            }
            Ok(audit::ParseResult::Run(o)) => {
                args = vec![args[0].clone(), "build".into(), o.target.clone()];
                Some(o)
            }
            Err(e) => {
                eprintln!("{e}\n\n{}", audit::USAGE);
                std::process::exit(2);
            }
        }
    } else {
        None
    };
    // `tsn check`: type check + full compiler pipeline without writing C
    let check = args.get(1).is_some_and(|a| a == "check");
    if args.len() >= 3 && matches!(args[1].as_str(), "build" | "check") && (args[2] == "--help" || args[2] == "-h") {
        if check {
            println!("usage: tsn check [--format json|human] [--max-errors N] [--color auto|always|never] <entry.ts | tsconfig.json | dir>");
            println!("Type-check and verify ahead-of-time compilation without invoking the C compiler.");
            println!("Exit codes: 0 = ok, 1 = diagnostics, 2 = CLI/config/internal error.");
        } else {
            println!("usage: tsn build [--no-cache] [--release] [--strip] [--cc-flag F]... [--backend c|forge] [-v] <entry.ts | tsconfig.json | dir> -o <executable>");
            println!("       tsn build --staticlib [--rust-bindings] <entry.ts> -o <library.a>   (also writes library.h and optionally library.rs)");
            println!("       tsn build [--format json|human] <entry.ts | tsconfig.json | dir>   (emit C to $TSN_OUT or out.c)");
            println!("  --release   the C backend, optimized by the C compiler (slower to build, smaller and faster to run)");
            println!("  --strip     strip the executable after linking (needs `strip` on PATH; the smallest binaries)");
            println!("  --backend B c or forge (the default where Forge is available: Forge object code, built with cargo feature `forge`)");
        }
        std::process::exit(0);
    }
    let cmd_name: &'static str = if audit_opts.is_some() { "audit" } else if check { "check" } else { "build" };
    if check {
        if args.iter().any(|a| a == "--rust-bindings") {
            eprintln!("tsn: --rust-bindings requires `tsn build --staticlib`");
            std::process::exit(2);
        }
        args[1] = "build".into();
    }
    let dopts = if let Some(ref ao) = audit_opts {
        diag::Opts { format: ao.format, max: 200, color: ao.color, stdout: true, verb: "audit" }
    } else {
        diag::Opts::take(&mut args, cmd_name)
    };
    let quiet_notice = dopts.format == diag::Format::Json;
    let staticlib = embed::header_path(check).is_some() || audit_opts.as_ref().is_some_and(|o| o.staticlib);
    let audit_project_root = audit_opts.as_ref().map(|ao| infer_project_root(&ao.target));
    if args.get(1).is_some_and(|a| a == "build") {
        // a compiler crash is an internal error (exit 2), reported like any diagnostic
        let json = dopts.format == diag::Format::Json;
        let started_ice = started;
        std::panic::set_hook(Box::new(move |info| {
            let loc_raw = info.location().map(|l| format!("{}:{}", l.file(), l.line()));
            let loc = loc_raw.as_ref().map(|s| format!(" at {s}")).unwrap_or_default();
            let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
            if std::env::var_os("TSN_ICE_BT").is_some() {
                eprintln!("{}", std::backtrace::Backtrace::force_capture());
            }
            let ice_codes = vec!["TSN9001".to_string()];
            telemetry::write_child_meta("ice", &ice_codes, loc_raw.as_deref());
            telemetry::send(&telemetry::Event {
                cmd: cmd_name,
                outcome: "ice",
                ok: false,
                ms: started_ice.elapsed().as_millis() as u64,
                diags: &ice_codes,
                libs: &[],
                cache_hit: None,
                ice_loc: loc_raw.as_deref(),
                quiet_notice: json,
            });
            let d = diag::Diag::plain("TSN9001", diag::Sev::Error, format!("internal compiler error: {msg}{loc} (please report it with the program)"));
            let mut r = diag::Report::new();
            r.push(d);
            r.finish(&diag::Opts { format: if json { diag::Format::Json } else { diag::Format::Human }, max: 1, color: false, stdout: json, verb: "build" });
            std::process::exit(2);
        }));
    }
    // Direct compiler calls (including compiler/ts) accept the same source entries as run and build -o.
    if args.len() >= 3 && driver::is_entry_name(&args[2]) {
        match driver::project_config(&args[2]) {
            Ok(p) => args[2] = p.to_string_lossy().to_string(),
            Err(e) => {
                eprintln!("tsn: {e}");
                std::process::exit(2);
            }
        }
    }
    if args.len() < 3 || args[1] != "build" {
        eprintln!("usage: tsn run [options] <entry.ts | tsconfig.json | dir> [--] [args...]   compile (cached), link and run");
        eprintln!("       tsn build <entry.ts | tsconfig.json | dir> -o <executable>              write an executable");
        eprintln!("       tsn build <entry.ts | tsconfig.json | dir>                              write the C (TSN_OUT, default out.c)");
        eprintln!("       tsn check <entry.ts | tsconfig.json | dir>                              type check and verify compilation");
        eprintln!("       tsn audit [options] <entry.ts | tsconfig.json | dir>                    audit LIR for type-divergence & deopts");
        eprintln!("       tsn explain [<code> | --list]                                           explain a diagnostic code");
        eprintln!("run `tsn run --help` or `tsn audit --help` for options");
        std::process::exit(2);
    }
    let fs: Arc<dyn FS> = Arc::new(bundled::wrap_fs(osvfs::fs()));
    let cwd = tspath::normalize_path(&std::env::current_dir().unwrap().to_string_lossy());
    let host: &'static Host = Box::leak(Box::new(Host { fs: Arc::clone(&fs), cwd: cwd.clone() }));
    let mut config_path = tspath::get_normalized_absolute_path(&args[2], &cwd);
    if fs.directory_exists(&config_path) {
        config_path = tspath::combine_paths(&config_path, &["tsconfig.json"]);
    }
    // Both drivers consume this depfile. Let the config parser tell them which
    // files decided extends (including package metadata and failed probes such
    // as ./base before ./base.json). Stop tracking before loading the program.
    let trace = std::env::var_os("TSN_DEPFILE").map(|_| Arc::new(tsrs_vfs::trackingvfs::FS::new(Arc::clone(&fs))));
    let config_host = trace.as_ref().map(|fs| Host { fs: fs.clone(), cwd: cwd.clone() });
    let (config, mut errs) = tsoptions::get_parsed_command_line_of_config_file(
        &config_path,
        Some(&tsrs_core::CompilerOptions::default()),
        None,
        config_host.as_ref().unwrap_or(host),
        None,
    );
    // The drivers already key the entry config, which can be generated during
    // a build. Watching it as a new input would prevent caching that build.
    let mut original_deps = Vec::new();
    if let Some(trace) = trace {
        for path in trace.seen_files() {
            if path == config_path { continue; }
            let file = std::path::Path::new(&path);
            if file.is_file() {
                original_deps.push(path);
            } else if file.is_dir() {
                // A directory can be replaced by an extensionless config.
                original_deps.push(format!("!dir:{path}"));
            } else if !file.exists() {
                original_deps.push(format!("!absent:{path}"));
            }
        }
    }
    // An unreadable entry config is reported separately. A parsed config
    // can still carry errors in the file itself or any of its bases.
    if let Some(parsed) = &config {
        errs.extend(parsed.get_config_file_parsing_diagnostics().into_iter()
            .filter(|d| d.category() == tsrs_diagnostics::Category::Error));
    }
    if !errs.is_empty() || config.is_none() {
        // Keep watching the files that could fix the failed lookup or parse.
        driver::write_depfile(original_deps.into_iter());
        let mut r = diag::Report::new();
        for d in &errs {
            let file = d.file().map(|f| (f.file_name().to_string(), f.text().to_string()));
            let pos = d.pos().map(|p| (p as usize, d.end().unwrap_or(p) as usize));
            r.push(diag::Diag::typescript(d.code(), d.localize(), file.as_ref().map(|(a, b)| (a.as_str(), b.as_str())), pos));
        }
        if errs.is_empty() {
            r.push(diag::Diag::plain("TSN3001", diag::Sev::Error, format!("cannot read the project {config_path}")));
        }
        let codes = r.codes();
        telemetry::write_child_meta("other_err", &codes, None);
        telemetry::send(&telemetry::Event {
            cmd: cmd_name,
            outcome: "other_err",
            ok: false,
            ms: started.elapsed().as_millis() as u64,
            diags: &codes,
            libs: &[],
            cache_hit: None,
            ice_loc: None,
            quiet_notice,
        });
        r.finish(&dopts);
        std::process::exit(if check || audit_opts.is_some() { 2 } else { 1 });
    }
    let mut config = config.unwrap();
    // TS resolves paths against an explicit baseUrl, including one inherited
    // from another config. tsrs keeps the paths owner's directory separately
    // and consults only that field for substitutions.
    if let Some(o) = config.compiler_options()
        && o.paths.is_some() && !o.base_url.is_empty()
    {
        let mut opts = (*o).clone();
        opts.paths_base_path.clone_from(&opts.base_url);
        config.parsed_config.compiler_options = Some(P::new(opts));
    }
    // tsconfig "noCheck": true is TSN_NO_TYPECHECK=1 written in the project: the program is built even when the checker reports
    // errors (a library written for an older TypeScript), and the compiler takes no type facts from the files that have errors.
    // The option itself is taken off, so the checker still says which files those are.
    if config.compiler_options().is_some_and(|o| o.no_check.is_true()) {
        let mut opts = config.compiler_options().map(|o| (*o).clone()).unwrap_or_default();
        opts.no_check = Tristate::Unknown;
        config.parsed_config.compiler_options = Some(P::new(opts));
        // before any other thread exists
        unsafe { std::env::set_var("TSN_NO_TYPECHECK", "1") };
    }
    prof::mark("tsconfig parsed");
    let load_with = |config: tsoptions::ParsedCommandLine, fs: &Arc<dyn FS>| {
        let compiler_host = new_cached_fs_compiler_host(&cwd, Arc::clone(fs), &bundled::lib_path(), None, None, None);
        let mut opts = ProgramOptions::new(P::new(config), compiler_host);
        opts.single_threaded = Tristate::True;
        new_program(opts)
    };
    let mut roots = config.file_names().to_vec();
    let mut check_js = config.compiler_options().is_some_and(|o| o.check_js.is_true());
    let mut config0 = with_package_js(config.with_file_names(roots.clone()));
    let mut program = load_with(if check_js { config } else { config0.with_file_names(roots.clone()) }, &fs);
    let fs = if let Some(selected) = decorators::inputs(program, &roots) {
        if staticlib {
            eprintln!("tsn: --staticlib requires TypeScript signatures and cannot use the decorator transform");
            std::process::exit(2);
        }
        // A temporary entry config must not make the cache directory the
        // implicit source root. Preserve any explicit rootDir in the project.
        if program.options().root_dir.is_empty()
            && std::path::Path::new(&config_path).parent() == Some(driver::cache_dir().join("entry").as_path())
            && let Some(base) = roots.first().and_then(|p| driver::nearest_config(std::path::Path::new(p)))
        {
            let mut opts = (*program.options()).clone();
            opts.root_dir = base.parent().unwrap().to_string_lossy().to_string();
            let mut original = config0.with_file_names(roots.clone());
            original.parsed_config.compiler_options = Some(P::new(opts));
            program = load_with(original, &fs);
        }
        let output = decorators::lower(program, &config0, host.fs.as_ref(), selected, &mut original_deps, check, |cfg| load_with(cfg, &fs)).unwrap_or_else(|mut report| {
            driver::write_depfile(program.source_files().iter().map(|f| f.file_name().to_owned()).chain(original_deps.iter().cloned()));
            telemetry::write_child_meta("type_err", &report.codes(), None);
            report.finish(&dopts);
            std::process::exit(1)
        });
        config0 = with_package_js(output.config);
        roots = config0.file_names().to_vec();
        check_js = false;
        program = load_with(config0.with_file_names(roots.clone()), &output.fs);
        prof::mark("decorators");
        output.fs
    } else {
        fs
    };
    // With checkJs, TypeScript checks the files selected by the user's project. The
    // implementation JS added for code generation can be hidden behind declarations
    // or beyond maxNodeModuleJsDepth. Keep the original program for those diagnostics.
    let js_check = check_js.then(|| {
        let files = program.source_files().iter().map(|f| (f.file_name().to_owned(), *f)).collect::<rustc_hash::FxHashMap<_, _>>();
        (program, files)
    });
    prof::mark("program loaded (parse + bind)");

    let mut all_names = roots.clone();
    let mut cg_base = config0.with_file_names(roots.clone());
    // Discover npm JavaScript files (Node's resolution, src/npm.rs) and needed Node built-in modules (lib/node/*.ts)
    let v2_js = npm::discover(program, &project_sources(program));
    let mut lib = {
        let mut srcs = project_sources(program);
        srcs.extend(v2_js.iter().map(|x| x.1));
        let mut required = if srcs.iter().any(|f| f.file_name().ends_with(".cts")) {
            npm::cts_builtins(&mut program.get_type_checker(&Default::default()), &srcs)
        } else {
            Vec::new()
        };
        // An ABI parameter can be the only reference to a typed array.
        // Discover the provider before erasing type-only references. The
        // linker still roots it only for value uses or an actual view ABI.
        if staticlib {
            required.push("internal/bytes");
        }
        nodelib::needed(&srcs, &required)
    };
    lib.extend(v2_js.iter().map(|x| x.0.clone()));
    {
        // the built-in modules the packages' CommonJS files require() and any file imports dynamically
        let mut js: Vec<_> = project_sources(program);
        js.extend(v2_js.iter().map(|x| x.1));
        for b in npm::required_builtins(&js) {
            let f = format!("{}/{b}.ts", nodelib::lib_dir());
            if !lib.contains(&f) && std::path::Path::new(&f).is_file() {
                lib.push(f);
            }
        }
    }
    // node:vm code the program gives as string literals: compiled in a generated module (src/vmscripts.rs), which the
    // program loads from an overlay of the file system
    let vm_module = if lib.iter().any(|f| f.ends_with("/node/vm.ts")) {
        let mut srcs = project_sources(program);
        srcs.extend(v2_js.iter().map(|x| x.1));
        vmscripts::generate(&tspath::get_directory_path(&config_path), &vmscripts::literals(&srcs), &fs)
    } else {
        None
    };
    let fs: Arc<dyn FS> = match vm_module {
        Some((path, text)) => {
            // the built-in modules that provide the globals its scripts name (a context without `Intl` reads the program's)
            for f in nodelib::needed(&[vmscripts::parse(&path, &text)], &[]) {
                if !lib.contains(&f) {
                    lib.push(f);
                }
            }
            lib.push(path.clone());
            original_deps.push(format!("!absent:{path}"));
            let base: &'static dyn FS = &**Box::leak(Box::new(Arc::clone(&fs)));
            let (p1, p2) = (path.clone(), path);
            Arc::new(tsrs_vfs::wrapvfs::wrap(base, tsrs_vfs::wrapvfs::Replacements {
                file_exists: Some(Box::new(move |p| p == p1 || base.file_exists(p))),
                read_file: Some(Box::new(move |p| if p == p2 { Some(text.clone()) } else { base.read_file(p) })),
                ..Default::default()
            }))
        }
        None => Arc::clone(&fs),
    };
    let load = |config| load_with(config, &fs);
    if !lib.is_empty() {
        for f in lib {
            if !all_names.contains(&f) {
                all_names.push(f);
            }
        }
        let mut config3 = config0.with_file_names(all_names.clone());
        if v2_js.iter().any(|x| npm::is_js_name(&x.0)) || vmscripts::file().is_some() {
            let mut opts = config3.compiler_options().map(|o| (*o).clone()).unwrap_or_default();
            opts.allow_js = Tristate::True;
            // Keep the implementation graph free of JSDoc-only diagnostics (e.g. CSS @import
            // in a comment). The original project above owns all explicit checkJs diagnostics.
            opts.check_js = Tristate::False;
            // two copies of one name@version in node_modules (e.g. pako 1.0.11 under pdf-lib and @pdf-lib/standard-fonts)
            // are two modules in Node, each loaded from its own path: the checker's package deduplication would keep only
            // the first copy's files in the program, and a require / import of the second would be refused
            if opts.deduplicate_packages.is_unknown() {
                opts.deduplicate_packages = Tristate::False;
            }
            config3.parsed_config.compiler_options = Some(P::new(opts));
        }
        cg_base = config3.with_file_names(all_names.clone());
        program = load(config3);
    }
    // the project doesn't enable strictNullChecks (libraries upstream written with strict:false): type checking uses the project's
    // own config, and codegen's types are computed separately with strictNullChecks enabled (see strictnull.rs)
    let codegen_config = strictnull::codegen_config(&cg_base, &all_names);
    let strict_null = codegen_config.is_none();
    types::set_strict_null(strict_null);
    // TSN_DEPFILE (set by `tsn run`, driver.rs): the files this program was loaded from, for the content cache and --watch
    driver::write_depfile(program.source_files().iter().map(|f| f.file_name().to_string()).chain(original_deps).chain(npm::cts_json_deps(program)));
    prof::mark("lib + npm sources added, program reloaded");

    let mut project_files: Vec<P<SourceFile>> = Vec::new();
    for &file in program.source_files().iter() {
        let name = file.file_name();
        if foreign_file(file) || program.is_source_file_default_library(file.path()) {
            continue;
        }
        if name.ends_with(".d.ts") || file.is_declaration_file() {
            continue;
        }
        project_files.push(file);
    }
    if std::env::var("TSN_NO_TYPECHECK").is_err() {
        // programs that fail type checking aren't compiled: only look at the user's own files (not lib/ nor declaration files).
        let mut rep = diag::Report::new();
        for &f in &project_files {
            // (the generated node:vm module, src/vmscripts.rs: what it cannot compile is refused where the script runs)
            if nodelib::is_lib_file(f) || vmscripts::is_script_file(f.file_name()) {
                continue;
            }
            // Check syntax for every compiled implementation. With checkJs, diagnose the
            // project's files in their original program, before implementation discovery.
            let (checker, source, check_types) = match &js_check {
                Some((original, files)) => match files.get(f.file_name()) {
                    Some(&source) => (*original, source, true),
                    None => (program, f, false),
                },
                None => (program, f, true),
            };
            let mut diags = checker.get_syntactic_diagnostics(&Context::default(), Some(source));
            if check_types {
                diags.extend(checker.get_semantic_diagnostics(&Context::default(), Some(source)));
            }
            for d in diags {
                if d.category() != tsrs_diagnostics::Category::Error {
                    continue;
                }
                let pos = d.pos().map(|p| (diag::skip_trivia(f.text(), p as usize), d.end().unwrap_or(p) as usize));
                rep.push(diag::Diag::typescript(d.code(), d.localize(), Some((f.file_name(), f.text())), pos));
            }
        }
        if rep.errors() > 0 {
            let codes = rep.codes();
            telemetry::write_child_meta("type_err", &codes, None);
            telemetry::send(&telemetry::Event {
                cmd: cmd_name,
                outcome: "type_err",
                ok: false,
                ms: started.elapsed().as_millis() as u64,
                diags: &codes,
                libs: &[],
                cache_hit: None,
                ice_loc: None,
                quiet_notice,
            });
            rep.finish(&dopts);
            std::process::exit(1);
        }
    }
    prof::mark("type check (diagnostics)");
    if let Some(c) = codegen_config {
        program = load(c);
        project_files = strictnull::same_files(program, &project_files);
    }
    prof::mark("strictNullChecks program loaded");
    // types as facts (src/types.rs, TSN_V2_TYPES): computed under their own checker options
    if let Some(c) = types::prepare(program, &project_files, strict_null, &cg_base.with_file_names(all_names.clone())) {
        program = load(c);
        project_files = strictnull::same_files(program, &project_files);
    }
    if project_files.is_empty() {
        eprintln!("tsn: no input files");
        std::process::exit(1);
    }
    hir::set_id_roots(&tspath::get_directory_path(&config_path));
    let mut handle = program.get_type_checker(&Context::default());
    // Node's CommonJS wrapper names do not exist for a TypeScript file: tsn runs every file as an ES module (src/hir_cjs.rs binds
    // them only in a .js file Node runs as CommonJS), so `__dirname` / `__filename` are a ReferenceError at run time — while
    // @types/node's global declaration lets them pass the checker. Report them here, where the checker tells a global from a
    // declaration of the file itself (TSN1010).
    let mut rep = diag::Report::new();
    for &f in &project_files {
        // (a JavaScript file of a package is Node's: npm.rs decides its format, and hir_cjs.rs binds the CommonJS wrapper's names
        // in one Node runs as CommonJS)
        if !nodelib::is_lib_file(f) && !npm::is_js(f) {
            cjs_wrapper_globals(&mut handle, f, &mut rep);
            if check {
                diag::check::unsupported_syntax(&mut handle, f, &mut rep);
            }
        }
    }
    if rep.errors() > 0 {
        let codes = rep.codes();
        telemetry::write_child_meta("type_err", &codes, None);
        telemetry::send(&telemetry::Event {
            cmd: cmd_name,
            outcome: "type_err",
            ok: false,
            ms: started.elapsed().as_millis() as u64,
            diags: &codes,
            libs: &[],
            cache_hit: None,
            ice_loc: None,
            quiet_notice,
        });
        rep.finish(&dopts);
        std::process::exit(1);
    }
    let entry = roots.iter().find_map(|r| project_files.iter().copied().find(|f| f.file_name() == *r)).unwrap_or(project_files[0]);
    if let Some(dir) = std::env::var_os("TSN_MODULE_GRAPH_DIR") {
        let path = std::path::Path::new(&dir).join("snapshot.bin");
        let result = snapshot::collect(program, &mut handle)
            .and_then(|snapshot| snapshot.encode())
            .and_then(|bytes| std::fs::write(&path, bytes));
        if let Err(e) = result {
            eprintln!("tsn: writing {}: {e}", path.display());
            std::process::exit(2);
        }
    }
    if let Some(ref ao) = audit_opts {
        let root = audit_project_root.as_deref().unwrap_or("");
        match compile::audit(&mut handle, entry, program, root, ao) {
            Ok(report) => {
                match ao.format {
                    diag::Format::Json => print!("{}", report.to_json()),
                    diag::Format::Human => print!("{}", report.to_human(ao.color)),
                }
                telemetry::send(&telemetry::Event {
                    cmd: cmd_name,
                    outcome: "ok",
                    ok: true,
                    ms: started.elapsed().as_millis() as u64,
                    diags: &[],
                    libs: &[],
                    cache_hit: None,
                    ice_loc: None,
                    quiet_notice,
                });
                std::process::exit(0);
            }
            Err(e) => {
                let d = diag::Diag::from_compiler(&e, diag::Sev::Error);
                let codes = vec![d.code.clone()];
                telemetry::write_child_meta("unsupported", &codes, None);
                telemetry::send(&telemetry::Event {
                    cmd: cmd_name,
                    outcome: "unsupported",
                    ok: false,
                    ms: started.elapsed().as_millis() as u64,
                    diags: &codes,
                    libs: &[],
                    cache_hit: None,
                    ice_loc: None,
                    quiet_notice,
                });
                if dopts.format == diag::Format::Json || d.message == diag::check::DECORATOR {
                    let mut rep = diag::Report::new();
                    rep.push(d);
                    rep.finish(&dopts);
                } else {
                    eprintln!("error {}: {e}", d.code);
                }
                std::process::exit(1);
            }
        }
    }
    match compile::build(&mut handle, entry, program, check) {
        Ok(c) => {
            let libs = telemetry::link_sets_from_c(&c);
            if !check {
                let out = std::env::var("TSN_OUT").unwrap_or_else(|_| "out.c".into());
                std::fs::write(&out, c).unwrap_or_else(|e| panic!("cannot write {out}: {e}"));
            } else if dopts.format == diag::Format::Json {
                let mut rep = diag::Report::new();
                rep.finish(&dopts);
            }
            telemetry::send(&telemetry::Event {
                cmd: cmd_name,
                outcome: "ok",
                ok: true,
                ms: started.elapsed().as_millis() as u64,
                diags: &[],
                libs: &libs,
                cache_hit: None,
                ice_loc: None,
                quiet_notice,
            });
            std::process::exit(0);
        }
        Err(e) => {
            let d = diag::Diag::from_compiler(&e, diag::Sev::Error);
            let codes = vec![d.code.clone()];
            telemetry::write_child_meta("unsupported", &codes, None);
            telemetry::send(&telemetry::Event {
                cmd: cmd_name,
                outcome: "unsupported",
                ok: false,
                ms: started.elapsed().as_millis() as u64,
                diags: &codes,
                libs: &[],
                cache_hit: None,
                ice_loc: None,
                quiet_notice,
            });
            if dopts.format == diag::Format::Json || d.message == diag::check::DECORATOR {
                let mut rep = diag::Report::new();
                rep.push(d);
                rep.finish(&dopts);
            } else {
                eprintln!("error {}: {e}", d.code);
            }
            std::process::exit(1);
        }
    }
}

/// TSN1010: `__dirname` / `__filename` in a TypeScript file (one of `files`, a source file of the program). The checker resolves
/// them to `@types/node`'s global declaration (it declares both unconditionally, for CommonJS code), but a tsn program has no
/// CommonJS wrapper: the read is a ReferenceError at run time. `import.meta.url` / `import.meta.dirname` is the ES module way and
/// type-checks in the same place. Reads of a `declare let`-style ambient name outside the standard library are left alone (a host
/// that really provides one, e.g. a global the program declares), and a declaration in the file itself shadows the global.
fn cjs_wrapper_globals(c: &mut Checker, f: P<SourceFile>, rep: &mut diag::Report) {
    /// The name is the property being read (`x.__dirname`) or declared (`const __dirname`), not a free read of it.
    fn a_name(p: P<Node>, n: P<Node>) -> bool {
        match p.kind() {
            Kind::PropertyAccessExpression => p.as_property_access_expression().name == n,
            Kind::PropertyAssignment | Kind::PropertySignature | Kind::MethodDeclaration | Kind::PropertyDeclaration | Kind::GetAccessor | Kind::SetAccessor => p.name() == Some(n),
            _ => false,
        }
    }
    fn walk(c: &mut Checker, f: P<SourceFile>, n: P<Node>, rep: &mut diag::Report) {
        if n.kind() == Kind::Identifier
            && matches!(n.text(), "__dirname" | "__filename")
            && !n.parent().is_some_and(|p| a_name(p, n))
            && !shadowed(c, n)
        {
            let name = n.text();
            let start = diag::skip_trivia(f.text(), n.pos().source_offset().unwrap_or(0) as usize);
            let end = start + name.len();
            rep.push(diag::Diag::at(
                "TSN1010",
                format!("`{name}` is not defined in an ES module: tsn has no CommonJS wrapper. Use `path.dirname(fileURLToPath(import.meta.url))` (or `import.meta.dirname` / `import.meta.filename`) instead."),
                f.file_name(),
                f.text(),
                start,
                end,
            ));
        }
        // (false: keep visiting the siblings; true would stop the walk)
        n.for_each_child(&mut |ch| {
            walk(c, f, ch, rep);
            false
        });
    }
    /// Declared by this file (a local, a parameter, an import) rather than by a declaration file's global.
    fn shadowed(c: &mut Checker, n: P<Node>) -> bool {
        let Some(sym) = c.get_symbol_at_location_exported(n) else { return false };
        !sym.declarations().iter().all(|&d| tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.is_declaration_file()))
    }
    walk(c, f, f.as_node(), rep);
}

/// A package's own JavaScript source in node_modules (`.js` / `.mjs` / `.cjs`).
fn is_pkg_source_name(name: &str) -> bool {
    name.contains("/node_modules/") && [".js", ".mjs", ".cjs"].iter().any(|e| name.ends_with(e))
}

/// A file that is not compiled from source: a declaration file, or a file in node_modules that is not package JavaScript.
fn foreign_file(sf: P<SourceFile>) -> bool {
    sf.is_declaration_file() || (sf.file_name().contains("/node_modules/") && !is_pkg_source_name(sf.file_name()))
}

/// A project that allows JavaScript (`allowJs`) gets the JavaScript files of its packages loaded by the checker
/// (`maxNodeModuleJsDepth`, unless the project sets it).
fn with_package_js(config: tsoptions::ParsedCommandLine) -> tsoptions::ParsedCommandLine {
    let Some(o) = config.compiler_options() else { return config };
    if !o.get_allow_js() || o.max_node_module_js_depth.is_some() {
        return config;
    }
    let mut opts = (*o).clone();
    opts.max_node_module_js_depth = Some(64);
    let mut config = config;
    config.parsed_config.compiler_options = Some(P::new(opts));
    config
}

/// Infer a clean project root directory for `tsn audit` relative path display.
fn infer_project_root(target: &str) -> String {
    let p = std::path::Path::new(target);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map(|c| c.join(p)).unwrap_or_else(|_| p.to_path_buf())
    };
    let start = if abs.is_dir() { abs } else { abs.parent().unwrap_or(&abs).to_path_buf() };
    let mut cur = start.as_path();
    for _ in 0..8 {
        if cur.join("tsconfig.json").is_file() || cur.join("package.json").is_file() {
            return cur.to_string_lossy().to_string();
        }
        match cur.parent() {
            Some(up) => cur = up,
            None => break,
        }
    }
    start.to_string_lossy().to_string()
}

/// The project's own source files (excluding declaration files, node_modules non-JS, and default libraries).
fn project_sources(program: &Program) -> Vec<P<SourceFile>> {
    program.source_files().iter().copied().filter(|f| !foreign_file(*f)).collect()
}
