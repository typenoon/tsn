//! Source diagnostics specific to `tsn check`. Worker construction can still reach its runtime guard
//! through native compilation, which lets libraries catch that error and use their fallback.
use super::{Diag, Report, skip_trivia};
use crate::nodelib;
use tsrs_ast::{Kind, Node, OuterExpressionKinds, SourceFile, is_type_only_import_declaration, skip_outer_expressions};
use tsrs_checker::Checker;
use tsrs_core::P;

// The final runtime graph enforces this after decorator transforms. A
// type-only source can contain decorator syntax without emitting a body.
pub const DECORATOR: &str = "Decorator syntax reached code generation without lowering. Compile decorated JavaScript or dependency sources with TypeScript first.";

pub fn unsupported_syntax(c: &mut Checker, f: P<SourceFile>, rep: &mut Report) {
    fn walk(c: &mut Checker, f: P<SourceFile>, n: P<Node>, rep: &mut Report) {
        let diagnostic = match n.kind() {
            Kind::NewExpression if is_worker(c, n.as_new_expression().expression) => {
                Some(("TSN2042", "Constructing a Worker from node:worker_threads is not supported yet."))
            }
            _ => None,
        };
        if let Some((code, message)) = diagnostic {
            let start = skip_trivia(f.text(), n.pos().source_offset().unwrap_or(0) as usize);
            let end = n.end().source_offset().unwrap_or(start as u32) as usize;
            rep.push(Diag::at(code, message.into(), f.file_name(), f.text(), start, end));
        }
        n.for_each_child(&mut |ch| {
            walk(c, f, ch, rep);
            false
        });
    }

    walk(c, f, f.as_node(), rep);
}

fn is_worker(c: &mut Checker, expr: P<Node>) -> bool {
    let expr = skip_outer_expressions(expr, OuterExpressionKinds::All);
    match expr.kind() {
        Kind::Identifier => worker_threads_import(c, expr).is_some_and(|d| {
            d.kind() == Kind::ImportSpecifier && d.property_name().or(d.name()).is_some_and(|n| n.text() == "Worker")
        }),
        Kind::PropertyAccessExpression => {
            let access = expr.as_property_access_expression();
            access.name.text() == "Worker" && is_worker_threads_object(c, access.expression)
        }
        Kind::ElementAccessExpression => {
            let access = expr.as_element_access_expression();
            let key = skip_outer_expressions(access.argument_expression, OuterExpressionKinds::All);
            matches!(key.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral)
                && key.text() == "Worker"
                && is_worker_threads_object(c, access.expression)
        }
        _ => false,
    }
}

fn is_worker_threads_object(c: &mut Checker, expr: P<Node>) -> bool {
    let expr = skip_outer_expressions(expr, OuterExpressionKinds::All);
    worker_threads_import(c, expr).is_some_and(|d| match d.kind() {
        Kind::ImportClause | Kind::NamespaceImport => true,
        Kind::ImportSpecifier => d.property_name().or(d.name()).is_some_and(|n| n.text() == "default"),
        _ => false,
    })
}

// Inspect the declaration of the local binding so shadowed names and type-only imports are excluded.
fn worker_threads_import(c: &mut Checker, expr: P<Node>) -> Option<P<Node>> {
    if expr.kind() != Kind::Identifier {
        return None;
    }
    let symbol = c.get_symbol_at_location_exported(expr)?;
    symbol.declarations().iter().copied().find(|&d| {
        matches!(d.kind(), Kind::ImportSpecifier | Kind::ImportClause | Kind::NamespaceImport)
            && !is_type_only_import_declaration(d)
            && nodelib::alias_module_spec(d).is_some_and(|s| matches!(s.text(), "node:worker_threads" | "worker_threads"))
    })
}
