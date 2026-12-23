//! HIR: module namespace objects as values (rt/tsn2_modns.h, kind TSN2_K_MODNS; docs/REPORT-v2npm.md).
//! `import * as ns` (or a binding of `export * as ns`) used as a value: one object per module, made on first value use
//! and cached in the module's `modns_id` variable. It is built from the module's export names (sorted by UTF-16 code
//! units, as [[OwnPropertyKeys]] of a namespace returns them) and one getter closure per name returning the binding's
//! current value — bindings stay live. Static `ns.x` is unchanged (no object; hir_node.rs / hir.rs ns_member).
//! Export names: JavaScript ES modules from their syntax (`export *` adds the other modules' names except `default`
//! and names two star exports provide differently), CommonJS modules `default` + the lexer's names, TypeScript modules
//! the checker's candidates plus builtin names on runtime stars. A builtin also has `default` = its exports object when the
//! implementation has no default export (Node's built-in ESM wrappers).
use super::node::NodeBinding;
use super::*;
use crate::{nodelib, npm};

/// The namespace object of module `file` (a module variable of that module; every module has one).
pub fn modns_id(file: &str) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(b"<module namespace>");
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

/// The object `require()` of ES module `file` returns when it has a default export (its namespace plus `__esModule`).
pub fn require_ns_id(file: &str) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(b"<require(esm) namespace>");
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

fn e(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}

fn utf16_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

impl Lower<'_> {
    /// Expression hook: an identifier that is a namespace binding, used as a value.
    pub(super) fn ns_value_expr(&mut self, n: P<Node>) -> Res<Option<EK>> {
        if n.kind() != Kind::Identifier || self.is_require_alias(n) {
            return Ok(None);
        }
        // (the name of a shorthand property `{ ns }` reads the binding: the checker's symbol there is the property)
        let sym = match n.parent() {
            Some(p) if p.kind() == Kind::ShorthandPropertyAssignment && p.name() == Some(n) => self.c.get_shorthand_assignment_value_symbol(Some(p)),
            _ => self.c.get_symbol_at_location_exported(n),
        };
        let Some(sym) = sym else { return Ok(None) };
        if !sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) || node::is_ambient_global_alias(sym) {
            return Ok(None);
        }
        let target = match self.node_binding(n, sym)? {
            Some(NodeBinding::Namespace(f)) => f,
            Some(_) => return Ok(None),
            None => {
                // the user's own TypeScript modules: the checker's alias target is the module itself
                let t = self.aliased_symbol(sym);
                match t.declarations().iter().copied().find(|d| d.kind() == Kind::SourceFile && !d.as_source_file_p().is_declaration_file()) {
                    Some(d) => d.as_source_file_p(),
                    _ => return Ok(None),
                }
            }
        };
        self.module_ns_value(n, target).map(Some)
    }

    /// The namespace object of module `f`, made by the first evaluation.
    pub(super) fn module_ns_value(&mut self, n: P<Node>, f: P<SourceFile>) -> Res<EK> {
        self.ns_value_as(n, f, Var::Module(modns_id(f.file_name())), false)
    }

    /// What `require()` of ES module `f` returns (Node 22.12+): its namespace object; when it has a default export
    /// and no `__esModule` export, a namespace-like object (kind 15, one per module) that also has `__esModule: true`.
    pub(super) fn require_ns_value(&mut self, n: P<Node>, f: P<SourceFile>) -> Res<EK> {
        let names = self.ns_names(n, f)?;
        if !names.iter().any(|x| x == "default") || names.iter().any(|x| x == "__esModule") {
            return self.module_ns_value(n, f);
        }
        self.ns_value_as(n, f, Var::Module(require_ns_id(f.file_name())), true)
    }

    /// (one function per module makes it: hir_shared.rs)
    fn ns_value_as(&mut self, n: P<Node>, f: P<SourceFile>, var: Var, es_module: bool) -> Res<EK> {
        let file = f.file_name().to_string();
        let id = self.shared(&file, if es_module { "require(esm) namespace" } else { "namespace" }, vec![], |l| {
            let make = l.ns_make(n, f, es_module)?;
            Ok(vec![HStmt::Expr(e(EK::Assign(Place::Var(var), None, Box::new(make))))])
        })?;
        Ok(self.filled(var, id))
    }

    /// The expression that makes the namespace object of `f`.
    fn ns_make(&mut self, n: P<Node>, f: P<SourceFile>, es_module: bool) -> Res<HExpr> {
        let mut names = self.ns_names(n, f)?;
        if es_module {
            names.push("__esModule".into());
        }
        names.sort_by(|a, b| utf16_cmp(a, b));
        names.dedup();
        let mut keys = Vec::new();
        let mut getters = Vec::new();
        for name in names {
            let v = if es_module && name == "__esModule" { e(EK::Bool(true)) } else { self.ns_binding_value(n, f, &name)? };
            let mut h = crate::driver::Fnv::new();
            h.field(crate::hir::id_file(f.file_name()).as_bytes()).field(name.as_bytes()).field(b"<ns getter>");
            if es_module {
                h.field(b"<require(esm)>");
            }
            let id = DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0));
            getters.push(e(EK::Func(Box::new(HFunc { id, kind: FnKind::Arrow, inst_hint: 0, length: 0, name: String::new(), params: vec![], rest: false, body: vec![HStmt::Return(Some(v))], captures: vec![], gk: super::GenKind::None }))));
            keys.push(e(EK::Str(name)));
        }
        Ok(e(EK::Call(Callee::Native("__tsn2_modns_new".into(), 2), vec![e(EK::Array(keys)), e(EK::Array(getters))])))
    }

    /// The current value of export `name` of module `f`.
    fn ns_binding_value(&mut self, n: P<Node>, f: P<SourceFile>, name: &str) -> Res<HExpr> {
        // (a lexical binding of a module in an import cycle: the getter throws while it is uninitialized, hir_tdz.rs)
        let value = |l: &mut Self, id: DeclId| {
            e(if l.module_funcs.contains(&id) {
                EK::FuncRef(id)
            } else if let Some(f) = l.tdz_flag(id) {
                let read = EK::Read(l.var_of(id));
                Self::tdz_checked_at(u32::MAX, &f, read)
            } else {
                EK::Read(l.var_of(id))
            })
        };
        match self.export_of(n, f, name)? {
            Some(NodeBinding::Decl(d, _)) if d.kind() == Kind::SourceFile => {
                let k = self.module_ns_value(n, d.as_source_file_p())?;
                Ok(e(k))
            }
            Some(NodeBinding::Decl(d, _)) => {
                let id = self.node_decl_id(n, d)?;
                Ok(value(self, id))
            }
            Some(NodeBinding::Var(id)) => Ok(value(self, id)),
            Some(NodeBinding::Namespace(g)) => {
                let k = self.module_ns_value(n, g)?;
                Ok(e(k))
            }
            None if name == "default" && nodelib::is_lib_file(f) => {
                let k = self.builtin_exports_of(n, f, f.file_name())?;
                Ok(e(k))
            }
            None => self.err(n, &format!("export \"{name}\" of {} in its namespace object", f.file_name())),
        }
    }

    /// The export names of module `f` (unsorted).
    fn ns_names(&mut self, n: P<Node>, f: P<SourceFile>) -> Res<Vec<String>> {
        if cts_assignment(f).is_some() {
            return Ok(vec!["default".into(), "module.exports".into()]);
        }
        if self.npm.is_cjs(f) {
            let mut v = vec!["default".to_string(), "module.exports".to_string()];
            v.extend(npm::cjs_export_names(f, &self.npm));
            return Ok(v);
        }
        if npm::is_js(f) {
            let mut seen = Vec::new();
            return self.js_names(n, f, &mut seen);
        }
        let Some(m) = self.c.get_symbol_of_node_exported(f.as_node()) else { return self.err(n, &format!("the namespace object of {}", f.file_name())) };
        let mut v = Vec::new();
        let lib = nodelib::is_lib_file(f);
        let hidden = self.node.private_exports(f);
        for s in self.c.get_exports_of_module_exported(m) {
            let name = s.name().to_string();
            if hidden.contains(&name.as_str()) { continue; }
            // A JS star can carry @types/node's synthetic export= through
            // to a TS wrapper. Only an assignment here makes this module
            // an export= module. Resolve inherited names against the code.
            if name == "export=" && m.exports().is_some_and(|table| table.lookup(&name).is_some()) {
                return self.err(n, &format!("the namespace object of a module with `export =` ({})", f.file_name()));
            }
            // The checker may have kept a type-only path when two stars
            // meet. Resolve inherited names by the same rule as reads.
            if !lib && (!m.exports().is_some_and(|table| table.lookup(&name).is_some())
                || node::type_only_alias(self.c, s))
            {
                if self.namespace_has(n, f, &name)? {
                    v.push(name);
                }
                continue;
            }
            if node::type_only_alias(self.c, s) {
                continue;
            }
            let target = self.aliased_symbol(s);
            if !target.flags().intersects(tsrs_ast::SymbolFlags::Value) {
                continue;
            }
            // An ambient declaration in source contributes no namespace
            // property. A .d.ts or built-in stub can have a separate implementation.
            if let Some(d) = vars::value_decl(target)
                && tsrs_ast::get_source_file_of_node(d).is_some_and(|file| !file.is_declaration_file() && !nodelib::is_lib_file(file))
                && !vars::has_storage(d)
            {
                continue;
            }
            v.push(name);
        }
        if lib {
            if !v.iter().any(|x| x == "default") { v.push("default".into()); }
        } else {
            // Supplement the checker's candidates from actual builtin
            // namespaces. Walk each ordinary star edge once, even across a
            // JS/TS cycle. Resolve from the root to respect local shadows.
            let mut seen = FxHashSet::default();
            let mut pending = vec![f];
            while let Some(t) = pending.pop() {
                if !seen.insert(t) || self.npm.is_cjs(t) { continue; }
                if nodelib::is_lib_file(t) || cts_assignment(t).is_some() {
                    for name in self.ns_names(n, t)? {
                        if name != "default" && !v.contains(&name) && self.namespace_has(n, f, &name)? {
                            v.push(name);
                        }
                    }
                } else {
                    pending.extend(self.value_star_targets(t));
                }
            }
        }
        Ok(v)
    }

    /// A JavaScript ES module's export names from its syntax (GetExportedNames).
    fn js_names(&mut self, n: P<Node>, f: P<SourceFile>, seen: &mut Vec<String>) -> Res<Vec<String>> {
        if seen.iter().any(|x| x == f.file_name()) {
            return Ok(vec![]);
        }
        seen.push(f.file_name().to_string());
        let has_mod = |s: P<Node>, k: Kind| s.modifiers().is_some_and(|m| m.nodes().iter().any(|x| x.kind() == k));
        let mut own: Vec<String> = Vec::new();
        let mut stars = Vec::new();
        for &s in f.as_node().statements() {
            match s.kind() {
                Kind::FunctionDeclaration | Kind::ClassDeclaration if has_mod(s, Kind::ExportKeyword) && !npm::jsdoc_signature(s) => {
                    if has_mod(s, Kind::DefaultKeyword) {
                        own.push("default".into());
                    } else if let Some(x) = s.name() {
                        own.push(x.text().to_string());
                    }
                }
                Kind::VariableStatement if has_mod(s, Kind::ExportKeyword) => {
                    for &d in s.as_variable_statement().declaration_list.as_variable_declaration_list().declarations.nodes() {
                        for b in pattern::binding_decls(d) {
                            if let Some(x) = b.name() {
                                own.push(x.text().to_string());
                            }
                        }
                    }
                }
                Kind::ExportAssignment if !s.as_export_assignment().is_export_equals() => own.push("default".into()),
                Kind::ExportDeclaration if !s.as_export_declaration().is_type_only() => {
                    let ed = s.as_export_declaration();
                    match ed.export_clause {
                        None => {
                            if let Some(m) = ed.module_specifier() {
                                stars.push(m);
                            }
                        }
                        Some(c) if c.kind() == Kind::NamespaceExport => {
                            if let Some(x) = c.name() {
                                own.push(x.text().to_string());
                            }
                        }
                        Some(c) => {
                            for &el in c.elements() {
                                if let Some(x) = el.name() {
                                    own.push(x.text().to_string());
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // star exports: names not exported here, except `default`; a name two stars bind differently is left out
        for m in stars {
            let t = match self.link_module(m, m.text()) {
                Some(Ok(t)) => t,
                _ => return self.err(n, &format!("module \"{}\" re-exported by {}", m.text(), f.file_name())),
            };
            let names = if self.npm.is_cjs(t) || !npm::is_js(t) { self.ns_names(n, t)? } else { self.js_names(n, t, seen)? };
            for name in names {
                if name != "default" && !own.contains(&name) && self.namespace_has(n, f, &name)? {
                    own.push(name);
                }
            }
        }
        Ok(own)
    }
}
