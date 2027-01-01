//! `var` scoping (ECMA-262 VarDeclaredNames / VarScopedDeclarations): a `var` belongs to the nearest function (or class
//! static block, namespace body, module), wherever its text is — inside an `if`, a loop body, a `switch` case, a labeled
//! block, a `try` / `catch`, a for / for-in / for-of head. So:
//!   - a captured `var` gets its cell once, at the start of that scope (`var_cells`), never per block or per iteration
//!     (only let / const / class / function-in-block are block scoped: `scope_prelude` and the loops make those);
//!   - a name declared by several `var`s (or a `var` that redeclares a parameter) is one binding: every declaration
//!     stores into the storage reads resolve to, the symbol's value declaration (`binding_id`).
use super::*;
use tsrs_ast::NodeFlags;

/// A `var` declaration list (not let / const / using).
pub(super) fn is_var_list(l: P<Node>) -> bool {
    l.kind() == Kind::VariableDeclarationList && !l.flags().intersects(NodeFlags::BlockScoped)
}

/// The declaration list a variable declaration or binding element belongs to.
fn decl_list(mut d: P<Node>) -> Option<P<Node>> {
    loop {
        match d.kind() {
            Kind::VariableDeclarationList => return Some(d),
            Kind::VariableDeclaration | Kind::BindingElement | Kind::ObjectBindingPattern | Kind::ArrayBindingPattern => d = d.parent()?,
            _ => return None,
        }
    }
}

/// The declaration that stands for the value a symbol names: of a function its implementation (an overload signature has
/// no body), otherwise its first declaration that is a value (a namespace of types alone is none).
pub(super) fn value_decl(sym: P<tsrs_ast::Symbol>) -> Option<P<Node>> {
    let decls = sym.declarations();
    decls.iter().copied().find(|d| d.kind() == Kind::FunctionDeclaration && d.body().is_some()).or(sym.value_declaration()).or(decls.first().copied())
}

/// Does the binding `d` declares exist at run time? Not a `const enum` or a namespace of types (they run nothing), not a
/// `declare` (a global of that name is meant), not a function without a body.
pub(super) fn has_storage(d: P<Node>) -> bool {
    match d.kind() {
        Kind::EnumDeclaration | Kind::ModuleDeclaration => ns::ns_runs(d),
        Kind::FunctionDeclaration => d.body().is_some(),
        _ => !ambient_value_decl(d),
    }
}

impl Lower<'_> {
    /// The storage identity of a binding declaration `d` (a VariableDeclaration / BindingElement / Parameter): for a
    /// `var`, the declaration its name resolves to (so all `var x` of one scope, and a `var` redeclaring a parameter,
    /// share one binding); otherwise `d` itself.
    pub(super) fn binding_id(&mut self, d: P<Node>) -> DeclId {
        let b = self.binding_node(d);
        self.decl(b)
    }

    /// The declaration node `binding_id` names.
    fn binding_node(&mut self, d: P<Node>) -> P<Node> {
        if let Some(l) = decl_list(d)
            && is_var_list(l)
            && let Some(name) = d.name().filter(|x| x.kind() == Kind::Identifier)
            && let Some(sym) = self.value_symbol(name)
            && let Some(v) = sym.value_declaration().or(sym.declarations().first().copied())
            && v != d
            && tsrs_ast::get_source_file_of_node(v).is_some_and(|f| f.file_name() == self.file.file_name())
            && matches!(v.kind(), Kind::VariableDeclaration | Kind::BindingElement | Kind::Parameter)
        {
            return v;
        }
        d
    }

    /// The start of a var scope (function body, static block, namespace body): one cell for every captured `var`
    /// declared anywhere in `list` outside nested functions and classes.
    pub(super) fn var_cells(&mut self, list: &[P<Node>], out: &mut Vec<HStmt>) {
        let mut decls = Vec::new();
        for &s in list {
            var_decls(s, &mut decls);
        }
        let mut ids: Vec<DeclId> = Vec::new();
        let mut bare: Vec<P<Node>> = Vec::new();
        for d in decls {
            let b = self.binding_node(d);
            if b.kind() == Kind::Parameter {
                continue; // `var p` redeclaring a parameter: the parameter's binding (its cell is made with the parameters)
            }
            if d.kind() == Kind::VariableDeclaration && d.initializer().is_none() && d.name().is_some_and(|x| x.kind() == Kind::Identifier) && !in_for_in_of_head(d) {
                bare.push(b);
            }
            let id = self.decl(b);
            if self.captured.contains(&id) && !ids.contains(&id) {
                ids.push(id);
            }
        }
        if !ids.is_empty() {
            out.push(HStmt::Cells(ids));
        }
        // A `var x;` without an initializer does nothing where it stands (the binding is undefined from the start of the
        // scope: `if (!(n = a.length)) return; ... var n, i;` keeps n). Its undefined is stored here, once; `var_list`
        // emits nothing for the declaration itself.
        let mut seen: Vec<DeclId> = Vec::new();
        for d in bare {
            let id = self.decl(d);
            if seen.contains(&id) || self.captured.contains(&id) {
                continue;
            }
            seen.push(id);
            if let v @ Var::Local(_) = self.var_of(id) {
                out.push(HStmt::Let(v, Some(HExpr { k: EK::Undef, ty: HTy::Void })));
            }
        }
    }
}

/// Is `d` the declaration in the head of a for-in / for-of (`for (var k in o)`: the loop assigns it)?
pub(super) fn in_for_in_of_head(d: P<Node>) -> bool {
    d.parent().and_then(|l| l.parent()).is_some_and(|p| matches!(p.kind(), Kind::ForInStatement | Kind::ForOfStatement))
}

/// The binding declarations of the `var`s in `n` (statements, loop heads; not inside functions or classes).
pub(super) fn var_decls(n: P<Node>, out: &mut Vec<P<Node>>) {
    if is_fn(n.kind()) || matches!(n.kind(), Kind::ClassDeclaration | Kind::ClassExpression | Kind::ArrowFunction | Kind::FunctionExpression) {
        return;
    }
    if is_var_list(n) {
        for &d in n.as_variable_declaration_list().declarations.nodes() {
            out.extend(pattern::binding_decls(d));
        }
    }
    n.for_each_child(&mut |c| {
        var_decls(c, out);
        false
    });
}

/// The `var`s declared inside nested statements of a module's top level (`if (c) { var x = … }`, a loop head or body, a
/// `try`) whose name appears inside some function or class of the file.
pub(super) fn nested_module_vars(file: P<SourceFile>) -> Vec<P<Node>> {
    let mut decls = Vec::new();
    for &s in file.as_node().statements() {
        if s.kind() != Kind::VariableStatement {
            var_decls(s, &mut decls);
        }
    }
    if decls.is_empty() {
        return decls;
    }
    let names: FxHashSet<String> = decls.iter().filter_map(|d| d.name()).filter(|n| n.kind() == Kind::Identifier).map(|n| n.text().to_string()).collect();
    let mut used: FxHashSet<String> = FxHashSet::default();
    fn scan(n: P<Node>, inside: bool, names: &FxHashSet<String>, used: &mut FxHashSet<String>) {
        if inside && n.kind() == Kind::Identifier && names.contains(n.text()) {
            used.insert(n.text().to_string());
        }
        let inside = inside || is_fn(n.kind()) || matches!(n.kind(), Kind::ClassDeclaration | Kind::ClassExpression | Kind::ArrowFunction | Kind::FunctionExpression);
        n.for_each_child(&mut |c| {
            scan(c, inside, names, used);
            false
        });
    }
    scan(file.as_node(), false, &names, &mut used);
    decls.retain(|d| d.name().is_some_and(|n| n.kind() == Kind::Identifier && used.contains(n.text())));
    decls
}
