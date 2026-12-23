//! A static import in a .cts caller sees TypeScript's CommonJS interop
//! view of an export assignment. Each import statement evaluates its own
//! helper once. The bindings read through that view on every use.
use super::*;

#[derive(Default)]
pub(super) struct Import {
    namespace: bool,
    default: bool,
    named: bool,
}

pub(super) fn source(c: &mut Checker, g: &Globals, file: P<SourceFile>, s: P<Node>) -> Option<DeclId> {
    use crate::compile::{ImportTarget, import_target};
    if !file.file_name().ends_with(".cts") || file.is_declaration_file() { return None; }
    let decl = s.as_import_declaration();
    if decl.import_clause()?.is_type_only() { return None; }
    // A package can supply different files for types and execution.
    // Use the same edge as the module evaluation graph.
    let f = match import_target(c, &g.node, &g.npm, file, decl.module_specifier(), false).ok()?? {
        ImportTarget::Checker(f) | ImportTarget::Npm(crate::npm::Target::Esm(f)) => f,
        _ => return None,
    };
    Some(decl_id(f.file_name(), cts_assignment(f)?))
}

fn e(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}

impl Lower<'_> {
    // Match the checker's local alias, never the spelling or the target
    // declaration. Two stars of the same unmarked value are distinct.
    pub(super) fn cts_binding(&mut self, n: P<Node>) -> Option<(P<Node>, P<Node>)> {
        if n.kind() != Kind::Identifier || !self.file.file_name().ends_with(".cts") { return None; }
        let sym = self.value_symbol(n)?;
        if !node::alias_without_value(sym) { return None; }
        let d = node::alias_decl(sym)?;
        if !matches!(d.kind(), Kind::ImportClause | Kind::NamespaceImport | Kind::ImportSpecifier)
            || tsrs_ast::is_type_only_import_or_export_declaration(d)
        {
            return None;
        }
        let mut s = d.parent()?;
        while s.kind() != Kind::ImportDeclaration { s = s.parent()?; }
        self.module_vars.contains(&self.decl(s)).then_some((s, d))
    }

    pub(super) fn cts_read(&mut self, n: P<Node>) -> Option<EK> {
        let (s, d) = self.cts_binding(n)?;
        let view = self.module_read(n, self.decl(s));
        let import = self.cts_imports.entry(s).or_default();
        let name = match d.kind() {
            Kind::NamespaceImport => {
                import.namespace = true;
                return Some(view);
            }
            Kind::ImportClause => "default".to_owned(),
            _ => d.property_name().or(d.name())?.text().to_owned(),
        };
        if name == "default" { import.default = true; } else { import.named = true; }
        Some(EK::Get(Box::new(e(view)), Key::Name(name)))
    }

    // Type erasure can change a mixed import into a named-only one or
    // remove it altogether. Select helpers after lowering all uses, then
    // put each initializer back at its original statement.
    pub(super) fn init_cts_imports(&mut self, m: &mut Module, sites: Vec<(usize, P<Node>, DeclId)>) -> Res<()> {
        if sites.is_empty() { return Ok(()); }
        let mut init = std::mem::take(&mut m.init).into_iter();
        let mut pos = 0;
        for (at, s, source) in sites {
            let Some(import) = self.cts_imports.remove(&s) else { continue };
            m.init.extend(init.by_ref().take(at - pos));
            pos = at;
            let helper = if import.namespace || (import.default && import.named) {
                Some("importStar")
            } else if import.default {
                Some("importDefault")
            } else {
                None
            };
            if !self.module_vars.contains(&source) {
                return self.err(s, "the target of a .cts import");
            }
            let raw = e(EK::Read(Var::Module(source)));
            let value = if let Some(name) = helper {
                let Some(&f) = self.node.files.get("internal/cts") else { return self.err(s, "missing internal/cts") };
                let Some(d) = self.node_export(f, name) else { return self.err(s, name) };
                let id = self.node_decl_id(s, d)?;
                e(EK::Call(Callee::Func(id), vec![raw]))
            } else {
                raw
            };
            let slot = self.decl(s);
            m.init.push(HStmt::Let(Var::Module(slot), Some(value)));
            self.tdz_mark(slot, &mut m.init);
        }
        m.init.extend(init);
        Ok(())
    }
}
