//! HIR: linking import bindings to the modules Node's resolution loads (src/npm.rs) — npm packages' JavaScript and
//! the relative imports inside it. Same mechanism as the built-in modules (hir_node.rs): a binding links to the
//! same-named export of the implementation module, never through the checker's symbol (which names the `.d.ts`).
//! A JavaScript module's exports are read from its syntax: local export declarations, `export { a as b }`, and
//! re-exports (`export … from`, `export *`) followed through Node's resolution.
use super::node::NodeBinding;
use super::*;
use crate::{nodelib, npm};

/// ResolveExport state shared by JavaScript and TypeScript re-exports.
#[derive(Default)]
pub struct ExportCache {
    done: rustc_hash::FxHashMap<(String, String), Option<NodeBinding>>,
    /// One resolve set for the whole root lookup, including sibling stars.
    seen: rustc_hash::FxHashSet<(String, String)>,
    repeats: usize,
    /// Unlike a missing name, a conflict in a nested star excludes the
    /// name from the entire lookup, even when another branch supplies it.
    ambiguous: bool,
}

impl Lower<'_> {
    /// The implementation module of `spec` imported in the file of `at` (a built-in module, or a module Node's resolution
    /// loads); None when the checker's resolution decides (the user's own TypeScript modules). Err: Node's error.
    pub(super) fn link_module(&self, at: P<Node>, spec: &str) -> Option<Result<P<SourceFile>, String>> {
        if let Some(m) = self.node.module(spec) {
            return Some(m);
        }
        let from = tsrs_ast::get_source_file_of_node(at)?;
        match self.npm.module(from.file_name(), spec)? {
            Ok(t) => Some(t.source().ok_or_else(|| format!("v2: an import of the non-source module \"{spec}\" not supported yet"))),
            Err(e) => Some(Err(e)),
        }
    }

    /// `n` (an identifier) is an import binding whose own import names a module linked by export name (built-in or
    /// Node-resolved): the checker's view of it (a `.d.ts` module) says nothing about what it is.
    pub(super) fn is_linked_binding(&mut self, n: P<Node>) -> bool {
        if n.kind() != Kind::Identifier {
            return false;
        }
        let Some(sym) = self.c.get_symbol_at_location_exported(n) else { return false };
        if !sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) {
            return false;
        }
        let Some(d) = node::alias_decl(sym) else { return false };
        nodelib::alias_module_spec(d).is_some_and(|spec| self.link_module(d, spec.text()).is_some())
    }

    /// Export `name` of implementation module `f` (built-in: the checker's view of the lib TypeScript module;
    /// JavaScript: its syntax). Ok(None): not exported.
    pub(super) fn export_of(&mut self, n: P<Node>, f: P<SourceFile>, name: &str) -> Res<Option<NodeBinding>> {
        self.resolve_export(n, f, name, false)
    }

    pub(super) fn namespace_has(&mut self, n: P<Node>, f: P<SourceFile>, name: &str) -> Res<bool> {
        Ok(self.resolve_export(n, f, name, true)?.is_some())
    }

    /// Ambiguity omits a namespace key, but must reject a named import
    /// instead of falling through to the checker's first declaration.
    fn resolve_export(&mut self, n: P<Node>, f: P<SourceFile>, name: &str, enumerate: bool) -> Res<Option<NodeBinding>> {
        let root = self.export_cache.seen.is_empty();
        let result = self.export_in(n, f, name);
        if root {
            self.export_cache.seen.clear();
            self.export_cache.repeats = 0;
            if std::mem::take(&mut self.export_cache.ambiguous) && !enumerate && result.is_ok() {
                return self.err(n, &format!("conflicting star exports for \"{name}\""));
            }
        }
        result
    }

    fn js_export(&mut self, n: P<Node>, f: P<SourceFile>, name: &str) -> Res<Option<NodeBinding>> {
        let has_mod = |s: P<Node>, k: Kind| s.modifiers().is_some_and(|m| m.nodes().iter().any(|x| x.kind() == k));
        let mut stars = Vec::new();
        for &s in f.as_node().statements() {
            match s.kind() {
                // (a JSDoc `@overload` is a body-less FunctionDeclaration the parser adds before the function: skipped)
                Kind::FunctionDeclaration | Kind::ClassDeclaration if has_mod(s, Kind::ExportKeyword) && !npm::jsdoc_signature(s) => {
                    let own = if has_mod(s, Kind::DefaultKeyword) { "default".to_string() } else { s.name().map(|x| x.text().to_string()).unwrap_or_default() };
                    if own == name {
                        return Ok(Some(NodeBinding::Decl(s, None)));
                    }
                }
                Kind::VariableStatement if has_mod(s, Kind::ExportKeyword) => {
                    for &d in s.as_variable_statement().declaration_list.as_variable_declaration_list().declarations.nodes() {
                        for b in pattern::binding_decls(d) {
                            if b.name().is_some_and(|x| x.text() == name) {
                                return Ok(Some(NodeBinding::Decl(b, None)));
                            }
                        }
                    }
                }
                Kind::ExportAssignment if name == "default" && !s.as_export_assignment().is_export_equals() => {
                    if !self.module_vars.contains(&decl_id(f.file_name(), s))
                        && let Some(x) = s.expression().filter(|e| e.kind() == Kind::Identifier)
                    {
                        return self.js_local(n, f, x.text());
                    }
                    return Ok(Some(NodeBinding::Decl(s, None)));
                }
                Kind::ExportDeclaration if !s.as_export_declaration().is_type_only() => {
                    let ed = s.as_export_declaration();
                    let spec = ed.module_specifier();
                    match ed.export_clause {
                        // export * from "m"
                        None => {
                            if let Some(m) = spec {
                                stars.push(m);
                            }
                        }
                        Some(c) if c.kind() == Kind::NamespaceExport => {
                            if c.name().is_some_and(|x| x.text() == name)
                                && let Some(m) = spec
                            {
                                return Ok(Some(NodeBinding::Namespace(self.js_target(n, f, m)?)));
                            }
                        }
                        Some(c) => {
                            for &e in c.elements() {
                                if e.name().is_none_or(|x| x.text() != name) {
                                    continue;
                                }
                                let local = e.property_name().or(e.name()).map(|x| x.text().to_string()).unwrap_or_default();
                                return match spec {
                                    Some(m) => {
                                        let t = self.js_target(n, f, m)?;
                                        self.export_in(n, t, &local)
                                    }
                                    None => self.js_local(n, f, &local),
                                };
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if name == "default" { return Ok(None); }
        let targets = stars.into_iter().map(|m| self.js_target(n, f, m)).collect::<Res<Vec<_>>>()?;
        self.star_binding(n, targets, name)
    }

    /// Resolve all ordinary stars against the same set of visited pairs.
    /// Compare binding identities, even when two builtins share the same implementation.
    fn star_binding(&mut self, n: P<Node>, targets: Vec<P<SourceFile>>, name: &str) -> Res<Option<NodeBinding>> {
        let mut found = None;
        for t in targets {
            let candidate = self.export_in(n, t, name)?;
            if self.export_cache.ambiguous { return Ok(None); }
            let Some(b) = candidate else { continue };
            if matches!(&b, NodeBinding::Decl(d, _) if !self.has_export_storage(*d)) {
                continue;
            }
            if found.as_ref().is_some_and(|prev| prev != &b) {
                self.export_cache.ambiguous = true;
                return Ok(None);
            }
            found = Some(b);
        }
        Ok(found)
    }

    fn export_in(&mut self, n: P<Node>, t: P<SourceFile>, name: &str) -> Res<Option<NodeBinding>> {
        if let Some(d) = cts_assignment(t) {
            return Ok(matches!(name, "default" | "module.exports").then_some(NodeBinding::Decl(d, None)));
        }
        if self.npm.is_cjs(t) {
            return Ok(self.cjs_export(t, name));
        }
        let js = npm::is_js(t);
        if !js && nodelib::is_lib_file(t) {
            if self.node.private_exports(t).contains(&name) { return Ok(None); }
            return Ok(self.node_export_symbol(t, name).map(|(s, d)| NodeBinding::Decl(d, Some(s))));
        }
        let key = (t.file_name().to_string(), name.to_string());
        if let Some(r) = self.export_cache.done.get(&key) {
            return Ok(r.clone());
        }
        // A cycle cuts only this branch. Retain the resolve set across
        // siblings so a diamond reaching a cycle is searched just once.
        let root = self.export_cache.seen.is_empty();
        if !self.export_cache.seen.insert(key.clone()) {
            self.export_cache.repeats += 1;
            return Ok(None);
        }
        let r = if js { self.js_export(n, t, name) } else { self.ts_export(n, t, name) }?;
        let cyclic = self.export_cache.repeats != 0;
        if self.export_cache.ambiguous { return Ok(None); } // never cache a conflict as a missing binding
        if root || !cyclic {
            self.export_cache.done.insert(key, r.clone());
        } else if matches!(&r, Some(NodeBinding::Decl(d, _)) if !self.has_export_storage(*d)) {
            // In A -> B -> A, B may fall back to the checker's .d.ts.
            // Keep searching A's other stars for the implementation.
            return Ok(None);
        }
        // Descendants that encountered an open cycle depend on the caller.
        // Never reuse such a partial result in another root lookup.
        Ok(r)
    }

    /// The checker can point to a declaration file or a non-compiled `types` target.
    fn has_export_storage(&self, d: P<Node>) -> bool {
        let Some(file) = tsrs_ast::get_source_file_of_node(d) else { return false };
        if file.is_declaration_file() || !vars::has_storage(d) { return false; }
        if d.kind() == Kind::SourceFile { return true; }
        let id = decl_id(file.file_name(), d);
        self.module_vars.contains(&id) || self.module_funcs.contains(&id)
    }

    /// Recover runtime imports that the TypeScript alias alone cannot model.
    pub(super) fn ts_import_binding(&mut self, n: P<Node>, d: P<Node>) -> Res<Option<NodeBinding>> {
        if !matches!(d.kind(), Kind::ImportSpecifier | Kind::ExportSpecifier | Kind::ImportClause | Kind::NamespaceImport | Kind::NamespaceExport) {
            return Ok(None);
        }
        let Some(spec) = nodelib::alias_module_spec(d) else { return Ok(None) };
        let Some(m) = self.c.resolve_external_module_name_exported(spec, None) else { return Ok(None) };
        let Some(t) = m.declarations().iter().copied()
            .find(|x| x.kind() == Kind::SourceFile && !x.as_source_file_p().is_declaration_file())
        else { return Ok(None) };
        let f = t.as_source_file_p();
        // The checker can follow export= to an object, function or primitive.
        // ESM sees the wrapper for a namespace and the snapshot for a default.
        if cts_assignment(f).is_some() {
            // A static import *inside* .cts is lowered through require by
            // tsc. It must not be given an ES module namespace.
            if tsrs_ast::get_source_file_of_node(d).is_some_and(|file| file.file_name().ends_with(".cts")) {
                return Ok(None);
            }
            if matches!(d.kind(), Kind::NamespaceImport | Kind::NamespaceExport) {
                return Ok(Some(NodeBinding::Namespace(f)));
            }
            let id = d.property_name().or(d.name());
            let name = if d.kind() == Kind::ImportClause { "default" } else if let Some(ref id) = id { id.text() } else { return Ok(None) };
            return match self.export_of(n, f, name)? {
                Some(b) => Ok(Some(b)),
                None => self.err(n, &format!("module \"{}\" has no export named \"{name}\"", spec.text())),
            };
        }
        // The checker keeps one symbol when several stars supply the same
        // name. Its first path may be erased or bypass a default snapshot.
        if !matches!(d.kind(), Kind::ImportSpecifier | Kind::ExportSpecifier) { return Ok(None); }
        let Some(id) = d.property_name().or(d.name()) else { return Ok(None) };
        let name = id.text();
        if name == "default" || m.exports().and_then(|table| table.lookup(name))
            .is_some_and(|s| !node::type_only_alias(self.c, s))
        {
            return Ok(None);
        }
        self.export_of(n, f, name)
    }

    /// Resolve explicit exports before stars. The checker supplies candidate
    /// names, but only value re-exports can provide a binding at runtime.
    fn ts_export(&mut self, n: P<Node>, f: P<SourceFile>, name: &str) -> Res<Option<NodeBinding>> {
        let Some(m) = self.c.get_symbol_of_node_exported(f.as_node()) else { return Ok(None) };
        if let Some(s) = m.exports().and_then(|table| table.lookup(name)) {
            if s.flags().intersects(tsrs_ast::SymbolFlags::Alias)
                && let Some(b) = self.node_binding(n, s)?
            {
                return Ok(Some(b));
            }
            if !node::type_only_alias(self.c, s) {
                let target = self.aliased_symbol(s);
                if target.flags().intersects(tsrs_ast::SymbolFlags::Value)
                    && let Some(d) = vars::value_decl(target)
                    && vars::has_storage(d)
                {
                    return Ok(Some(if d.kind() == Kind::SourceFile && !d.as_source_file_p().is_declaration_file() {
                        NodeBinding::Namespace(d.as_source_file_p())
                    } else {
                        NodeBinding::Decl(d, None)
                    }));
                }
            }
        }
        if name == "default" { return Ok(None); }
        // @types/node can omit a real value. Its absence is not evidence
        // that no runtime star provides the name.
        let targets = self.value_star_targets(f);
        self.star_binding(n, targets, name)
    }

    pub(super) fn value_star_targets(&mut self, f: P<SourceFile>) -> Vec<P<SourceFile>> {
        let mut targets = Vec::new();
        for &st in f.as_node().statements() {
            if st.kind() != Kind::ExportDeclaration || st.as_export_declaration().is_type_only() || st.as_export_declaration().export_clause.is_some() {
                continue;
            }
            let Some(spec) = st.as_export_declaration().module_specifier() else { continue };
            let target = match self.link_module(spec, spec.text()) {
                Some(Ok(t)) => Some(t),
                Some(Err(_)) => None,
                None => self.c.resolve_external_module_name_exported(spec, None).and_then(|sym| {
                    sym.declarations().iter().copied().find(|d| d.kind() == Kind::SourceFile && !d.as_source_file_p().is_declaration_file()).map(|d| d.as_source_file_p())
                }),
            };
            targets.extend(target);
        }
        targets
    }

    /// The module specifier `m` of JavaScript file `f` names.
    fn js_target(&mut self, n: P<Node>, f: P<SourceFile>, m: P<Node>) -> Res<P<SourceFile>> {
        match self.link_module(m, m.text()) {
            Some(Ok(t)) => Ok(t),
            Some(Err(e)) => self.err(n, &format!("module \"{}\" imported by {} ({e})", m.text(), f.file_name())),
            None => self.err(n, &format!("module \"{}\" imported by {}", m.text(), f.file_name())),
        }
    }

    /// A top-level binding `local` of JavaScript file `f` (`export { local as x }`): its declaration, or what an import
    /// binding of that name links to.
    fn js_local(&mut self, n: P<Node>, f: P<SourceFile>, local: &str) -> Res<Option<NodeBinding>> {
        for &s in f.as_node().statements() {
            match s.kind() {
                Kind::FunctionDeclaration | Kind::ClassDeclaration if s.name().is_some_and(|x| x.text() == local) && !npm::jsdoc_signature(s) => return Ok(Some(NodeBinding::Decl(s, None))),
                Kind::VariableStatement => {
                    for &d in s.as_variable_statement().declaration_list.as_variable_declaration_list().declarations.nodes() {
                        for b in pattern::binding_decls(d) {
                            if b.name().is_some_and(|x| x.text() == local) {
                                return Ok(Some(NodeBinding::Decl(b, None)));
                            }
                        }
                    }
                }
                Kind::ImportDeclaration => {
                    let id = s.as_import_declaration();
                    let Some(clause) = id.import_clause() else { continue };
                    let m = id.module_specifier();
                    if clause.name().is_some_and(|x| x.text() == local) {
                        // (the default import of a JSON module, re-exported: cli-boxes' `export default cliBoxes` — the
                        // file's object, made by this module's init, hir_cjs.rs json_imports)
                        match self.npm.module(f.file_name(), m.text()) {
                            Some(Ok(npm::Target::Json(p))) => return Ok(Some(NodeBinding::Var(cjs::json_id(&p)))),
                            Some(Ok(npm::Target::Text(p))) => return Ok(Some(NodeBinding::Var(cjs::text_id(&p)))),
                            _ => {}
                        }
                        let t = self.js_target(n, f, m)?;
                        return self.imported(n, t, "default", m);
                    }
                    let Some(nb) = clause.as_import_clause().named_bindings() else { continue };
                    if nb.kind() == Kind::NamespaceImport {
                        if nb.name().is_some_and(|x| x.text() == local) {
                            return Ok(Some(NodeBinding::Namespace(self.js_target(n, f, m)?)));
                        }
                        continue;
                    }
                    for &e in nb.elements() {
                        if e.name().is_some_and(|x| x.text() == local) {
                            let imported = e.property_name().or(e.name()).map(|x| x.text().to_string()).unwrap_or_default();
                            let t = self.js_target(n, f, m)?;
                            return self.imported(n, t, &imported, m);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(None)
    }

    fn imported(&mut self, n: P<Node>, t: P<SourceFile>, name: &str, m: P<Node>) -> Res<Option<NodeBinding>> {
        let start = self.export_cache.repeats;
        match self.export_in(n, t, name)? {
            Some(b) => Ok(Some(b)),
            // a built-in module without a `default` export: its namespace (hir_node.rs)
            None if name == "default" && nodelib::is_lib_file(t) => Ok(Some(NodeBinding::Namespace(t))),
            // `import { x }; export { x }` forwards a back edge just like a direct re-export.
            None if self.export_cache.repeats > start => Ok(None),
            None => self.err(n, &format!("module \"{}\" has no export named \"{name}\"", m.text())),
        }
    }
}
