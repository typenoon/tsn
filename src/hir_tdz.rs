//! HIR: the temporal dead zone of module-level lexical bindings read from other modules (import cycles).
//! A module's top-level `let` / `const` / `class` binding is uninitialized until its declaration runs; another module can
//! only observe that through an import cycle (an importer outside every cycle runs after the exporter finished), and
//! Node then throws `ReferenceError: Cannot access 'x' before initialization` — on a direct read of the import binding,
//! a static `ns.x`, and a module namespace object's [[Get]].
//! Modules between cycle members in DFS postorder may also be read early through hoisted functions. For every
//! module exposed in this way (see module_components::mark_exposed, built-in implementations excluded), each such
//! binding gets a flag set immediately after initialization. Later declarators and destructuring defaults can
//! call back into the module and observe bindings that already finished. A hoisted function can also read a
//! variable in its own module before it initializes. Class bodies have their own inner name binding.
//! Outside these spans, same-module checks cover syntactic top-level reads above a declaration. Calls into
//! functions before an ordinary local declaration and writes before initialization are not modelled there.
use super::*;

/// The flag of one binding: (flag variable, the binding's name for the message, the declaring module).
#[derive(Clone)]
pub struct Flag {
    pub var: DeclId,
    pub name: String,
    pub file: String,
    /// A function can run from a cyclic importer before this declaration.
    check_calls: bool,
    /// the declaring statement's start: same-module top-level reads before it are checked
    pub start: u32,
}

fn flag_id(file: &str, d: P<Node>) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(&crate::hir::identity::key(d).to_le_bytes()).field(b"<tdz>");
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

fn e(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}

/// The lexical bindings top-level statement `s` declares: (binding declaration, name).
fn lexical_bindings(s: P<Node>, path: &str, g: &Globals) -> Vec<(P<Node>, String)> {
    match s.kind() {
        Kind::VariableStatement => {
            let list = s.as_variable_statement().declaration_list;
            if !list.flags().intersects(tsrs_ast::NodeFlags::Let | tsrs_ast::NodeFlags::Const) {
                return vec![];
            }
            let mut out = Vec::new();
            for &d in list.as_variable_declaration_list().declarations.nodes() {
                for b in pattern::binding_decls(d) {
                    if let Some(x) = b.name() {
                        out.push((b, x.text().to_string()));
                    }
                }
            }
            out
        }
        // NodeNext emits a const for each retained .cts import.
        Kind::ImportDeclaration if g.cts_sources.contains_key(&s) => vec![(s, "import".into())],
        Kind::ClassDeclaration => vec![(s, s.name().map_or("default", |x| x.text()).to_string())],
        Kind::ExportAssignment if !s.as_export_assignment().is_export_equals() && g.vars.contains(&decl_id(path, s)) => vec![(s, "default".into())],
        _ => vec![],
    }
}

/// The ids of `file`'s lexical bindings and of their flags (Module::lexical).
pub fn lexical_ids(file: P<SourceFile>, g: &Globals) -> FxHashSet<DeclId> {
    let path = file.file_name();
    let mut out = FxHashSet::default();
    for &s in file.as_node().statements() {
        for (b, _) in lexical_bindings(s, path, g) {
            let id = decl_id(path, b);
            out.insert(id);
            out.extend(g.tdz.get(&id).map(|f| f.var));
        }
    }
    out
}

/// Identifier names used in top-level code of `n` (not inside functions or class bodies' methods).
fn top_level_names(n: P<Node>, out: &mut FxHashSet<String>) {
    if is_fn(n.kind()) {
        return;
    }
    if n.kind() == Kind::Identifier {
        out.insert(n.text().to_string());
    }
    n.for_each_child(&mut |c| {
        top_level_names(c, out);
        false
    });
}

pub fn collect(file: P<SourceFile>, g: &mut Globals, vars: &mut Vec<DeclId>) {
    let path = file.file_name();
    let cyclic = g.cyclic.contains(path);
    let mut early = FxHashSet::default(); // names used by top-level code above the current statement
    for &s in file.as_node().statements() {
        for (b, name) in lexical_bindings(s, path, g) {
            // The import may have several local names. A function can
            // read any of them before the statement even without a cycle.
            let import = s.kind() == Kind::ImportDeclaration;
            if !import && !cyclic && !early.contains(&name) {
                continue;
            }
            let var = flag_id(path, b);
            g.vars.insert(var);
            vars.push(var);
            // A re-export can lead a hoisted function back to its own
            // still-uninitialized default expression, even via a self-import.
            let check_calls = import || cyclic && matches!(s.kind(), Kind::VariableStatement | Kind::ExportAssignment);
            g.tdz.insert(decl_id(path, b), Flag { var, name, file: path.to_string(), check_calls, start: s.pos().source_offset().unwrap_or(0) as u32 });
        }
        top_level_names(s, &mut early);
    }
}

impl Lower<'_> {
    /// Mark each binding immediately after its initializer, including inside patterns.
    pub(super) fn tdz_mark(&self, id: DeclId, out: &mut Vec<HStmt>) {
        if let Some(f) = self.tdz.get(&id) {
            out.push(HStmt::Expr(e(EK::Assign(Place::Var(Var::Module(f.var)), None, Box::new(e(EK::Bool(true)))))));
        }
    }

    /// A read of module variable `id` at `n`: checked when it is another module's flagged binding.
    pub(super) fn module_read(&mut self, n: P<Node>, id: DeclId) -> EK {
        let read = EK::Read(self.var_of(id));
        match self.tdz.get(&id) {
            Some(f) if f.file != self.file.file_name() || (self.in_func && f.check_calls) || (!self.in_func && (n.pos().source_offset().unwrap_or(0) as u32) < f.start) => {
                let mut f = f.clone();
                if n.kind() == Kind::Identifier { f.name = n.text().to_string(); }
                self.tdz_checked(n, &f, read)
            }
            _ => read,
        }
    }

    /// `read`, after throwing Node's ReferenceError when flag `f` is not set.
    pub(super) fn tdz_checked(&mut self, n: P<Node>, f: &Flag, read: EK) -> EK {
        let off = self.loc(n);
        Self::tdz_checked_at(off, f, read)
    }

    /// The same, the error at source offset `off` (u32::MAX: no place of its own, e.g. a namespace's getter).
    pub(super) fn tdz_checked_at(off: u32, f: &Flag, read: EK) -> EK {
        let msg = format!("Cannot access '{}' before initialization", f.name);
        let err = e(EK::New(Box::new(e(EK::Global("ReferenceError".into()))), vec![e(EK::Str(msg))], "ReferenceError".into()));
        let unset = e(EK::Bin(BinOp::StrictNe, Box::new(e(EK::Read(Var::Module(f.var)))), Box::new(e(EK::Bool(true)))));
        EK::Block(vec![HStmt::If(unset, vec![HStmt::Throw(err, off)], vec![])], Box::new(e(read)))
    }

    /// The flag of binding declaration `d` (namespace getters, hir_modns.rs).
    pub(super) fn tdz_flag(&self, id: DeclId) -> Option<Flag> {
        self.tdz.get(&id).cloned()
    }
}
