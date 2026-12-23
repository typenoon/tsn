//! HIR: the scripts of node:vm (src/vmscripts.rs). In the generated module every top-level function expression is one
//! script, its parameter the global object of the context it runs in. A name that no declaration of the script gives is
//! looked up as V8 does in a context: a property of that object (own or inherited), else the ECMAScript built-in of that
//! name (the program's: tsn has one realm), else a ReferenceError. A store to such a name is a store to the context's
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

    /// The value of free name n where the context has no such property: `globalThis` is the context's global object, a
    /// built-in is the program's; anything else is `missing`.
    fn vm_fallback(&mut self, n: P<Node>, f: P<Node>, missing: EK) -> EK {
        let name = n.text();
        if name == "globalThis" {
            self.vm_ctx(f).k
        } else if crate::vmscripts::is_builtin(name) {
            EK::Global(name.to_string())
        } else {
            missing
        }
    }

    fn vm_lookup(&mut self, n: P<Node>, f: P<Node>, missing: EK) -> EK {
        let name = n.text().to_string();
        let has = e(EK::Bin(BinOp::In, Box::new(e(EK::Str(name.clone()))), Box::new(self.vm_ctx(f))));
        let get = e(EK::Get(Box::new(self.vm_ctx(f)), Key::Name(name)));
        let other = self.vm_fallback(n, f, missing);
        EK::Cond(Box::new(has), Box::new(get), Box::new(e(other)))
    }

    /// A read of free name n in script f (a ReferenceError when nothing has it).
    pub(super) fn vm_read(&mut self, n: P<Node>, f: P<Node>) -> EK {
        let err = e(EK::New(Box::new(e(EK::Global("ReferenceError".into()))), vec![e(EK::Str(format!("{} is not defined", n.text())))], "ReferenceError".into()));
        let off = self.loc(n);
        let missing = EK::Block(vec![HStmt::Throw(err, off)], Box::new(e(EK::Undef)));
        self.vm_lookup(n, f, missing)
    }

    /// The operand of `typeof n` for free name n in script f (undefined when nothing has it).
    pub(super) fn vm_typeof(&mut self, n: P<Node>, f: P<Node>) -> EK {
        self.vm_lookup(n, f, EK::Undef)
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
