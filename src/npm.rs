//! npm packages in v2 (docs/REPORT-v2npm.md): the program runs the JavaScript a package publishes, compiled like any
//! other module. No stubs, no copied sources: the checker's `.d.ts` only types user code, and is never lowered.
//! - Which file implements a specifier is Node's resolution (resolve.rs), applied to every bare specifier (not a built-in
//!   module) and to every specifier inside a JavaScript file; other imports of TypeScript files keep the checker's
//!   resolution (they are the user's own modules).
//! - `discover` finds the implementation files before the program is loaded (they are added as root files, allowJs);
//!   `Modules` maps each import site or require request to the loaded file for module_order and the HIR's linking by export name
//!   (hir_node.rs, the same mechanism as the built-in modules).
use super::resolve::{self, Format, Kind as RKind};
use rustc_hash::FxHashMap;
use std::path::Path;
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_compiler::Program;
use tsrs_core::{ModuleKind, ModuleResolutionKind, P};

pub fn is_js_name(name: &str) -> bool {
    name.ends_with(".js") || name.ends_with(".mjs") || name.ends_with(".cjs")
}

pub fn is_ts_name(name: &str) -> bool {
    !name.ends_with(".d.ts")
        && !name.ends_with(".d.mts")
        && !name.ends_with(".d.cts")
        && (name.ends_with(".ts") || name.ends_with(".mts") || name.ends_with(".cts") || name.ends_with(".tsx"))
}

pub fn is_text_name(name: &str) -> bool {
    name.ends_with(".txt") || name.ends_with(".md")
}

pub fn is_js(f: P<SourceFile>) -> bool {
    is_js_name(f.file_name())
}

/// Does Node's resolution (rather than the checker's) decide what `spec`, imported from file `from`, loads?
/// (JSON and raw text modules too: the checker's view of `.json`/`.txt`/`.md` is a type, v2 reads the file directly.)
pub fn handles(from: &str, spec: &str) -> bool {
    super::nodelib::builtin_name(spec).is_none()
        && (is_js_name(from) || !resolve::is_path_spec(spec) || spec.ends_with(".json") || is_text_name(spec) || (is_js_name(spec) && dir_of(from).join(spec).is_file()))
}

// Malformed attributes can have arbitrary expression values. Node::text() panics
// on most such nodes, even when type checking is disabled.
pub(crate) fn asset_attributes(decl: P<Node>) -> u32 {
    let list = match decl.kind() {
        Kind::ImportDeclaration => decl.as_import_declaration().attributes(),
        Kind::ExportDeclaration => decl.as_export_declaration().attributes(),
        _ => None,
    };
    let Some(list) = list else { return 0 };
    let mut flags = 0;
    for item in list.as_import_attributes().attributes().nodes() {
        let attr = item.as_import_attribute();
        if attr
            .name
            .is_some_and(|n| matches!(n.kind(), Kind::Identifier | Kind::StringLiteral) && n.text() == "type")
            && attr.value.kind() == Kind::StringLiteral
        {
            flags |= match attr.value.text() {
                "json" => 1,
                "text" => 2,
                _ => 0,
            };
        }
    }
    flags
}

/// `name` at `n` is bound by a declaration of this file (shadowing the CommonJS wrapper's binding)?
pub(crate) fn declared_here(c: &mut tsrs_checker::Checker, file: P<SourceFile>, n: P<Node>) -> bool {
    // In `{ exports }` the symbol on the name describes the property. Only
    // the value binding can tell us whether the wrapper parameter is shadowed.
    let sym = match n.parent() {
        Some(p) if p.kind() == Kind::ShorthandPropertyAssignment && p.name() == Some(n) => c.get_shorthand_assignment_value_symbol(Some(p)),
        _ => c.get_symbol_at_location_exported(n),
    };
    let Some(sym) = sym else { return false };
    sym.declarations().iter().any(|&d| {
        tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.file_name() == file.file_name())
            && matches!(d.kind(), Kind::VariableDeclaration | Kind::Parameter | Kind::BindingElement | Kind::FunctionDeclaration | Kind::ClassDeclaration | Kind::ImportSpecifier | Kind::ImportClause | Kind::NamespaceImport | Kind::FunctionExpression | Kind::ClassExpression)
    })
}

/// `require("lit")`: the string literal argument of a call of the identifier `require` with one argument (whether
/// `require` is the CommonJS wrapper's binding is the caller's question).
pub fn require_spec(n: P<Node>) -> Option<P<Node>> {
    if n.kind() != Kind::CallExpression {
        return None;
    }
    let c = n.as_call_expression();
    let args = c.arguments.nodes();
    (c.expression.kind() == Kind::Identifier && c.expression.text() == "require" && args.len() == 1 && matches!(args[0].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral)).then(|| args[0])
}

/// `f("lit")` / `o.f("lit")`: the string literal argument of a one-argument call of a name (a property) that may hold the
/// file's `require` (`names`; None: any plain name).
fn aliased_require_spec(n: P<Node>, names: &Option<rustc_hash::FxHashSet<String>>) -> Option<P<Node>> {
    if n.kind() != Kind::CallExpression {
        return None;
    }
    let c = n.as_call_expression();
    let args = c.arguments.nodes();
    if args.len() != 1 || !matches!(args[0].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) {
        return None;
    }
    let callee = c.expression;
    let hit = match (names, callee.kind()) {
        (None, k) => k == Kind::Identifier,
        (Some(s), Kind::Identifier) => s.contains(callee.text()),
        (Some(s), Kind::PropertyAccessExpression) => s.contains(callee.as_property_access_expression().name.text()),
        _ => false,
    };
    hit.then(|| args[0])
}

fn is_fn_kind(k: Kind) -> bool {
    matches!(k, Kind::FunctionDeclaration | Kind::FunctionExpression | Kind::ArrowFunction | Kind::MethodDeclaration | Kind::Constructor | Kind::GetAccessor | Kind::SetAccessor)
}

/// The names (of variables, parameters and properties, scopes not told apart) that may hold the `require` function of a
/// CommonJS file that uses it as a value: what `require` or another such name is assigned to, initializes, is the value of
/// in an object literal, or is passed as (the parameter at that position of the function called when it is written at
/// the call, else of every function of the file). None when a use is none of those (returned, put in an array,
/// destructured, spread …): then any plain name may hold it. A call the set misses stops the program at run time with
/// the specifier's name (hir_creq_value.rs), it never loads the wrong thing.
pub fn require_aliases(f: P<SourceFile>) -> Option<rustc_hash::FxHashSet<String>> {
    let mut names: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    let mut args: rustc_hash::FxHashSet<usize> = rustc_hash::FxHashSet::default();
    let mut fns: Vec<P<Node>> = Vec::new();
    walk(f.as_node(), &mut |n| {
        if is_fn_kind(n.kind()) {
            fns.push(n);
        }
    });
    let param = |k: P<Node>, i: usize, names: &mut rustc_hash::FxHashSet<String>| {
        if let Some(&p) = k.parameters().get(i)
            && let Some(nm) = p.name()
            && nm.kind() == Kind::Identifier
        {
            names.insert(nm.text().to_string());
        }
    };
    loop {
        let before = (names.len(), args.len());
        let mut any = false;
        walk(f.as_node(), &mut |n| {
            if any {
                return;
            }
            // a value that may be `require`: the name itself, a name of the set, a property of the set
            let holds = match n.kind() {
                Kind::Identifier => {
                    (n.text() == "require" || names.contains(n.text()))
                        && n.parent().is_some_and(|p| match p.kind() {
                            Kind::PropertyAccessExpression => p.as_property_access_expression().name != n,
                            Kind::ShorthandPropertyAssignment => true,
                            _ => p.name() != Some(n),
                        })
                }
                Kind::PropertyAccessExpression => names.contains(n.as_property_access_expression().name.text()),
                _ => false,
            };
            if !holds {
                return;
            }
            let mut cur = n;
            loop {
                let Some(p) = cur.parent() else { return };
                match p.kind() {
                    Kind::ParenthesizedExpression | Kind::AsExpression | Kind::NonNullExpression | Kind::SatisfiesExpression | Kind::TypeAssertionExpression => cur = p,
                    Kind::ConditionalExpression => {
                        if p.as_conditional_expression().condition == cur {
                            return;
                        }
                        cur = p
                    }
                    Kind::BinaryExpression => {
                        let b = p.as_binary_expression();
                        match b.operator_token.kind() {
                            Kind::AmpersandAmpersandToken | Kind::BarBarToken | Kind::QuestionQuestionToken => cur = p,
                            Kind::CommaToken if b.right.get() == cur => cur = p,
                            Kind::EqualsToken | Kind::BarBarEqualsToken | Kind::AmpersandAmpersandEqualsToken | Kind::QuestionQuestionEqualsToken if b.right.get() == cur => {
                                match b.left.kind() {
                                    Kind::Identifier => drop(names.insert(b.left.text().to_string())),
                                    Kind::PropertyAccessExpression => drop(names.insert(b.left.as_property_access_expression().name.text().to_string())),
                                    _ => any = true,
                                }
                                cur = p
                            }
                            _ => return,
                        }
                    }
                    Kind::VariableDeclaration | Kind::Parameter | Kind::PropertyDeclaration if p.initializer() == Some(cur) => {
                        match p.name() {
                            Some(nm) if matches!(nm.kind(), Kind::Identifier | Kind::StringLiteral) => drop(names.insert(nm.text().to_string())),
                            _ => any = true,
                        }
                        return;
                    }
                    Kind::PropertyAssignment if p.as_property_assignment().initializer() == cur => {
                        match p.name() {
                            Some(nm) if matches!(nm.kind(), Kind::Identifier | Kind::StringLiteral) => drop(names.insert(nm.text().to_string())),
                            _ => any = true,
                        }
                        return;
                    }
                    Kind::ShorthandPropertyAssignment => {
                        names.insert(cur.text().to_string());
                        return;
                    }
                    Kind::CallExpression | Kind::NewExpression => {
                        if p.expression() == Some(cur) {
                            return; // called: its result is not the function
                        }
                        let list = if p.kind() == Kind::CallExpression { p.as_call_expression().arguments.nodes() } else { p.arguments() };
                        let Some(i) = list.iter().position(|&a| a == cur) else {
                            any = true;
                            return;
                        };
                        if list[..i].iter().any(|a| a.kind() == Kind::SpreadElement) {
                            any = true;
                            return;
                        }
                        let mut callee = p.expression().unwrap();
                        while callee.kind() == Kind::ParenthesizedExpression {
                            callee = callee.expression().unwrap();
                        }
                        if matches!(callee.kind(), Kind::FunctionExpression | Kind::ArrowFunction) {
                            param(callee, i, &mut names);
                        } else {
                            args.insert(i);
                        }
                        return;
                    }
                    Kind::PropertyAccessExpression | Kind::ElementAccessExpression if p.expression() == Some(cur) => return,
                    Kind::TypeOfExpression | Kind::PrefixUnaryExpression | Kind::VoidExpression | Kind::DeleteExpression | Kind::ExpressionStatement | Kind::IfStatement | Kind::WhileStatement | Kind::DoStatement | Kind::ForStatement => return,
                    Kind::VariableDeclaration | Kind::Parameter | Kind::PropertyDeclaration | Kind::PropertyAssignment => return, // (a name position)
                    _ => {
                        any = true;
                        return;
                    }
                }
            }
        });
        if any {
            return None;
        }
        for &i in &args {
            for &k in &fns {
                param(k, i, &mut names);
            }
        }
        if (names.len(), args.len()) == before {
            return Some(names);
        }
    }
}

/// Feature detection on an optional loader extension (e.g. a bundler API).
/// Read the ordinary function object so prototype changes and aliases are visible.
/// The four Node loader properties have independent resolution and guards.
pub fn require_feature_probe(member: P<Node>) -> bool {
    member.kind() == Kind::PropertyAccessExpression
        && member.question_dot_token().is_none()
        && !matches!(member.as_property_access_expression().name.text(), "resolve" | "cache" | "main" | "extensions")
        && member.parent().is_some_and(|p| p.kind() == Kind::TypeOfExpression)
}

/// A CommonJS JavaScript file that mentions the name `require` other than in `require("lit")`: passed on (the UMD
/// wrapper's `factory(require, exports)`), stored (`var r = require`), called with a computed specifier. Syntactic
/// (whether the name is the wrapper's binding is decided in hir_cjs.rs); never an ES module.
pub fn uses_require_value(f: P<SourceFile>) -> bool {
    if !is_js(f) || f.file_name().ends_with(".mjs") || !f.text().contains("require") || has_esm_syntax(f) {
        return false;
    }
    let mut found = false;
    walk(f.as_node(), &mut |n| {
        if found || n.kind() != Kind::Identifier || n.text() != "require" {
            return;
        }
        found = n.parent().is_some_and(|p| match p.kind() {
            Kind::CallExpression => require_spec(p).is_none() || p.as_call_expression().expression != n,
            Kind::PropertyAccessExpression => p.expression() == Some(n) && require_feature_probe(p),
            // a declaration of the name, a property name
            _ => p.name() != Some(n) || p.kind() == Kind::ShorthandPropertyAssignment,
        });
    });
    found
}

/// A statically named .resolve or ["resolve"] member.
pub fn is_resolve_member(n: P<Node>) -> bool {
    match n.kind() {
        Kind::PropertyAccessExpression => n.as_property_access_expression().name.text() == "resolve",
        Kind::ElementAccessExpression => {
            let key = n.as_element_access_expression().argument_expression;
            matches!(key.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) && key.text() == "resolve"
        }
        _ => false,
    }
}

/// A detached resolver, a write to it, or a require passed to other code needs
/// one mutable property on the wrapper. Keep plain literal-only calls static.
/// The HIR binding check excludes a local or parameter named `require`.
pub fn uses_resolver_value(f: P<SourceFile>) -> bool {
    if !is_js(f) || f.file_name().ends_with(".mjs") || !f.text().contains("require") || has_esm_syntax(f) {
        return false;
    }
    let mut found = false;
    walk(f.as_node(), &mut |n| {
        if found || n.kind() != Kind::Identifier || n.text() != "require" {
            return;
        }
        found = n.parent().is_some_and(|p| match p.kind() {
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression if p.expression() == Some(n) => {
                is_resolve_member(p)
                    && (p.kind() == Kind::ElementAccessExpression || !p.parent().is_some_and(|g| g.kind() == Kind::CallExpression && g.as_call_expression().expression == p))
            }
            Kind::CallExpression => p.as_call_expression().expression != n,
            Kind::TypeOfExpression | Kind::PropertyAccessExpression => false,
            _ => p.name() != Some(n) || p.kind() == Kind::ShorthandPropertyAssignment,
        });
    });
    found
}

/// Only fold reads. An assignment (including a pattern, update or loop target)
/// or deletion anywhere in the file makes the property mutable for all reads.
fn meta_read(mut member: P<Node>) -> bool {
    while let Some(p) = member.parent().filter(|&p| tsrs_ast::is_outer_expression(p, tsrs_ast::OuterExpressionKinds::All)) {
        member = p;
    }
    !tsrs_ast::is_assignment_target(member) && !member.parent().is_some_and(|p| match p.kind() {
        Kind::DeleteExpression => true,
        Kind::CallExpression | Kind::NewExpression => p.expression() == Some(member),
        Kind::TaggedTemplateExpression => p.as_tagged_template_expression().tag == member,
        _ => false,
    })
}

/// Keep a real per-module object unless every use is a constant property read
/// or a direct call to `import.meta.resolve` (hir_meta.rs).
pub fn uses_meta_object(f: P<SourceFile>) -> bool {
    if !f.as_node().flags().intersects(tsrs_ast::NodeFlags::PossiblyContainsImportMeta) {
        return false;
    }
    let mut found = false;
    walk(f.as_node(), &mut |n| {
        if found || !tsrs_ast::is_import_meta(n) {
            return;
        }
        let constant = n.parent().is_some_and(|p| {
            p.kind() == Kind::PropertyAccessExpression && p.question_dot_token().is_none()
                && match p.as_property_access_expression().name.text() {
                    "url" | "filename" | "dirname" | "main" => meta_read(p),
                    "resolve" => p.parent().is_some_and(|g| g.kind() == Kind::CallExpression && g.as_call_expression().expression == p),
                    _ => false,
                }
        });
        found = !constant;
    });
    found
}

/// An ES module that calls `import.meta.resolve(expr)` with a runtime specifier or constructs an `import.meta` object
/// (whose `.resolve` method resolves at runtime via `node:module`'s `__importMetaResolve`).
pub fn uses_runtime_meta_resolve(f: P<SourceFile>) -> bool {
    if !f.as_node().flags().intersects(tsrs_ast::NodeFlags::PossiblyContainsImportMeta) {
        return false;
    }
    if uses_meta_object(f) {
        return true;
    }
    let mut found = false;
    walk(f.as_node(), &mut |n| {
        if found || n.kind() != Kind::CallExpression {
            return;
        }
        let c = n.as_call_expression();
        let callee = c.expression;
        if callee.kind() != Kind::PropertyAccessExpression {
            return;
        }
        let pa = callee.as_property_access_expression();
        if pa.name.text() != "resolve" || !tsrs_ast::is_import_meta(pa.expression) {
            return;
        }
        let args = c.arguments.nodes();
        if args.len() == 1 && !matches!(args[0].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) {
            found = true;
        }
    });
    found
}

#[test]
fn import_meta_main_requires_no_runtime_resolver_for_plain_reads() {
    for (source, object) in [
        ("if (import.meta.main) run();", false),
        ("if (!import.meta.main) returnValue();", false),
        ("const flags = [import.meta.main, import.meta.url];", false),
        ("const m = import.meta; m.main = false;", true),
        ("import /* gap */ .meta.main = false;", true),
        ("(import.meta.main as any) ||= true;", true),
        ("delete (import.meta.main);", true),
        ("import.meta.main++;", true),
        ("({ entry: import.meta.main } = flags);", true),
        ("[import.meta.main] = flags;", true),
        ("for (import.meta.main of flags) {}", true),
    ] {
        let opts = tsrs_ast::SourceFileParseOptions {
            file_name: "/test.ts".into(),
            path: tsrs_core::tspath::Path::new("/test.ts"),
            external_module_indicator_options: Default::default(),
        };
        let f = tsrs_parser::parse_source_file(opts, source, tsrs_core::ScriptKind::TS);
        assert_eq!(uses_meta_object(f), object, "{source}");
        assert_eq!(uses_runtime_meta_resolve(f), object, "{source}");
    }
}

/// `import("lit")` (also `import("lit" as string)`): the string literal specifier of a dynamic import with one argument.
pub fn dynamic_spec(n: P<Node>) -> Option<P<Node>> {
    if n.kind() != Kind::CallExpression {
        return None;
    }
    let c = n.as_call_expression();
    let args = c.arguments.nodes();
    if c.expression.kind() != Kind::ImportKeyword || args.len() != 1 {
        return None;
    }
    let mut a = args[0];
    while matches!(a.kind(), Kind::ParenthesizedExpression | Kind::AsExpression | Kind::SatisfiesExpression | Kind::NonNullExpression | Kind::TypeAssertionExpression) {
        a = a.expression()?;
    }
    matches!(a.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral).then_some(a)
}

/// `import(expr)` in `f` whose specifier is not a literal (one argument).
pub fn has_computed_import(f: P<SourceFile>) -> bool {
    let mut found = false;
    walk(f.as_node(), &mut |n| {
        if n.kind() == Kind::CallExpression && n.as_call_expression().expression.kind() == Kind::ImportKeyword && n.as_call_expression().arguments.nodes().len() == 1 && dynamic_spec(n).is_none() {
            found = true;
        }
    });
    found
}

/// The string literals of `f` that could be module specifiers a computed import() receives (paths, bare names).
pub fn string_specs(f: P<SourceFile>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    walk(f.as_node(), &mut |n| {
        if matches!(n.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) {
            let t = n.text();
            if !t.is_empty() && t.len() < 512 && !t.contains(char::is_whitespace) && !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        }
    });
    out
}

/// The literal specifiers of the dynamic imports in `f`.
pub fn dynamic_specs(f: P<SourceFile>) -> Vec<P<Node>> {
    let mut out = Vec::new();
    walk(f.as_node(), &mut |n| {
        if let Some(a) = dynamic_spec(n) {
            out.push(a);
        }
    });
    out
}

fn walk(n: P<Node>, f: &mut dyn FnMut(P<Node>)) {
    f(n);
    let mut kids = Vec::new();
    n.for_each_child(&mut |c| {
        kids.push(c);
        false
    });
    for c in kids {
        walk(c, f);
    }
}

/// Keep the TypeScript checker and initialization for .cts. Only use the
/// CommonJS loader for unshadowed literal references to local JSON or builtins.
pub(crate) fn cts_requires(c: &mut tsrs_checker::Checker, f: P<SourceFile>, mut visit: impl FnMut(P<Node>)) {
    if !f.file_name().ends_with(".cts") || f.is_declaration_file() {
        return;
    }
    walk(f.as_node(), &mut |n| {
        if let Some(a) = require_spec(n)
            && !declared_here(c, f, n.as_call_expression().expression)
        {
            visit(a);
        }
    });
}

pub fn cts_builtins(c: &mut tsrs_checker::Checker, files: &[P<SourceFile>]) -> Vec<&'static str> {
    let mut names = Vec::new();
    for &file in files {
        cts_requires(c, file, |a| {
            if let Some(name) = crate::nodelib::builtin_name(a.text()) && !names.contains(&name) {
                names.push(name);
            }
        });
    }
    names
}

fn cts_json_specs(c: &mut tsrs_checker::Checker, f: P<SourceFile>) -> Vec<P<Node>> {
    let mut specs = Vec::new();
    cts_requires(c, f, |a| {
        if resolve::is_path_spec(a.text()) && a.text().ends_with(".json") {
            specs.push(a);
        }
    });
    specs
}

/// These files are embedded by the HIR without becoming checker sources.
/// Record missing candidates in LOAD_AS_FILE order: adding a higher-priority
/// file must invalidate even an otherwise unchanged fallback. If the literal
/// is a directory the absence check fails, so a directory lookup is not cached.
pub fn cts_json_deps(program: &Program) -> impl Iterator<Item = String> + '_ {
    program.source_files().iter().copied().filter(|f| !f.is_declaration_file() && f.file_name().ends_with(".cts")).flat_map(move |f| {
        let mut c = program.get_type_checker(&Default::default());
        let dir = dir_of(f.file_name());
        let mut deps = Vec::new();
        for a in cts_json_specs(&mut c, f) {
            let path = resolve::normalize(&dir.join(a.text()));
            for ext in ["", ".js", ".json", ".node"] {
                let name = format!("{}{ext}", path.display());
                if std::path::Path::new(&name).is_file() {
                    deps.push(name);
                    break;
                }
                deps.push(format!("!absent:{name}"));
            }
        }
        deps
    })
}

/// The module specifiers a file loads: `import … from` / `import "…"` (not `import type`), `export … from`
/// (not `export type`), and in JavaScript files `require("lit")` anywhere, with the loader kind.
pub fn specifiers(f: P<SourceFile>) -> Vec<(P<Node>, RKind)> {
    let mut out = Vec::new();
    if is_js(f) {
        // a CommonJS file that uses `require` as a value may call it under another name: `f("lit")` counts too when `f`
        // may hold it (require_aliases)
        let aliased = uses_require_value(f).then(|| require_aliases(f));
        walk(f.as_node(), &mut |n| {
            if let Some(a) = require_spec(n).or_else(|| aliased.as_ref().and_then(|names| aliased_require_spec(n, names))) {
                out.push((a, RKind::Require));
            }
        });
    }
    out.extend(dynamic_specs(f).into_iter().map(|a| (a, RKind::Import)));
    for &s in f.as_node().statements() {
        match s.kind() {
            Kind::ImportDeclaration if !s.as_import_declaration().import_clause().is_some_and(|c| c.is_type_only()) => out.push((s.as_import_declaration().module_specifier(), RKind::Import)),
            Kind::ExportDeclaration if !s.as_export_declaration().is_type_only() => {
                if let Some(m) = s.as_export_declaration().module_specifier() {
                    out.push((m, RKind::Import))
                }
            }
            _ => {}
        }
    }
    out
}

/// `import(spec)` in file `f` where `spec` names a file that does not exist, or a package installed nowhere (Node rejects
/// with ERR_MODULE_NOT_FOUND).
pub fn dyn_not_found(f: P<SourceFile>, spec: &str) -> Option<Dyn> {
    if super::nodelib::builtin_name(spec).is_some() || spec.starts_with("node:") {
        return None;
    }
    let dir = dir_of(f.file_name());
    resolve::esm_missing_file(&resolve::OsFs, dir, spec)
        .map(|p| Dyn::NotFound(p.to_string_lossy().to_string()))
        .or_else(|| resolve::esm_missing_package(&resolve::OsFs, dir, spec).map(Dyn::PackageNotFound))
}

const REQUIRE_PREFIX: &str = "\0require\0";

/// The key of `require(spec)` of an ES module in `Modules::dynamic` (import() of the same specifier has its own entry).
pub fn require_key(spec: &str) -> String {
    format!("{REQUIRE_PREFIX}{spec}")
}

pub fn is_require_key(key: &str) -> bool {
    key.starts_with(REQUIRE_PREFIX)
}

/// A declaration the parser made from JSDoc (an `@overload` signature: a FunctionDeclaration without body); it is
/// not JavaScript Node runs.
pub fn jsdoc_signature(s: P<Node>) -> bool {
    s.flags().intersects(tsrs_ast::NodeFlags::Reparsed) || (s.kind() == Kind::FunctionDeclaration && s.body().is_none())
}

/// Static imports/exports or an `import.meta` anywhere in the file. The latter
/// also determines entry microtask order when there are no static imports.
pub fn has_esm_syntax(f: P<SourceFile>) -> bool {
    f.as_node().statements().iter().any(|s| {
        matches!(s.kind(), Kind::ImportDeclaration | Kind::ExportDeclaration | Kind::ExportAssignment)
            || s.modifiers().is_some_and(|m| m.nodes().iter().any(|x| x.kind() == Kind::ExportKeyword))
    }) || (f.as_node().flags().intersects(tsrs_ast::NodeFlags::PossiblyContainsImportMeta) && contains_import_meta(f.as_node()))
}

fn contains_import_meta(n: P<Node>) -> bool {
    tsrs_ast::is_import_meta(n) || n.for_each_child(&mut contains_import_meta)
}

fn dir_of(name: &str) -> &Path {
    Path::new(name).parent().unwrap_or(Path::new("/"))
}

/// Resolve a relative TypeScript import inside a `#imports`-discovered `.ts` module so its transitive
/// dependencies (built-ins, npm packages, nested `#imports`) are discovered before the program reloads.
fn resolve_ts_relative(dir: &Path, spec: &str) -> Option<std::path::PathBuf> {
    let base = resolve::normalize(&dir.join(spec));
    let mut cands = Vec::new();
    let s = base.to_string_lossy();
    if let Some(stem) = s.strip_suffix(".js").or_else(|| s.strip_suffix(".mjs")).or_else(|| s.strip_suffix(".cjs")) {
        for ext in [".ts", ".tsx", ".mts", ".cts"] {
            cands.push(std::path::PathBuf::from(format!("{stem}{ext}")));
        }
    } else if is_ts_name(&s) {
        cands.push(base.clone());
    } else {
        for ext in [".ts", ".tsx", ".mts", ".cts", "/index.ts", "/index.tsx"] {
            cands.push(std::path::PathBuf::from(format!("{s}{ext}")));
        }
    }
    cands.into_iter().find(|p| p.is_file()).map(|p| std::fs::canonicalize(&p).unwrap_or(p))
}

fn script_kind_of(name: &str) -> tsrs_core::ScriptKind {
    if name.ends_with(".tsx") {
        tsrs_core::ScriptKind::TSX
    } else if is_ts_name(name) {
        tsrs_core::ScriptKind::TS
    } else {
        tsrs_core::ScriptKind::JS
    }
}

/// Only TS static imports (including in-memory decorator output) get the
/// extension probing of bundlers and CommonJS. Node ESM stays exact.
pub fn ts_subpaths(program: &Program, f: P<SourceFile>) -> bool {
    let name = f.file_name();
    if !(name.ends_with(".ts") || name.ends_with(".tsx") || name.ends_with(".cts") || (name.ends_with(".js") && resolve::is_generated_js(name))) {
        return false;
    }
    program.options().get_module_resolution_kind() == ModuleResolutionKind::BUNDLER
        || program.get_emit_module_format_of_file(f) == ModuleKind::COMMON_JS
}

fn lookup_kind(probe: bool, spec: P<Node>, kind: RKind) -> RKind {
    if probe && kind == RKind::Import && resolve::is_package_subpath(spec.text()) && spec.parent().is_some_and(|p| matches!(p.kind(), Kind::ImportDeclaration | Kind::ExportDeclaration)) {
        RKind::TsImport
    } else {
        kind
    }
}

/// The JavaScript implementation files (and `#imports` runtime TypeScript targets chosen under Node's conditions
/// when the checker followed `"types"` / `"bundler"`) the program loads, transitively from `sources`: real paths,
/// with each file parsed (for the caller's own scans, e.g. the built-in modules a package uses).
/// Unresolvable specifiers are left to `Modules` (reported where they are imported).
pub fn discover(program: &Program, sources: &[P<SourceFile>]) -> Vec<(String, P<SourceFile>)> {
    let fs = resolve::OsFs;
    let mut r = resolve::Cached::new(&fs);
    let mut out: Vec<(String, P<SourceFile>)> = Vec::new();
    let mut work: Vec<(P<SourceFile>, bool)> = sources.iter().copied().filter(|f| !f.is_declaration_file()).map(|f| (f, false)).collect();
    let mut seen: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    let mut existing: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    for &(f, _) in &work {
        existing.insert(f.file_name().to_string());
        if let Ok(real) = std::fs::canonicalize(f.file_name()) {
            existing.insert(real.to_string_lossy().to_string());
        }
    }
    while let Some((f, from_hash_ts)) = work.pop() {
        let probe = ts_subpaths(program, f);
        for (spec, kind) in specifiers(f) {
            let text = spec.text();
            if crate::decorators::local_import(f.file_name(), text).is_some() {
                continue; // already loaded as a generated project root
            }
            let resolved = if handles(f.file_name(), text) {
                r.resolve(dir_of(f.file_name()), text, lookup_kind(probe, spec, kind)).ok()
            } else if from_hash_ts && resolve::is_path_spec(text) {
                resolve_ts_relative(dir_of(f.file_name()), text)
            } else {
                None
            };
            let Some(p) = resolved else { continue };
            let name = p.to_string_lossy().to_string();
            let ts_hash = (text.starts_with('#') || from_hash_ts) && is_ts_name(&name) && !existing.contains(&name);
            if (!is_js_name(&name) && !ts_hash) || !seen.insert(name.clone()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            let opts = tsrs_ast::SourceFileParseOptions { file_name: name.clone(), path: tsrs_core::tspath::Path::new(name.clone()), external_module_indicator_options: Default::default() };
            let sf = tsrs_parser::parse_source_file(opts, &text, script_kind_of(&name));
            out.push((name, sf));
            work.push((sf, ts_hash));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// What a specifier handled by Node's resolution loads, in the loaded program.
#[derive(Clone)]
pub enum Target {
    Esm(P<SourceFile>),
    /// a CommonJS file (runs through the CommonJS loader)
    Cjs(P<SourceFile>),
    /// a JSON file `require()` or a JSON module import reads (its real path)
    Json(String),
    /// a raw UTF-8 text asset file (`.txt`, `.md`, or `with { type: "text" }`) (its real path)
    Text(String),
    /// a native `.node` addon loaded by `require()` (throws ERR_DLOPEN_FAILED at runtime)
    NativeAddon(String),
}

impl Target {
    /// The loaded source file (None: JSON, raw text asset, or native addon).
    pub fn source(&self) -> Option<P<SourceFile>> {
        match self {
            Target::Esm(f) | Target::Cjs(f) => Some(*f),
            Target::Json(_) | Target::Text(_) | Target::NativeAddon(_) => None,
        }
    }
}

/// What a dynamic `import("m")` loads (mod.rs `build`).
#[derive(Clone)]
pub enum Dyn {
    /// the module, and the modules its evaluation runs (its static graph minus the modules the program's static graph
    /// has already run), in evaluation order
    Module { target: P<SourceFile>, eval: Vec<P<SourceFile>> },
    /// `node:x` with no such built-in module: the promise rejects (ERR_UNKNOWN_BUILTIN_MODULE)
    UnknownBuiltin,
    /// the specifier names a file that does not exist (resolve::esm_missing_file): the promise rejects with
    /// ERR_MODULE_NOT_FOUND naming that path
    NotFound(String),
    /// the specifier's package is not installed (resolve::esm_missing_package): the promise rejects with
    /// ERR_MODULE_NOT_FOUND naming the package
    PackageNotFound(String),
    /// a graph v2 cannot evaluate there (a module with top-level await: the file): not compiled; the program stops,
    /// naming it, if the import() runs (satellite.js imports its emscripten builds this way and needs neither)
    Refused(String),
}

/// Resolution can reuse a path, but the loader and checker target belong to the
/// individual import or re-export. CommonJS requires still resolve by name.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Request {
    Import(P<Node>),
    Require(String),
}

/// Runtime targets and resolution failures for the program's module requests.
#[derive(Default, Clone)]
pub struct Modules {
    map: FxHashMap<(String, Request), Result<Target, resolve::Error>>,
    /// Files whose static imports can differ from dynamic imports of the same specifier.
    pub ts_subpaths: rustc_hash::FxHashSet<String>,
    /// the program's JavaScript files that run as CommonJS
    cjs: rustc_hash::FxHashSet<String>,
    /// JSON file → the file holding its module variable (the smallest name among its requirers)
    json_owner: FxHashMap<String, String>,
    /// raw text asset file → the file holding its module variable (the smallest name among its importers)
    text_owner: FxHashMap<String, String>,
    /// (importing file name, specifier) of each dynamic `import("lit")` → what it loads (Err: refused at the site)
    pub dynamic: FxHashMap<(String, String), Result<Dyn, String>>,
    /// what an `import(expr)` with a specifier computed at run time can load: the built-in modules in the program
    /// (name, what their import loads), by name; empty when the program has no such import (hir_meta.rs)
    pub computed: Vec<(&'static str, Dyn)>,
    /// per file with such an import: the program's modules its string literals name (relative / absolute paths, bare
    /// specifiers, resolved as an import from that file), with the specifier strings that load each (the literal, the
    /// absolute path, the file URL)
    pub computed_files: FxHashMap<String, Vec<(Vec<String>, Dyn)>>,
    /// modules whose evaluation guards itself with its "evaluated" flag (it may run from require() of an ES module
    /// before its turn in module order, hir_meta.rs)
    pub guarded: rustc_hash::FxHashSet<String>,
    /// Static import sites to check before a synchronous require(ESM)
    /// starts any module. Omit runtime providers and erased imports.
    pub require_deps: FxHashMap<P<SourceFile>, Vec<(P<SourceFile>, P<Node>)>>,
    /// Entry and completion for cycles and synchronously observable modules.
    pub cycle_events: FxHashMap<Vec<P<SourceFile>>, Vec<crate::module_components::CycleEvent>>,
    /// the CommonJS files with a `require` function object (uses_require_value)
    pub require_value: rustc_hash::FxHashSet<String>,
    /// A reachable CommonJS wrapper reads require.cache[key].
    pub require_cache: bool,
    /// Files visible through require.cache or require.main that may rebind module.
    pub module_rebound: rustc_hash::FxHashSet<String>,
    /// Report guarded CommonJS operations during check, even in uncalled functions.
    pub check_cjs: bool,
    /// CommonJS wrappers that expose a first-class `require.resolve`.
    pub resolver_value: rustc_hash::FxHashSet<String>,
    /// the modules with an `import.meta` object (uses_meta_object)
    pub meta_object: rustc_hash::FxHashSet<String>,
    /// the entry module's file name
    pub entry: String,
}

impl Modules {
    /// `c`: a bare specifier of a TypeScript file that the checker resolves to TypeScript source (not a declaration
    /// file; e.g. a workspace package mapped by `paths`) keeps the checker's resolution: it is the user's own code.
    pub fn new(c: &mut tsrs_checker::Checker, program: &Program) -> Modules {
        let files = program.source_files();
        let by_name: FxHashMap<&str, P<SourceFile>> = files.iter().map(|f| (f.file_name(), *f)).collect();
        let fs = resolve::OsFs;
        let mut r = resolve::Cached::new(&fs);
        let mut m = Modules::default();
        for &f in files {
            if is_js(f) && resolve::format(&fs, Path::new(f.file_name()), || has_esm_syntax(f)) == Format::Cjs {
                m.cjs.insert(f.file_name().to_string());
                if uses_resolver_value(f) {
                    m.resolver_value.insert(f.file_name().to_string());
                    m.require_value.insert(f.file_name().to_string());
                } else if uses_require_value(f) {
                    m.require_value.insert(f.file_name().to_string());
                }
            } else if !f.is_declaration_file() && uses_meta_object(f) {
                m.meta_object.insert(f.file_name().to_string());
            }
        }
        for &f in files {
            if f.is_declaration_file() || !(is_js(f) || is_ts_name(f.file_name())) {
                continue;
            }
            let probe = ts_subpaths(program, f);
            if probe {
                m.ts_subpaths.insert(f.file_name().to_owned());
            }
            let mut specs = specifiers(f);
            if f.file_name().ends_with(".cts") {
                specs.extend(cts_json_specs(c, f).into_iter().map(|a| (a, RKind::Require)));
            }
            for (spec, kind) in specs {
                let text = spec.text();
                let attrs = spec.parent().map_or(0, asset_attributes);
                let text_attr = kind == RKind::Import && attrs & 2 != 0;
                if !handles(f.file_name(), text) && !text_attr {
                    continue;
                }
                let lookup = lookup_kind(probe, spec, kind);
                let request = if kind == RKind::Require { Request::Require(text.to_string()) } else { Request::Import(spec) };
                let key = (f.file_name().to_string(), request);
                if m.map.contains_key(&key) {
                    continue;
                }
                let is_hash = text.starts_with('#');
                let mut checker_has_ts = || {
                    !is_js(f)
                        && kind != RKind::Require
                        && !text_attr
                        && !is_text_name(text)
                        && c.resolve_external_module_name_exported(spec, None).is_some_and(|sym| {
                            sym.declarations().iter().any(|d| {
                                d.kind() == Kind::SourceFile
                                    && !d.as_source_file_p().is_declaration_file()
                                    && !is_js(d.as_source_file_p())
                                    && !d.as_source_file_p().file_name().ends_with(".json")
                            })
                        })
                };
                // Bare workspace packages mapped by tsconfig `paths` keep the checker's resolution.
                // `#` subpath imports always resolve via `package.json` `"imports"` with Node runtime conditions
                // (excluding `"types"`), falling back to the checker only when `package.json` has no matching `#` entry.
                if !is_hash && checker_has_ts() {
                    continue;
                }
                let resolved = match crate::decorators::local_import(f.file_name(), text) {
                    Some(target) => Ok(target.into()),
                    None => r.resolve(dir_of(f.file_name()), text, lookup),
                };
                let t = match resolved {
                    Err(_) if is_hash && checker_has_ts() => continue,
                    Err(mut e) => {
                        e.0 = format!("v2: {} (Node's resolution)", e.0);
                        Err(e)
                    }
                    Ok(p) if kind == RKind::Require && !is_js(f) && !p.extension().is_some_and(|s| s == "json") => {
                        // A nominal JSON request can resolve to executable code.
                        Err(resolve::Error::new(format!("v2: .cts JSON require of {text} resolved to a non-JSON file")))
                    }
                    Ok(p) => {
                        let name = p.to_string_lossy().to_string();
                        let sf = by_name.get(name.as_str()).copied().or_else(|| {
                            files.iter().copied().find(|x| {
                                !x.is_declaration_file()
                                    && std::fs::canonicalize(x.file_name()).is_ok_and(|cp| cp.to_string_lossy() == name)
                            })
                        });
                        match sf {
                            _ if text_attr && kind == RKind::Import => Ok(Target::Text(name)),
                            // (the checker may have loaded the JSON file too)
                            _ if name.ends_with(".json") && kind == RKind::Import && attrs & 1 == 0 => {
                                Err(resolve::Error::new(format!("v2: module \"{text}\" is a JSON module imported without `with {{ type: \"json\" }}` (Node: ERR_IMPORT_ATTRIBUTE_MISSING)")))
                            }
                            _ if name.ends_with(".json") => Ok(Target::Json(name)),
                            _ if is_text_name(&name) && kind == RKind::Import => Ok(Target::Text(name)),
                            _ if name.ends_with(".node") && kind == RKind::Require => Ok(Target::NativeAddon(name)),
                            Some(t) if is_ts_name(&name) => Ok(Target::Esm(t)),
                            None if !is_js_name(&name) && !is_ts_name(&name) => Err(resolve::Error::new(format!("v2: module \"{text}\" resolves to {name}, which is not a JavaScript module"))),
                            None => Err(resolve::Error::new(format!("v2: module \"{text}\" ({name}) is not in the program"))),
                            Some(t) => match resolve::format(&fs, &p, || has_esm_syntax(t)) {
                                Format::Esm => Ok(Target::Esm(t)),
                                Format::Cjs => Ok(Target::Cjs(t)),
                                _ => Err(resolve::Error::new(format!("v2: module \"{text}\" ({name}): this kind of module"))),
                            },
                        }
                    }
                };
                m.map.insert(key, t);
            }
        }
        m
    }

    /// Allocate each embedded asset in exactly one emitted module. The checker
    /// also loads unreferenced project files and type-only dependencies. Letting
    /// one of those own a value would leave its global undefined at link time.
    pub fn assign_asset_owners(&mut self, emitted: &[P<SourceFile>]) {
        let files: rustc_hash::FxHashSet<&str> = emitted.iter().map(|f| f.file_name()).collect();
        for ((from, _), target) in &self.map {
            let (owners, path) = match target {
                Ok(Target::Json(path)) => (&mut self.json_owner, path),
                Ok(Target::Text(path)) => (&mut self.text_owner, path),
                _ => continue,
            };
            if files.contains(from.as_str()) {
                let owner = owners.entry(path.clone()).or_insert_with(|| from.clone());
                if from < owner {
                    owner.clone_from(from);
                }
            }
        }
    }

    /// What `spec` imported from file `from` loads; None when Node's resolution does not decide it (see `handles`).
    pub fn module(&self, from: &str, spec: P<Node>) -> Option<Result<Target, String>> {
        self.map.get(&(from.to_string(), Request::Import(spec))).cloned().map(|t| t.map_err(|e| e.0))
    }

    /// What `require(spec)` in file `from` loads (None: not a specifier of the program's JavaScript, or a built-in module).
    pub fn required(&self, from: &str, spec: &str) -> Option<Result<Target, resolve::Error>> {
        self.map.get(&(from.to_string(), Request::Require(spec.to_string()))).cloned()
    }

    pub fn is_cjs(&self, f: P<SourceFile>) -> bool {
        self.cjs.contains(f.file_name())
    }

    /// The resolved format, including package.json and any JS emitted for a decorated TS entry.
    pub fn has_cjs_entry(&self) -> bool {
        self.cjs.contains(&self.entry)
    }

    /// The JSON files whose module variable file `f` holds (sorted).
    pub fn json_owned(&self, f: P<SourceFile>) -> Vec<String> {
        let mut v: Vec<String> = self.json_owner.iter().filter(|(_, o)| o.as_str() == f.file_name()).map(|(j, _)| j.clone()).collect();
        v.sort();
        v
    }

    /// The raw text asset files whose module variable file `f` holds (sorted).
    pub fn text_owned(&self, f: P<SourceFile>) -> Vec<String> {
        let mut v: Vec<String> = self.text_owner.iter().filter(|(_, o)| o.as_str() == f.file_name()).map(|(t, _)| t.clone()).collect();
        v.sort();
        v
    }
}

/// The export names Node gives an ES module importing CommonJS file `f` besides `default` (cjs-module-lexer's
/// detection, on the syntax tree): `exports.x =` / `module.exports.x =` (also `["x"]`), `Object.defineProperty(exports,
/// "x", …)`, the keys of `module.exports = { a, b: c }`, and the names of re-exported modules (`module.exports =
/// require("m")`, `...require("m")` in that literal, `__exportStar(require("m"), exports)` / `__export(require("m"))`).
/// Sorted, without duplicates.
pub fn cjs_export_names(f: P<SourceFile>, m: &Modules) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = vec![f.file_name().to_string()];
    cjs_names_into(f, m, &mut out, &mut seen);
    out.sort();
    out.dedup();
    out.retain(|n| n != "default" && n != "module.exports");
    out
}

fn is_exports_obj(n: P<Node>) -> bool {
    match n.kind() {
        Kind::Identifier => n.text() == "exports",
        Kind::PropertyAccessExpression => {
            let pa = n.as_property_access_expression();
            pa.expression.kind() == Kind::Identifier && pa.expression.text() == "module" && pa.name.text() == "exports"
        }
        _ => false,
    }
}

fn is_module_exports(n: P<Node>) -> bool {
    n.kind() == Kind::PropertyAccessExpression && is_exports_obj(n) && n.as_property_access_expression().expression.text() == "module"
}

/// Skip whitespace and comments from byte `i` of `src`.
fn skip_trivia(src: &[u8], mut i: usize) -> usize {
    loop {
        while i < src.len() && (src[i] as char).is_ascii_whitespace() {
            i += 1;
        }
        if src[i..].starts_with(b"//") {
            while i < src.len() && src[i] != b'\n' {
                i += 1;
            }
        } else if src[i..].starts_with(b"/*") {
            i = src[i + 2..].windows(2).position(|w| w == b"*/").map_or(src.len(), |p| i + 2 + p + 2);
        } else {
            return i;
        }
    }
}

/// cjs-module-lexer's identifier(): an identifier at byte `i` (ASCII letters, digits after the first, `$`, `_`,
/// non-ASCII, `\` escapes); its end, or None.
fn lexer_identifier(src: &[u8], i: usize) -> Option<usize> {
    let start = |c: u8| c.is_ascii_alphabetic() || c == b'$' || c == b'_' || c >= 0x80 || c == b'\\';
    if i >= src.len() || !start(src[i]) {
        return None;
    }
    let mut j = i + 1;
    while j < src.len() && (start(src[j]) || src[j].is_ascii_digit()) {
        j += 1;
    }
    Some(j)
}

/// The export names cjs-module-lexer takes from `module.exports = { … }` (tryParseObjectLiteral): in order, a shorthand
/// `a`, `a: ident` / `"a": ident` (the value must start with an identifier; the name is kept, and scanning goes on only
/// if a `,` follows the identifier directly), `...require("m")` (a re-export) or `...ident`; anything else ends the scan
/// (a method still contributes the word before it: its name or `async`; checked against Node 24).
fn lexer_object_literal(text: &str, obj: P<Node>, out: &mut Vec<String>, reexports: &mut Vec<P<Node>>) {
    let src = text.as_bytes();
    let start_of = |n: P<Node>| skip_trivia(src, n.pos().source_offset().unwrap_or(0) as usize);
    for &p in obj.properties() {
        match p.kind() {
            Kind::ShorthandPropertyAssignment if p.as_shorthand_property_assignment().object_assignment_initializer.get().is_none() => out.push(p.name().unwrap().text().to_string()),
            Kind::PropertyAssignment => {
                let Some(k) = p.name() else { return };
                if !matches!(k.kind(), Kind::Identifier | Kind::StringLiteral) {
                    return;
                }
                // (a string key: only quotes, not a template)
                if k.kind() == Kind::StringLiteral && !matches!(src.get(start_of(k)), Some(b'"' | b'\'')) {
                    return;
                }
                let at = start_of(p.as_property_assignment().initializer());
                let Some(end) = lexer_identifier(src, at) else { return };
                out.push(k.text().to_string());
                if src.get(end) != Some(&b',') {
                    return;
                }
            }
            Kind::SpreadAssignment => {
                let x = p.expression().unwrap();
                if let Some(a) = require_spec(x) {
                    reexports.push(a);
                } else if x.kind() != Kind::Identifier {
                    return;
                }
            }
            // (Node 24's lexer: an accessor ends the scan with nothing)
            Kind::MethodDeclaration => {
                let at = start_of(p);
                if let Some(end) = lexer_identifier(src, at) {
                    let word = &text[at..end];
                    if p.name().is_some_and(|k| k.kind() == Kind::Identifier) || word == "async" {
                        out.push(word.to_string());
                    }
                }
                return;
            }
            _ => return,
        }
    }
}

fn cjs_names_into(f: P<SourceFile>, m: &Modules, out: &mut Vec<String>, seen: &mut Vec<String>) {
    let mut reexports: Vec<P<Node>> = Vec::new();
    let mut star_ids: Vec<String> = Vec::new();
    walk(f.as_node(), &mut |n| match n.kind() {
        Kind::BinaryExpression if n.as_binary_expression().operator_token.kind() == Kind::EqualsToken => {
            let b = n.as_binary_expression();
            let l = b.left;
            match l.kind() {
                Kind::PropertyAccessExpression if is_exports_obj(l.as_property_access_expression().expression) => out.push(l.as_property_access_expression().name.text().to_string()),
                Kind::ElementAccessExpression if is_exports_obj(l.as_element_access_expression().expression) => {
                    let a = l.as_element_access_expression().argument_expression;
                    if matches!(a.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) {
                        out.push(a.text().to_string());
                    }
                }
                _ if is_module_exports(l) => {
                    let mut r: P<Node> = b.right.get();
                    while r.kind() == Kind::ParenthesizedExpression {
                        r = r.expression().unwrap();
                    }
                    if let Some(a) = require_spec(r) {
                        reexports.push(a);
                    } else if r.kind() == Kind::ObjectLiteralExpression {
                        lexer_object_literal(f.text(), r, out, &mut reexports);
                    }
                }
                _ => {}
            }
        }
        Kind::CallExpression => {
            let c = n.as_call_expression();
            let args = c.arguments.nodes();
            let callee = c.expression;
            let callee_name = match callee.kind() {
                Kind::Identifier => callee.text().to_string(),
                Kind::PropertyAccessExpression => {
                    let pa = callee.as_property_access_expression();
                    if pa.expression.kind() == Kind::Identifier && pa.expression.text() == "Object" && pa.name.text() == "defineProperty" {
                        "Object.defineProperty".to_string()
                    } else {
                        pa.name.text().to_string()
                    }
                }
                _ => String::new(),
            };
            // Babel / preconstruct re-export (cjs-module-lexer): `Object.keys(_x).forEach(function (k) { … exports[k] = _x[k] /
            // Object.defineProperty(exports, k, …) … })` where `var _x = require("m")` (or a wrapper call of it)
            if callee_name == "forEach"
                && callee.kind() == Kind::PropertyAccessExpression
                && args.len() == 1
                && matches!(args[0].kind(), Kind::FunctionExpression | Kind::ArrowFunction)
                && let keys = callee.as_property_access_expression().expression
                && keys.kind() == Kind::CallExpression
                && let kc = keys.as_call_expression()
                && kc.expression.kind() == Kind::PropertyAccessExpression
                && kc.expression.as_property_access_expression().expression.kind() == Kind::Identifier
                && kc.expression.as_property_access_expression().expression.text() == "Object"
                && kc.expression.as_property_access_expression().name.text() == "keys"
                && let [x] = kc.arguments.nodes()[..]
                && x.kind() == Kind::Identifier
            {
                let mut writes = false;
                walk(args[0], &mut |e| writes |= is_exports_obj(e));
                if writes {
                    star_ids.push(x.text().to_string());
                }
            }
            match callee_name.as_str() {
                "Object.defineProperty" if args.len() >= 2 && is_exports_obj(args[0]) && matches!(args[1].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) => out.push(args[1].text().to_string()),
                "__exportStar" | "__export" if !args.is_empty() => {
                    if let Some(a) = require_spec(args[0]) {
                        reexports.push(a);
                    }
                }
                _ => {}
            }
        }
        _ => {}
    });
    if !star_ids.is_empty() {
        walk(f.as_node(), &mut |n| {
            if n.kind() == Kind::VariableDeclaration
                && let (Some(name), Some(mut init)) = (n.name(), n.initializer())
                && name.kind() == Kind::Identifier
                && star_ids.iter().any(|s| s == name.text())
            {
                // `_interopRequireWildcard(require("m"))` / `__importStar(require("m"))`
                if require_spec(init).is_none() && init.kind() == Kind::CallExpression && let [a] = init.as_call_expression().arguments.nodes()[..] {
                    init = a;
                }
                if let Some(a) = require_spec(init) {
                    reexports.push(a);
                }
            }
        });
    }
    for a in reexports {
        if let Some(Ok(t)) = m.required(f.file_name(), a.text()) {
            let Some(tf) = t.source() else { continue };
            if m.is_cjs(tf) && !seen.contains(&tf.file_name().to_string()) {
                seen.push(tf.file_name().to_string());
                cjs_names_into(tf, m, out, seen);
            }
        }
    }
}

/// The built-in modules the given files load through a `createRequire` function (hir_creq.rs): `r("lit")` where `r`
/// is declared in the same file `const r = createRequire(…)` / `= m.createRequire(…)`. Syntactic (an over-approximation
/// of what HIR recognizes: a built-in module listed here is only compiled into the program). Also the modules named by
/// `<x>.getBuiltinModule("lit")` calls.
pub fn created_require_builtins(files: &[P<SourceFile>]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for &f in files {
        if f.text().contains("getBuiltinModule") {
            walk(f.as_node(), &mut |n| {
                if n.kind() == Kind::CallExpression {
                    let c = n.as_call_expression();
                    let args = c.arguments.nodes();
                    if c.expression.kind() == Kind::PropertyAccessExpression
                        && c.expression.as_property_access_expression().name.text() == "getBuiltinModule"
                        && args.len() == 1
                        && matches!(args[0].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral)
                        && let Some(b) = super::nodelib::builtin_name(args[0].text())
                        && !out.contains(&b)
                    {
                        out.push(b);
                    }
                }
            });
        }
        if !f.text().contains("createRequire") {
            continue;
        }
        let mut names: Vec<String> = Vec::new();
        walk(f.as_node(), &mut |n| {
            if n.kind() == Kind::VariableDeclaration
                && let (Some(name), Some(init)) = (n.name(), n.initializer())
                && name.kind() == Kind::Identifier
                && init.kind() == Kind::CallExpression
            {
                let c = init.as_call_expression().expression;
                let named = match c.kind() {
                    Kind::Identifier => c.text() == "createRequire",
                    Kind::PropertyAccessExpression => c.as_property_access_expression().name.text() == "createRequire",
                    _ => false,
                };
                if named {
                    names.push(name.text().to_string());
                }
            }
        });
        if names.is_empty() {
            continue;
        }
        walk(f.as_node(), &mut |n| {
            if n.kind() != Kind::CallExpression {
                return;
            }
            let c = n.as_call_expression();
            let args = c.arguments.nodes();
            if c.expression.kind() == Kind::Identifier
                && names.iter().any(|x| x == c.expression.text())
                && args.len() == 1
                && matches!(args[0].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral)
                && let Some(b) = super::nodelib::builtin_name(args[0].text())
                && !out.contains(&b)
            {
                out.push(b);
            }
        });
    }
    out.sort();
    out
}

/// The built-in modules the given JavaScript files `require()` (their implementation files must be in the program
/// too, and run before the program's modules: Node's built-ins exist before any user code).
/// Also the built-in modules any file imports dynamically (`import("node:x")`).
pub fn required_builtins(files: &[P<SourceFile>]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for &f in files {
        let specs: Vec<P<Node>> = if is_js(f) { specifiers(f).into_iter().filter(|x| x.1 == RKind::Require).map(|x| x.0).chain(dynamic_specs(f)).collect() } else { dynamic_specs(f) };
        for spec in specs {
            if let Some(b) = super::nodelib::builtin_name(spec.text())
                && !out.contains(&b)
            {
                out.push(b);
            }
        }
    }
    out.sort();
    out
}
