//! HIR: the scripts of node:vm (src/vmscripts.rs). In the generated module every top-level function expression is one
//! script. Its first parameter is the global object of the context it runs in, `this` of the script's own code and of a
//! sloppy function called without one. A name that no declaration of the script gives is looked up as V8 does in a context:
//! a property of that object (own or inherited), else the ECMAScript built-in of that name (the program's: tsn has one
//! realm), else what the second parameter answers (lib/node/internal/vm_scripts.ts `free`): undefined for a name some
//! script of the context declared with `var`, a refusal for a global Node has there and tsn does not, else a
//! ReferenceError. A store to such a name is a store to the context's
//! property (strict code: it must exist, there or as a built-in). A top-level function declaration of the script makes
//! such a property too, so its name is looked up the same way. `resolve` gives no declaration for these names, and the
//! free-name paths (hir.rs, hir_lib.rs, hir_names.rs) take the context's global object where they would take the program's.
//! A script that the lowering refuses becomes a function that throws ERR_TSN_UNSUPPORTED when it runs: the program
//! that holds the literal still builds.
use super::*;

fn e(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}

impl Lower<'_> {
    /// The script function around n (n in the generated module): the outermost function.
    pub(super) fn vm_script(&self, n: P<Node>) -> Option<P<Node>> {
        if !self.vm {
            return None;
        }
        let mut cur = n.parent();
        let mut last = None;
        while let Some(p) = cur {
            if is_fn(p.kind()) {
                last = Some(p);
            }
            cur = p.parent();
        }
        last
    }

    /// n is a script's function (a top-level function expression of the generated module).
    pub(super) fn is_vm_script(&self, n: P<Node>) -> bool {
        self.vm && n.kind() == Kind::FunctionExpression && self.vm_script(n).is_none()
    }

    /// Identifier n of a script names no declaration of that script, or a top-level function declaration of it (a property
    /// of the context: src/vmscripts.rs): the script function (its context's names).
    pub(super) fn vm_free(&mut self, n: P<Node>) -> Option<P<Node>> {
        if !self.vm || n.kind() != Kind::Identifier {
            return None;
        }
        let f = self.vm_script(n)?;
        // `let __tsn_fn0 = f`: the declared function itself, on its way to the context
        if n.parent().is_some_and(|p| p.kind() == Kind::VariableDeclaration && p.name().is_some_and(|x| x != n && x.kind() == Kind::Identifier && x.text().starts_with(crate::vmscripts::FN_PREFIX))) {
            return None;
        }
        let (lo, hi) = (f.pos().source_offset().unwrap_or(0), f.end().source_offset().unwrap_or(0));
        let file = self.file;
        let inside = |d: P<Node>| {
            tsrs_ast::get_source_file_of_node(d) == Some(file) && d.pos().source_offset().is_some_and(|p| p >= lo) && d.end().source_offset().is_some_and(|p| p <= hi)
        };
        let property = |d: P<Node>| d.kind() == Kind::FunctionDeclaration && d.parent().is_some_and(|b| b.kind() == Kind::Block && b.parent() == Some(f));
        match self.value_symbol(n) {
            Some(sym) if sym.declarations().iter().any(|&d| inside(d) && !property(d)) => None,
            _ => Some(f),
        }
    }

    /// The context's global object of script f (its parameter).
    pub(super) fn vm_ctx(&self, f: P<Node>) -> HExpr {
        e(EK::Read(self.var_of(self.decl(f.parameters()[0]))))
    }

    /// The global object free names of the code at n belong to: the context's in a script, else the program's.
    pub(super) fn global_obj(&self, n: P<Node>) -> HExpr {
        match self.vm_script(n) {
            Some(f) => self.vm_ctx(f),
            None => e(EK::Global("globalThis".into())),
        }
    }

    /// Free name n of a script exists in every context: `globalThis` or a built-in (vm_fallback).
    pub(super) fn vm_builtin(&self, n: P<Node>) -> bool {
        self.vm_script(n).is_some() && (n.text() == "globalThis" || crate::vmscripts::is_builtin(n.text()))
    }

    /// What script f's second parameter answers for free name n, which the context does not have and is no built-in.
    fn vm_missing(&mut self, n: P<Node>, f: P<Node>, how: u32) -> EK {
        let free = e(EK::Read(self.var_of(self.decl(f.parameters()[1]))));
        let how = crate::vmscripts::how(n.text(), how);
        EK::Call(Callee::Value(Box::new(free)), vec![e(EK::Str(n.text().to_string())), e(EK::Num(how.into()))])
    }

    /// The global object of script f's context, read by n: `this` or `globalThis`, whose value otherwise is `object`. In
    /// `globalThis.Math` it must have the property if Node's has (a contextified object has only its own: vm_scripts.ts).
    pub(super) fn vm_global_object(&mut self, n: P<Node>, f: P<Node>, object: EK) -> EK {
        let Some(name) = n
            .parent()
            .filter(|p| p.kind() == Kind::PropertyAccessExpression && p.as_property_access_expression().expression == n && !tsrs_ast::is_assignment_target(*p))
            .and_then(|p| p.name())
            .filter(|x| crate::vmscripts::is_global(x.text()))
        else {
            return object;
        };
        let has = e(EK::Bin(BinOp::In, Box::new(e(EK::Str(name.text().to_string()))), Box::new(self.vm_ctx(f))));
        let missing = self.vm_missing(name, f, crate::vmscripts::MEMBER);
        EK::Cond(Box::new(has), Box::new(e(object)), Box::new(e(missing)))
    }

    /// Free name n in script f: the context's property, else `globalThis` is the context's global object and a built-in is
    /// the program's; else vm_missing.
    fn vm_lookup(&mut self, n: P<Node>, f: P<Node>, how: u32) -> EK {
        let name = n.text().to_string();
        let has = e(EK::Bin(BinOp::In, Box::new(e(EK::Str(name.clone()))), Box::new(self.vm_ctx(f))));
        let get = e(EK::Get(Box::new(self.vm_ctx(f)), Key::Name(name.clone())));
        let other = if name == "globalThis" {
            self.vm_ctx(f).k
        } else if let Some(k) = global_constant(&name) {
            k
        } else if crate::vmscripts::is_builtin(&name) {
            EK::Global(name.clone())
        } else {
            self.vm_missing(n, f, how)
        };
        let value = EK::Cond(Box::new(has), Box::new(get), Box::new(e(other)));
        if name == "globalThis" { self.vm_global_object(n, f, value) } else { value }
    }

    /// A read of free name n in script f (a ReferenceError when nothing has it).
    pub(super) fn vm_read(&mut self, n: P<Node>, f: P<Node>) -> EK {
        self.vm_lookup(n, f, crate::vmscripts::READ)
    }

    /// The operand of `typeof n` for free name n in script f (undefined when nothing has it).
    pub(super) fn vm_typeof(&mut self, n: P<Node>, f: P<Node>) -> EK {
        self.vm_lookup(n, f, crate::vmscripts::TYPEOF)
    }

    /// A strict store to free name n, which the context does not have: returns when a script declared it, else throws.
    pub(super) fn vm_strict_store(&mut self, n: P<Node>) -> Option<EK> {
        let f = self.vm_script(n)?;
        Some(self.vm_missing(n, f, crate::vmscripts::STORE))
    }

    /// `this` at n: (script, whether n is the script's own code) — the context, or in a sloppy function of the script the
    /// context when the call gives none.
    pub(super) fn vm_this(&self, n: P<Node>) -> Option<(P<Node>, bool)> {
        let f = self.vm_script(n)?;
        match class::this_scope(n).0 {
            class::ThisScope::Func(g) if g == f => Some((f, true)),
            class::ThisScope::Func(_) if self.vm_strict(n) == Some(false) => Some((f, false)),
            _ => None,
        }
    }

    /// `this` of a sloppy function of script f, `this` being what the call gave.
    pub(super) fn vm_sloppy_this(&self, f: P<Node>, this: EK) -> EK {
        let none = e(EK::Bin(BinOp::LooseEq, Box::new(e(this.clone())), Box::new(e(EK::Null))));
        EK::Cond(Box::new(none), Box::new(self.vm_ctx(f)), Box::new(e(this)))
    }

    /// Whether the code at n of a script is strict: a class, or a function with a "use strict" directive around it up to
    /// the script's (the generated module itself is strict code, a script is not). None: n is not in a script.
    pub(super) fn vm_strict(&self, n: P<Node>) -> Option<bool> {
        let f = self.vm_script(n)?;
        let directive = |b: P<Node>| {
            b.statements()
                .iter()
                .map_while(|s| (s.kind() == Kind::ExpressionStatement).then(|| s.expression()).flatten().filter(|x| x.kind() == Kind::StringLiteral))
                .any(|x| x.text() == "use strict")
        };
        let mut cur = n.parent();
        while let Some(p) = cur {
            if matches!(p.kind(), Kind::ClassDeclaration | Kind::ClassExpression) {
                return Some(true);
            }
            if is_fn(p.kind()) && p.body().is_some_and(|b| b.kind() == Kind::Block && directive(b)) {
                return Some(true);
            }
            if p == f {
                break;
            }
            cur = p.parent();
        }
        Some(false)
    }

    /// Script f lowered as a function that throws ERR_TSN_UNSUPPORTED: the lowering refused something in it (`why`).
    pub(super) fn vm_refused(&mut self, f: P<Node>, why: &str) -> HFunc {
        let reason = why.split_once("v2: ").map_or(why, |x| x.1).replace(" not supported yet", "");
        let what = format!("a construct of this vm script ({reason})");
        let call = e(EK::Call(Callee::Native("__tsn2_unsupported".into(), 1), vec![e(EK::Str(what))]));
        HFunc {
            id: self.decl(f),
            kind: FnKind::Normal,
            inst_hint: 0,
            length: 1,
            name: String::new(),
            params: Vec::new(),
            rest: false,
            body: vec![HStmt::Expr(call), HStmt::Return(None)],
            captures: Vec::new(),
            gk: GenKind::None,
        }
    }
}
