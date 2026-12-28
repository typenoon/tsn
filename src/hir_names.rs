//! HIR: names the checker resolves differently from JavaScript.
//! - An `@import` in a JSDoc comment of a JavaScript file (`/** @import url(x.css) */` is enough) declares a type-only
//!   import for the checker, which hides the JavaScript variable of the same name: `js_symbol` finds that one.
//! - Assignment to a name nothing declares: a property of the global object (strict code: it must exist, else a
//!   ReferenceError after the right side is evaluated, as V8's global store).
use super::*;

/// `d` was made from a JSDoc comment's `@import` (the parser's reparsed declaration).
fn in_jsdoc_import(d: P<Node>) -> bool {
    let mut p = Some(d);
    while let Some(x) = p {
        match x.kind() {
            Kind::JSImportDeclaration | Kind::JSDocImportTag => return true,
            Kind::SourceFile | Kind::Block => return false,
            _ => p = x.parent(),
        }
    }
    false
}

fn named(d: P<Node>, name: &str) -> bool {
    d.name().is_some_and(|x| x.kind() == Kind::Identifier && x.text() == name)
}

/// The JavaScript declaration of a symbol the checker merged with a JSDoc import of the same name (`var x` in the same scope).
pub(super) fn beside_jsdoc_import(sym: P<tsrs_ast::Symbol>) -> Option<P<Node>> {
    (sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) && sym.declarations().iter().any(|d| in_jsdoc_import(*d))).then(|| sym.value_declaration()).flatten()
}

/// The declaration of `name` among the statements of one scope (let / const / class / function / import).
fn in_statements(list: &[P<Node>], name: &str) -> Option<P<Node>> {
    for &s in list {
        match s.kind() {
            Kind::VariableStatement => {
                for &d in s.as_variable_statement().declaration_list.as_variable_declaration_list().declarations.nodes() {
                    if let Some(b) = pattern::binding_decls(d).into_iter().find(|b| named(*b, name)) {
                        return Some(b);
                    }
                }
            }
            Kind::FunctionDeclaration | Kind::ClassDeclaration if named(s, name) => return Some(s),
            Kind::ImportDeclaration => {
                let mut found = None;
                fn walk(n: P<Node>, name: &str, found: &mut Option<P<Node>>) {
                    if matches!(n.kind(), Kind::ImportClause | Kind::NamespaceImport | Kind::ImportSpecifier) && named(n, name) {
                        *found = Some(n);
                    }
                    n.for_each_child(&mut |c| {
                        walk(c, name, found);
                        false
                    });
                }
                walk(s, name, &mut found);
                if found.is_some() {
                    return found;
                }
            }
            _ => {}
        }
    }
    None
}

/// The JavaScript declaration `name` refers to at `n` (scopes from the inside out).
pub(super) fn lexical_lookup(n: P<Node>, name: &str) -> Option<P<Node>> {
    let in_list = |l: P<Node>| {
        if l.kind() != Kind::VariableDeclarationList {
            return None;
        }
        l.as_variable_declaration_list().declarations.nodes().iter().flat_map(|d| pattern::binding_decls(*d)).find(|b| named(*b, name))
    };
    let mut p = n.parent();
    while let Some(x) = p {
        let found = match x.kind() {
            Kind::Block | Kind::SourceFile | Kind::ModuleBlock => in_statements(x.statements(), name),
            Kind::CaseBlock => {
                let mut f = None;
                x.for_each_child(&mut |c| {
                    f = f.or_else(|| in_statements(c.statements(), name));
                    false
                });
                f
            }
            Kind::ForStatement | Kind::ForInStatement | Kind::ForOfStatement => x.initializer().and_then(in_list),
            Kind::CatchClause => {
                let mut f = None;
                x.for_each_child(&mut |c| {
                    if c.kind() == Kind::VariableDeclaration {
                        f = pattern::binding_decls(c).into_iter().find(|b| named(*b, name));
                    }
                    false
                });
                f
            }
            k if is_fn(k) => {
                let mut vars = Vec::new();
                for &q in x.parameters() {
                    vars.extend(pattern::binding_decls(q));
                }
                if let Some(b) = x.body() {
                    vars::var_decls(b, &mut vars);
                }
                vars.into_iter().find(|b| named(*b, name)).or_else(|| (k == Kind::FunctionExpression && named(x, name)).then_some(x))
            }
            Kind::ClassExpression if named(x, name) => Some(x),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
        if x.kind() == Kind::SourceFile {
            let mut vars = Vec::new();
            vars::var_decls(x, &mut vars);
            return vars.into_iter().find(|b| named(*b, name));
        }
        p = x.parent();
    }
    None
}

impl Lower<'_> {
    /// The symbol the JavaScript identifier `n` refers to, given the checker's: the same one, unless that is a JSDoc import.
    pub(super) fn js_symbol(&mut self, n: P<Node>, sym: P<tsrs_ast::Symbol>) -> Option<P<tsrs_ast::Symbol>> {
        if n.kind() != Kind::Identifier || !sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) || !sym.declarations().first().is_some_and(|d| in_jsdoc_import(*d)) || beside_jsdoc_import(sym).is_some() {
            return Some(sym);
        }
        let d = lexical_lookup(n, n.text())?;
        self.c.get_symbol_of_node_exported(d)
    }

    /// `n` is a name no declaration of the program or built-in module gives storage: a property of the global object.
    fn is_free_name(&mut self, n: P<Node>) -> Res<bool> {
        Ok(n.kind() == Kind::Identifier && !matches!(n.text(), "undefined" | "NaN" | "Infinity" | "arguments" | "eval") && self.ns_ref(n).is_none() && self.resolve(n)?.is_none())
    }

    /// Whether this file is strict code; None: CommonJS with a "use strict" somewhere inside (mixed).
    fn strict_file(&self) -> Option<bool> {
        if !self.npm.is_cjs(self.file) {
            return Some(true);
        }
        let t = self.file.text();
        if !t.contains("use strict") {
            return Some(false);
        }
        let directive = self.file.as_node().statements().first().is_some_and(|s| s.kind() == Kind::ExpressionStatement && s.expression().is_some_and(|x| x.kind() == Kind::StringLiteral && x.text() == "use strict"));
        directive.then_some(true)
    }

    /// Whether the code at n is strict: the file's mode, or in a mixed CommonJS file (a "use strict" directive inside some
    /// functions: weak-map's module function, showdown's helpers) whether a function around n has that directive or n is in
    /// a class.
    fn strict_at(&self, n: P<Node>) -> bool {
        if let Some(s) = self.vm_strict(n) {
            return s; // a node:vm script: sloppy unless it says otherwise (hir_vm.rs)
        }
        if let Some(s) = self.strict_file() {
            return s;
        }
        fn directive(stmts: &[P<Node>]) -> bool {
            stmts
                .iter()
                .map_while(|s| (s.kind() == Kind::ExpressionStatement).then(|| s.expression()).flatten().filter(|x| x.kind() == Kind::StringLiteral))
                .any(|x| x.text() == "use strict")
        }
        let mut cur = n.parent();
        while let Some(p) = cur {
            if matches!(p.kind(), Kind::ClassDeclaration | Kind::ClassExpression) {
                return true;
            }
            if matches!(p.kind(), Kind::FunctionDeclaration | Kind::FunctionExpression | Kind::MethodDeclaration | Kind::GetAccessor | Kind::SetAccessor | Kind::Constructor)
                && p.body().is_some_and(|b| b.kind() == Kind::Block && directive(b.statements()))
            {
                return true;
            }
            cur = p.parent();
        }
        false
    }

    /// The property free name `name` at n stores to (of a node:vm script's context in a script: hir_vm.rs).
    fn global_place(&self, n: P<Node>, name: &str) -> Place {
        Place::Prop(Box::new(self.global_obj(n)), Key::Name(name.into()))
    }

    /// The place of a free name in a destructuring assignment of sloppy code. None: not decided here (a compound
    /// assignment / update reads the name first, and a missing one must throw a ReferenceError: refused).
    pub(super) fn free_name_target(&mut self, n: P<Node>) -> Option<Place> {
        let p = n.parent()?;
        let reads = match p.kind() {
            Kind::PrefixUnaryExpression | Kind::PostfixUnaryExpression => true,
            Kind::BinaryExpression => p.as_binary_expression().operator_token.kind() != Kind::EqualsToken,
            _ => false,
        };
        let ok = !reads && !self.strict_at(n);
        (ok && !matches!(n.text(), "undefined" | "NaN" | "Infinity" | "arguments" | "eval")).then(|| self.global_place(n, n.text()))
    }

    /// `x op= v` / `x++` of a free name (bezier-js writes one on a path that never runs): the read comes first and throws
    /// a ReferenceError when the global object has no such property; the store is then a store to that property. Gives
    /// the read and the place.
    pub(super) fn free_name_rw(&mut self, n: P<Node>) -> Res<Option<(HExpr, Place)>> {
        let mut n = n;
        while n.kind() == Kind::ParenthesizedExpression {
            n = n.expression().unwrap();
        }
        if n.kind() != Kind::Identifier || !self.is_free_name(n)? {
            return Ok(None);
        }
        Ok(Some((self.expr(n)?, self.global_place(n, n.text()))))
    }

    /// `x = v` of a free name.
    pub(super) fn free_name_assign(&mut self, left: P<Node>, right: P<Node>) -> Res<Option<EK>> {
        if left.kind() != Kind::Identifier || !self.is_free_name(left)? {
            return Ok(None);
        }
        let strict = self.strict_at(left);
        let e = |k: EK| HExpr { k, ty: HTy::Other };
        let name = left.text().to_string();
        let v = self.expr_named(right, &name)?;
        if !strict || self.vm_builtin(left) {
            return Ok(Some(EK::Assign(self.global_place(left, &name), None, Box::new(v))));
        }
        let t = self.tmp(left, "global store");
        let has = EK::Bin(BinOp::In, Box::new(e(EK::Str(name.clone()))), Box::new(self.global_obj(left)));
        let off = self.loc(left);
        let missing = match self.vm_strict_store(left) {
            Some(k) => HStmt::Expr(e(k)),
            None => HStmt::Throw(e(EK::New(Box::new(e(EK::Global("ReferenceError".into()))), vec![e(EK::Str(format!("{name} is not defined")))], "ReferenceError".into())), off),
        };
        let store = EK::Assign(self.global_place(left, &name), None, Box::new(e(EK::Read(t))));
        Ok(Some(EK::Block(vec![HStmt::Let(t, Some(v)), HStmt::If(e(has), vec![], vec![missing])], Box::new(e(store)))))
    }
}
