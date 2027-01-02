//! Source diagnostics specific to `tsn check`. Worker construction can still reach its runtime guard
//! through native compilation, which lets libraries catch that error and use their fallback.
use super::{Diag, Report, Sev, skip_trivia};
use std::collections::HashSet;
use crate::nodelib;
use tsrs_ast::{Kind, Node, OuterExpressionKinds, SourceFile, is_type_only_import_declaration, skip_outer_expressions};
use tsrs_checker::Checker;
use tsrs_core::P;

// The final runtime graph enforces this after decorator transforms. A
// type-only source can contain decorator syntax without emitting a body.
pub const DECORATOR: &str = "Decorator syntax reached code generation without lowering. Compile decorated JavaScript or dependency sources with TypeScript first.";

// Derive the Node diagnostics from the actual implementation in this
// installation. Only recognize an immediate, unconditional refusal. A guard
// for one option, a lazy getter, or an import alone must not reject a module.
#[derive(Default)]
pub struct RuntimeChecks {
    stubs: HashSet<(String, String, bool)>, // module, export, constructor
    gaps: HashSet<&'static str>,
    strict: bool,
}

impl RuntimeChecks {
    pub fn new(files: &[P<SourceFile>], strict: bool) -> Self {
        let mut checks = Self { strict, ..Self::default() };
        checks.gaps.extend(include_str!("builtin_gaps.txt").lines());
        let root = format!("{}/", nodelib::lib_dir());
        for f in files {
            let Some(module) = f.file_name().strip_prefix(&root).and_then(|s| s.strip_suffix(".ts")) else { continue };
            if !nodelib::BUILTINS.contains(&module) { continue; }
            for &d in f.as_node().statements() {
                let body = match d.kind() {
                    Kind::FunctionDeclaration => d.body(),
                    Kind::ClassDeclaration => d.members().iter().find(|m| m.kind() == Kind::Constructor).and_then(|m| m.body()),
                    _ => continue,
                };
                if !tsrs_ast::has_syntactic_modifier(d, tsrs_ast::ModifierFlags::Export) { continue; }
                let (Some(name), Some(body)) = (d.name(), body) else { continue };
                let Some(&first) = body.statements().first() else { continue };
                if !matches!(first.kind(), Kind::ExpressionStatement | Kind::ReturnStatement) { continue; }
                let Some(expr) = first.expression().filter(|n| n.kind() == Kind::CallExpression) else { continue };
                let target = expr.as_call_expression().expression;
                if target.kind() == Kind::Identifier && target.text() == "__tsn2_unsupported" {
                    checks.stubs.insert((module.to_owned(), name.text().to_owned(), d.kind() == Kind::ClassDeclaration));
                }
            }
        }
        checks
    }

    pub fn check(&self, c: &mut Checker, f: P<SourceFile>, rep: &mut Report) {
        self.walk(c, f, f.as_node(), rep);
    }

    fn walk(&self, c: &mut Checker, f: P<SourceFile>, n: P<Node>, rep: &mut Report) {
        if let Some((code, message)) = self.call(c, n) {
            let start = skip_trivia(f.text(), n.pos().source_offset().unwrap_or(0) as usize);
            let end = n.end().source_offset().unwrap_or(start as u32) as usize;
            let mut d = Diag::at(code, message, f.file_name(), f.text(), start, end);
            // Keep the existing Worker error. Other sites may be inside
            // optional code paths. Strict mode is an explicit policy on calls.
            if code != "TSN2042" && !self.strict {
                d.sev = Sev::Warning;
            }
            rep.push(d);
        }
        n.for_each_child(&mut |ch| {
            self.walk(c, f, ch, rep);
            false
        });
    }

    fn call(&self, c: &mut Checker, n: P<Node>) -> Option<(&'static str, String)> {
        let ctor = n.kind() == Kind::NewExpression;
        let target = match n.kind() {
            Kind::NewExpression => n.as_new_expression().expression,
            Kind::CallExpression if !tsrs_ast::is_optional_chain_root(n) => n.as_call_expression().expression,
            _ => return None,
        };
        let target = unwrap(target);
        let (base, member) = member_access(target).map_or((target, None), |(base, name)| (base, Some(name)));
        let base = unwrap(base);
        let (id, suffix) = match base.kind() {
            Kind::Identifier => (base, member.map(|m| format!(".{m}")).unwrap_or_default()),
            Kind::NewExpression => (unwrap(base.as_new_expression().expression), format!(".prototype.{}", member?)),
            _ => return None,
        };
        if id.kind() != Kind::Identifier { return None; }
        let symbol = c.get_symbol_at_location_exported(id)?;
        for &d in symbol.declarations() {
            if !matches!(d.kind(), Kind::ImportSpecifier | Kind::ImportClause | Kind::NamespaceImport)
                || is_type_only_import_declaration(d) { continue; }
            let module = nodelib::builtin_name(nodelib::alias_module_spec(d)?.text())?;
            let imported = (d.kind() == Kind::ImportSpecifier).then(|| d.property_name().or(d.name()).unwrap().text());
            let name = match (imported, member) {
                (Some(name), None) => name,
                (None | Some("default"), Some(name)) if base == id => name,
                _ => continue,
            };
            if ctor && module == "worker_threads" && name == "Worker" {
                return Some(("TSN2042", "Constructing a Worker from node:worker_threads is not supported yet.".into()));
            }
            if self.stubs.contains(&(module.to_owned(), name.to_owned(), ctor)) {
                return Some(("TSN2040", format!("node:{module}.{name} has no native implementation and reports ERR_TSN_UNSUPPORTED.")));
            }
        }
        let path = format!("{}{suffix}", id.text());
        if self.gaps.contains(path.as_str()) && !symbol.declarations().is_empty()
            && symbol.declarations().iter().all(|&d| tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.is_declaration_file()))
        {
            return Some(("TSN2041", format!("{path} is declared but absent from the tsn runtime. A direct call needs a polyfill or a fallback.")));
        }
        None
    }
}

fn unwrap(n: P<Node>) -> P<Node> {
    skip_outer_expressions(n, OuterExpressionKinds::All)
}

fn member_access(n: P<Node>) -> Option<(P<Node>, &'static str)> {
    match n.kind() {
        Kind::PropertyAccessExpression => {
            let access = n.as_property_access_expression();
            Some((access.expression, access.name.text()))
        }
        Kind::ElementAccessExpression => {
            let access = n.as_element_access_expression();
            let key = unwrap(access.argument_expression);
            matches!(key.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral).then(|| (access.expression, key.text()))
        }
        _ => None,
    }
}
