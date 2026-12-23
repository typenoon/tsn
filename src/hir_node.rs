//! HIR: bindings of Node's built-in modules and `__tsn2_` natives (src/nodelib.rs).
//! - An import binding whose import / re-export names a built-in module links to the same-named export of the
//!   implementation module (lib/node/<m>.ts), never to the @types/node declaration the checker resolved it to.
//! - A namespace import (`import * as fs from "fs"`), and a default import of a module whose implementation has no
//!   `default` export, are resolved statically at their member accesses (`fs.readFileSync` is the export itself).
//! - A global declared by @types/node that a built-in module implements (`process`) reads that module's export.
//! - A call of a `declare function __tsn2_xxx` (only in lib files) is `Callee::Native`: a direct C call.
use super::*;
use crate::nodelib;
use tsrs_ast::Symbol;

/// What `ns.name` of a namespace names (node_ns_member).
enum NsMember {
    Id(DeclId),
    Ns(P<SourceFile>),
}

/// What an import binding from a built-in module names.
#[derive(Clone, PartialEq)]
pub enum NodeBinding {
    /// Storage plus, for synthetic Node modules, the public export symbol.
    /// Two wrappers can expose the same implementation under distinct bindings.
    Decl(P<Node>, Option<P<Symbol>>),
    /// the implementation module itself (namespace import; default import without a `default` export)
    Namespace(P<SourceFile>),
    /// a module variable with no declaration of its own (a CommonJS module's export snapshot, hir_cjs.rs)
    Var(DeclId),
}

/// The alias declaration of `sym` (preferred when a symbol merges an alias such as `export * as X` with a type or
/// interface declaration), falling back to its first declaration.
pub(super) fn alias_decl(sym: P<Symbol>) -> Option<P<Node>> {
    let decls = sym.declarations();
    decls
        .iter()
        .copied()
        .find(|d| {
            matches!(
                d.kind(),
                Kind::ImportClause
                    | Kind::ImportSpecifier
                    | Kind::NamespaceImport
                    | Kind::ExportSpecifier
                    | Kind::NamespaceExport
                    | Kind::ImportEqualsDeclaration
                    | Kind::ExportAssignment
            )
        })
        .or_else(|| decls.first().copied())
}

pub(super) fn alias_without_value(sym: P<Symbol>) -> bool {
    sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) && !sym.flags().intersects(tsrs_ast::SymbolFlags::Value)
}

/// A class can have a runtime value even though an import or export
/// of it is erased. Test the alias itself before inspecting the target.
pub(super) fn type_only_alias(c: &mut Checker, sym: P<Symbol>) -> bool {
    alias_without_value(sym)
        && (c.get_type_only_alias_declaration(sym).is_some()
            || alias_decl(sym).is_some_and(tsrs_ast::is_type_only_import_or_export_declaration))
}

/// The checker follows pure aliases but stops when a re-export shares its name
/// with a type. Snapshot allocation and reads must agree on the value behind it.
pub(super) fn value_target(c: &mut Checker, mut sym: P<Symbol>) -> P<Symbol> {
    let mut seen = FxHashSet::default();
    while alias_without_value(sym) {
        let next = c.get_aliased_symbol(sym);
        // Only a further alias needs a cycle check. Ordinary imports allocate nothing here.
        if next == sym || !alias_without_value(next) || !seen.insert(next) || type_only_alias(c, next) {
            return next;
        }
        sym = next;
    }
    sym
}

/// A declaration may describe an actual JS implementation. Inspect the
/// import edge, since following the alias can skip a TS barrel's export * and
/// land directly on a .d.ts with no information about the runtime module.
pub(super) fn imports_esm(c: &mut Checker, npm: &crate::npm::Modules, sym: P<Symbol>) -> bool {
    let Some(d) = alias_decl(sym) else { return false };
    let Some(spec) = nodelib::alias_module_spec(d) else { return false };
    let Some(file) = tsrs_ast::get_source_file_of_node(d) else { return false };
    if let Some(target) = npm.module(file.file_name(), spec.text()) {
        return matches!(target, Ok(crate::npm::Target::Esm(t)) if !t.is_declaration_file());
    }
    c.resolve_external_module_name_exported(spec, None).is_some_and(|m| {
        m.declarations().iter().any(|d| d.kind() == Kind::SourceFile
            && !d.as_source_file_p().is_declaration_file() && !nodelib::is_lib_file(d.as_source_file_p()))
    })
}

/// Whether `sym` is an ambient global alias (e.g. `declare global { export import Bun = BunModule; }` in a `.d.ts`
/// file) rather than a user import in the current module.
pub(super) fn is_ambient_global_alias(sym: P<Symbol>) -> bool {
    let ds = sym.declarations();
    sym.flags().intersects(tsrs_ast::SymbolFlags::Alias)
        && !ds.is_empty()
        && ds.iter().all(|&d| {
            d.flags().intersects(tsrs_ast::NodeFlags::Ambient)
                || tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.is_declaration_file())
        })
}

impl Lower<'_> {
    pub(super) fn aliased_symbol(&mut self, sym: P<Symbol>) -> P<Symbol> {
        value_target(self.c, sym)
    }

    /// The export `name` of implementation module `f`: its declaration (through re-exports). None: not exported.
    pub(super) fn node_export(&mut self, f: P<SourceFile>, name: &str) -> Option<P<Node>> {
        self.node_export_symbol(f, name).map(|(_, d)| d)
    }

    pub(super) fn node_export_symbol(&mut self, f: P<SourceFile>, name: &str) -> Option<(P<Symbol>, P<Node>)> {
        let m = self.c.get_symbol_of_node_exported(f.as_node())?;
        let s = self.c.try_get_member_in_module_exports(name, m)?;
        Some((s, vars::value_decl(self.aliased_symbol(s))?))
    }

    /// If alias symbol `sym` (an import binding) is bound, directly or through re-exports, by an import / re-export
    /// of a built-in module: what it names. Err for a built-in module without implementation or a missing export.
    pub(super) fn node_binding(&mut self, n: P<Node>, sym: P<Symbol>) -> Res<Option<NodeBinding>> {
        // A live re-export can forward to a snapshot at any depth. Only a
        // repeated symbol proves a cycle. On a depth cutoff the fallback
        // would resolve through the snapshot to the original live binding.
        let mut sym = sym;
        let mut seen = FxHashSet::default();
        while seen.insert(sym) {
            let Some(d) = alias_decl(sym) else { return Ok(None) };
            if tsrs_ast::is_type_only_import_or_export_declaration(d) {
                return Ok(None);
            }
            // The checker follows `export default x` through to x. Stop at
            // the runtime snapshot before following another alias link.
            if d.kind() == Kind::ExportAssignment && !d.as_export_assignment().is_export_equals()
                && let Some(file) = tsrs_ast::get_source_file_of_node(d)
                && self.module_vars.contains(&decl_id(file.file_name(), d))
            {
                return Ok(Some(NodeBinding::Decl(d, None)));
            }
            if let Some(spec) = nodelib::alias_module_spec(d)
                && let Some(b) = self.json_binding(n, d, spec.text())?
            {
                return Ok(Some(b));
            }
            // a built-in module, or a module Node's resolution loads (npm packages, hir_npm.rs)
            if let Some(spec) = nodelib::alias_module_spec(d)
                && let Some(m) = self.link_module(d, spec.text())
            {
                let f = match m {
                    Ok(f) => f,
                    Err(_) if nodelib::builtin_name(spec.text()).is_some() => return self.err(n, &format!("built-in module \"{}\"", spec.text())),
                    Err(e) => return self.err(n, &format!("module \"{}\" ({e})", spec.text())),
                };
                let name = match d.kind() {
                    Kind::ImportSpecifier | Kind::ExportSpecifier => d.property_name().or(d.name()).map(|x| x.text().to_string()).unwrap_or_default(),
                    Kind::ImportClause => "default".to_string(),
                    Kind::NamespaceImport | Kind::NamespaceExport => return Ok(Some(NodeBinding::Namespace(f))),
                    _ => return self.err(n, "this kind of import of a built-in module"),
                };
                return match self.export_of(n, f, &name)? {
                    Some(b) => Ok(Some(b)),
                    None if name == "default" && nodelib::is_lib_file(f) => Ok(Some(NodeBinding::Namespace(f))),
                    None if nodelib::is_lib_file(f) => self.err(n, &format!("export \"{name}\" of built-in module \"{}\"", spec.text())),
                    // Node: SyntaxError at link time
                    None => self.err(n, &format!("module \"{}\" has no export named \"{name}\"; an import of it", spec.text())),
                };
            }
            if let Some(b) = self.ts_import_binding(n, d)? {
                return Ok(Some(b));
            }
            match self.c.get_immediate_aliased_symbol(sym) {
                Some(s) if s.flags().intersects(tsrs_ast::SymbolFlags::Alias) => sym = s,
                _ => return Ok(None),
            }
        }
        Ok(None)
    }

    /// A global declared by @types/node that a built-in module implements (nodelib::GLOBALS): the export's declaration.
    pub(super) fn node_global(&mut self, n: P<Node>, d: P<Node>) -> Res<Option<P<Node>>> {
        let Some(sf) = tsrs_ast::get_source_file_of_node(d) else { return Ok(None) };
        // (any declaration file: @types/node may be reached through a symlink, so its path is not a test)
        if !sf.is_declaration_file() {
            return Ok(None);
        }
        let Some(&(g, m, e)) = nodelib::GLOBALS.iter().find(|g| g.0 == n.text()) else { return Ok(None) };
        if !nodelib::is_lib_file(self.file) {
            if self.node.replaced.contains(g) {
                return Ok(None); // read from the global object (hir_gwrite.rs)
            }
            self.bound.insert(g);
        }
        let Some(&f) = self.node.files.get(m) else { return self.err(n, &format!("global {} (lib/node/{m}.ts missing)", n.text())) };
        match self.node_export(f, e) {
            Some(x) => Ok(Some(x)),
            None => self.err(n, &format!("global {} (no export \"{e}\" in lib/node/{m}.ts)", n.text())),
        }
    }

    /// The module a namespace expression names: an identifier bound to a namespace (`import * as ns`, a default import
    /// of a built-in without `default`), or `ns.sub` where `sub` is itself a namespace export (`export * as sub`).
    fn node_ns_of(&mut self, e: P<Node>) -> Res<Option<P<SourceFile>>> {
        match e.kind() {
            Kind::Identifier => {
                if self.cts_binding(e).is_some() { return Ok(None); }
                let Some(sym) = self.c.get_symbol_at_location_exported(e) else { return Ok(None) };
                if !sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) {
                    return Ok(None);
                }
                Ok(match self.node_binding(e, sym)? {
                    Some(NodeBinding::Namespace(f)) => Some(f),
                    _ => None,
                })
            }
            Kind::PropertyAccessExpression => {
                let pa = e.as_property_access_expression();
                if pa.name.kind() != Kind::Identifier {
                    return Ok(None);
                }
                let Some(f) = self.node_ns_of(pa.expression)? else { return Ok(None) };
                Ok(match self.export_of(e, f, pa.name.text())? {
                    Some(NodeBinding::Namespace(g)) => Some(g),
                    Some(NodeBinding::Decl(d, _)) if d.kind() == Kind::SourceFile => Some(d.as_source_file_p()),
                    _ => None,
                })
            }
            Kind::ParenthesizedExpression => self.node_ns_of(e.expression().unwrap()),
            _ => Ok(None),
        }
    }

    /// `ns.name` where `ns` names a module namespace (node_ns_of): the export, or the namespace module it re-exports.
    fn node_ns_member(&mut self, n: P<Node>) -> Res<Option<NsMember>> {
        if n.kind() != Kind::PropertyAccessExpression {
            return Ok(None);
        }
        let pa = n.as_property_access_expression();
        if pa.name.kind() != Kind::Identifier {
            return Ok(None);
        }
        let Some(f) = self.node_ns_of(pa.expression)? else { return Ok(None) };
        // Ordinary property access preserves the receiver on ns.default()
        // and returns undefined for properties of the underlying value.
        if cts_assignment(f).is_some() { return Ok(None); }
        let name = pa.name.text().to_string();
        // Fall back to the actual namespace object for a hidden property.
        if self.node.private_exports(f).contains(&name.as_str()) { return Ok(None); }
        match self.export_of(n, f, &name)? {
            Some(NodeBinding::Decl(d, _)) if d.kind() == Kind::SourceFile => Ok(Some(NsMember::Ns(d.as_source_file_p()))),
            Some(NodeBinding::Decl(d, _)) => self.node_decl_id(n, d).map(|x| Some(NsMember::Id(x))),
            Some(NodeBinding::Var(id)) => Ok(Some(NsMember::Id(id))),
            Some(NodeBinding::Namespace(g)) => Ok(Some(NsMember::Ns(g))),
            None if nodelib::is_lib_file(f) => self.err(n, &format!("export \"{name}\" of built-in module {}", f.file_name().rsplit("/node/").next().unwrap_or(""))),
            None => self.err(n, &format!("export \"{name}\" of module {}", f.file_name())),
        }
    }

    /// The identity of an implementation module's exported declaration: a module variable or function of the program.
    pub(super) fn node_decl_id(&mut self, n: P<Node>, d: P<Node>) -> Res<DeclId> {
        let dfile = tsrs_ast::get_source_file_of_node(d).map(|f| f.file_name().to_string()).unwrap_or_default();
        let id = decl_id(&dfile, d);
        if self.module_vars.contains(&id) || self.module_funcs.contains(&id) {
            return Ok(id);
        }
        self.err(n, &format!("this kind of export of a built-in module ({:?})", d.kind()))
    }

    /// The resolved identity of a built-in binding (named import, default import with a `default` export, global).
    pub(super) fn node_resolve(&mut self, n: P<Node>, sym: P<Symbol>) -> Res<Option<DeclId>> {
        if sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) {
            return match self.node_binding(n, sym)? {
                Some(NodeBinding::Decl(d, _)) => self.node_decl_id(n, d).map(Some),
                Some(NodeBinding::Var(id)) => Ok(Some(id)),
                Some(NodeBinding::Namespace(_)) => self.err(n, "a built-in module's namespace object used as a value"),
                None => Ok(None),
            };
        }
        let Some(d) = sym.declarations().first().copied() else { return Ok(None) };
        match self.node_global(n, d)? {
            Some(x) => self.node_decl_id(n, x).map(Some),
            None => Ok(None),
        }
    }

    /// Expression hook: `ns.name` of a built-in namespace binding (a read of the export).
    pub(super) fn node_expr(&mut self, n: P<Node>) -> Res<Option<EK>> {
        // a namespace binding used as a value: the module namespace object (hir_modns.rs)
        if let Some(k) = self.ns_value_expr(n)? {
            return Ok(Some(k));
        }
        // import.meta (hir_meta.rs)
        if let Some(k) = self.import_meta(n)? {
            return Ok(Some(k));
        }
        Ok(match self.node_ns_member(n)? {
            Some(NsMember::Id(id)) if self.module_funcs.contains(&id) => Some(EK::FuncRef(id)),
            Some(NsMember::Id(id)) => Some(self.module_read(n, id)),
            Some(NsMember::Ns(f)) => Some(self.module_ns_value(n, f)?),
            None => None,
        })
    }

    /// Call hook: `ns.f(...)` of a built-in namespace binding, and calls of `__tsn2_` natives.
    pub(super) fn node_callee(&mut self, callee: P<Node>) -> Res<Option<Callee>> {
        if callee.kind() == Kind::Identifier
            && let Some(sym) = self.c.get_symbol_at_location_exported(callee)
            && let Some(d) = sym.declarations().first().copied()
            && let Some(name) = nodelib::native_name(d)
        {
            let in_lib = tsrs_ast::get_source_file_of_node(d).is_some_and(nodelib::is_lib_file);
            if !in_lib {
                return self.err(callee, "a __tsn2_ native declared outside lib (not supported)");
            }
            let np = d.parameters().len() as u32;
            if d.parameters().iter().any(|p| p.as_parameter_declaration().dot_dot_dot_token().is_some()) {
                return self.err(callee, "a __tsn2_ native with a rest parameter");
            }
            return Ok(Some(Callee::Native(name, np)));
        }
        Ok(match self.node_ns_member(callee)? {
            Some(NsMember::Id(id)) if self.module_funcs.contains(&id) => Some(Callee::Func(id)),
            Some(NsMember::Id(id)) => Some(Callee::Value(Box::new(HExpr { k: self.module_read(callee, id), ty: HTy::Other }))),
            // not callable: the call throws Node's TypeError at run time
            Some(NsMember::Ns(f)) => Some(Callee::Value(Box::new(HExpr { k: self.module_ns_value(callee, f)?, ty: HTy::Other }))),
            None => None,
        })
    }
}
